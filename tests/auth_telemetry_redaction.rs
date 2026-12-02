//! The normal HTTP adapter keeps legacy responses while emitting only
//! non-secret identity metadata to analytics, including failure paths.

#![cfg(feature = "ssr")]

mod common;

use std::sync::{Arc, Mutex};

use actix_web::test::{call_service, init_service, read_body_json, TestRequest};
use actix_web::{web, App};
use koentji::application::AuthenticateApiKey;
use koentji::domain::authentication::{AuthEvent, AuthEventDecision, AuthEventSink};
use koentji::infrastructure::cache::MokaAuthCache;
use koentji::infrastructure::postgres::PostgresIssuedKeyRepository;
use koentji::interface::http::auth_endpoint::{auth_endpoint, auth_endpoint_v2};
use serde_json::{json, Value};
use sqlx::PgPool;

#[derive(Default)]
struct CapturedEvents(Mutex<Vec<AuthEvent>>);

impl AuthEventSink for CapturedEvents {
    fn record(&self, event: AuthEvent) {
        self.0.lock().unwrap().push(event);
    }
}

async fn authenticate(
    pool: &PgPool,
    sink: &Arc<CapturedEvents>,
    path: &str,
    key: &str,
    device: &str,
) -> (u16, Value) {
    let handler = Arc::new(AuthenticateApiKey::new(
        Arc::new(PostgresIssuedKeyRepository::new(pool.clone())),
        Arc::new(MokaAuthCache::new(900)),
    ));
    let event_sink: Arc<dyn AuthEventSink> = sink.clone();
    let app = init_service(
        App::new()
            .app_data(web::Data::new(handler))
            .app_data(web::Data::from(event_sink))
            .service(auth_endpoint)
            .service(auth_endpoint_v2),
    )
    .await;
    let request = TestRequest::post()
        .uri(path)
        .set_json(json!({
            "auth_key": key,
            "auth_device": device,
            "rate_limit_usage": 0.5,
        }))
        .to_request();
    let response = call_service(&app, request).await;
    let status = response.status().as_u16();
    (status, read_body_json(response).await)
}

fn assert_no_input(events: &[AuthEvent], inputs: &[&str]) {
    let diagnostic = format!("{events:?}");
    for input in inputs {
        assert!(
            !diagnostic.contains(input),
            "analytics retained request input"
        );
    }
}

#[actix_web::test]
async fn success_keeps_the_legacy_envelope_but_not_credentials_in_analytics() {
    let pool = common::fresh_pool().await;
    let key = "klab_http_redaction_success";
    // A client may accidentally duplicate a credential into the device
    // field. Neither request field belongs in the analytics event.
    let device = "klab_http_redaction_device_secret";
    let seeded = common::a_key()
        .with_key(key)
        .with_device(device)
        .with_rate_limit(10.0)
        .insert(&pool)
        .await;
    let sink = Arc::new(CapturedEvents::default());
    for (index, path) in ["/v1/auth", "/v2/auth"].into_iter().enumerate() {
        let (status, body) = authenticate(&pool, &sink, path, key, device).await;

        assert_eq!(status, 200);
        assert_eq!(body["status"], "success");
        assert_eq!(body["data"]["key"], key);
        assert_eq!(body["data"]["device"], device);
        assert_eq!(body["data"]["rate_limit_remaining"], 10 - index);
        assert_eq!(body["data"].as_object().unwrap().len(), 7);
    }

    let events = sink.0.lock().unwrap();
    assert_eq!(events.len(), 2);
    assert_eq!(events[0].auth_key_id, i64::from(seeded.id));
    assert_eq!(events[0].key_label(), format!("key:{}", seeded.id));
    assert_eq!(events[0].device_label(), format!("device:{}", seeded.id));
    assert_eq!(events[0].decision, AuthEventDecision::Allowed);
    assert_eq!(events[0].usage, 0.5);
    assert_eq!(events[0].remaining_after, 9.5);
    assert_no_input(&events, &[key, device]);
}

#[actix_web::test]
async fn denied_and_malformed_inputs_do_not_enter_analytics() {
    let pool = common::fresh_pool().await;
    let key = "klab_http_redaction_revoked";
    let device = "klab_http_redaction_revoked_device";
    common::a_key()
        .with_key(key)
        .with_device(device)
        .revoked()
        .insert(&pool)
        .await;
    let sink = Arc::new(CapturedEvents::default());
    let malformed_key = "klab_http_redaction_too_long".repeat(20);
    let malformed_device = "klab_http_redaction_device_too_long".repeat(20);

    for path in ["/v1/auth", "/v2/auth"] {
        for (submitted_key, submitted_device) in [
            (key, device),
            ("klab_http_redaction_unknown", "secret_unknown_device"),
            (malformed_key.as_str(), device),
            (key, malformed_device.as_str()),
        ] {
            let (status, body) =
                authenticate(&pool, &sink, path, submitted_key, submitted_device).await;
            assert_eq!(status, 401);
            assert!(body["error"]["en"].is_string());
            assert!(body["error"]["id"].is_string());
            assert_eq!(body["message"], body["error"]["en"]);
        }
    }

    let events = sink.0.lock().unwrap();
    assert_eq!(events.len(), 8);
    assert_eq!(events[0].denial_reason, Some("Revoked"));
    for event in events.iter() {
        assert_eq!(event.auth_key_id, 0);
        assert_eq!(event.decision, AuthEventDecision::Denied);
        assert_eq!(event.key_label(), "unknown");
        assert_eq!(event.device_label(), "unknown");
    }
    assert_no_input(
        &events,
        &[
            key,
            device,
            "klab_http_redaction_unknown",
            "secret_unknown_device",
        ],
    );
}

#[actix_web::test]
async fn backend_errors_emit_only_the_fixed_failure_reason() {
    let pool = common::fresh_pool().await;
    pool.close().await;
    let key = "klab_http_redaction_backend";
    let device = "klab_http_redaction_backend_device";
    let sink = Arc::new(CapturedEvents::default());
    for path in ["/v1/auth", "/v2/auth"] {
        let (status, body) = authenticate(&pool, &sink, path, key, device).await;

        assert_eq!(status, 500);
        assert_eq!(body["message"], "Internal server error.");
    }
    let events = sink.0.lock().unwrap();
    assert_eq!(events.len(), 2);
    assert_eq!(events[0].auth_key_id, 0);
    assert_eq!(events[0].denial_reason, Some("BackendError"));
    assert_no_input(&events, &[key, device]);
}
