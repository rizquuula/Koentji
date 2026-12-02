//! Exercise the real legacy HTTP handler across independent repository
//! instances and caches sharing a disposable primary database.
#![cfg(feature = "ssr")]

mod common;

use std::sync::Arc;

use actix_web::{test, web, App};
use chrono::{Duration, Utc};
use koentji::application::{AuthOutcome, AuthenticateApiKey};
use koentji::domain::authentication::{
    AuthCachePort, AuthKey, DenialReason, DeviceId, IssuedKeyRepository, NoopAuthEventSink,
    RateLimitUsage,
};
use koentji::infrastructure::{cache::MokaAuthCache, postgres::PostgresIssuedKeyRepository};
use koentji::interface::http::auth_endpoint::auth_endpoint;
use serde_json::{json, Value};

fn key(raw: &str) -> AuthKey {
    AuthKey::parse(raw).unwrap()
}
fn device(raw: &str) -> DeviceId {
    DeviceId::parse(raw).unwrap()
}

async fn instance(
    pool: &sqlx::PgPool,
) -> (
    Arc<PostgresIssuedKeyRepository>,
    Arc<MokaAuthCache>,
    Arc<AuthenticateApiKey>,
) {
    let independent_pool = sqlx::postgres::PgPoolOptions::new()
        .max_connections(4)
        .connect_with(
            (*pool.connect_options())
                .clone()
                .application_name("koentji-revocation-test"),
        )
        .await
        .unwrap();
    let repo = Arc::new(PostgresIssuedKeyRepository::new(independent_pool));
    let cache = Arc::new(MokaAuthCache::new(900));
    let handler = Arc::new(AuthenticateApiKey::new(repo.clone(), cache.clone()));
    (repo, cache, handler)
}

async fn authenticate(
    handler: Arc<AuthenticateApiKey>,
    raw_key: &str,
    raw_device: &str,
) -> (u16, Value) {
    let app = test::init_service(
        App::new()
            .app_data(web::Data::new(handler))
            .app_data(web::Data::from(Arc::new(NoopAuthEventSink)
                as Arc<dyn koentji::domain::authentication::AuthEventSink>))
            .service(auth_endpoint),
    )
    .await;
    let response = test::call_service(
        &app,
        test::TestRequest::post()
            .uri("/v1/auth")
            .set_json(json!({"auth_key":raw_key,"auth_device":raw_device,"rate_limit_usage":0.5}))
            .to_request(),
    )
    .await;
    let status = response.status().as_u16();
    (status, test::read_body_json(response).await)
}

#[actix_web::test]
async fn committed_revocation_and_expiry_override_three_stale_caches() {
    let pool = common::fresh_pool().await;
    let seeded = common::a_key()
        .with_subscription("basic")
        .insert(&pool)
        .await;
    let mut nodes = Vec::new();
    for _ in 0..3 {
        let node = instance(&pool).await;
        let snapshot = node
            .0
            .find(&key(&seeded.key), &device(&seeded.device_id))
            .await
            .unwrap()
            .unwrap();
        node.1.put(snapshot).await;
        assert_eq!(
            authenticate(node.2.clone(), &seeded.key, &seeded.device_id)
                .await
                .0,
            200
        );
        nodes.push(node);
    }
    nodes[0]
        .0
        .revoke_key(
            koentji::domain::authentication::IssuedKeyId::new(seeded.id),
            "node-a",
        )
        .await
        .unwrap();
    let remaining: f64 =
        sqlx::query_scalar("SELECT rate_limit_remaining FROM authentication_keys WHERE id=$1")
            .bind(seeded.id)
            .fetch_one(&pool)
            .await
            .unwrap();
    for (_, _, handler) in &nodes {
        let (status, body) = authenticate(handler.clone(), &seeded.key, &seeded.device_id).await;
        assert_eq!(status, 401);
        assert!(body["error"]["en"]
            .as_str()
            .unwrap()
            .contains("already revoked"));
        assert_eq!(body["message"], body["error"]["en"]);
    }
    let after: f64 =
        sqlx::query_scalar("SELECT rate_limit_remaining FROM authentication_keys WHERE id=$1")
            .bind(seeded.id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(remaining, after, "denials cannot consume quota");

    nodes[0]
        .0
        .unrevoke_key(
            koentji::domain::authentication::IssuedKeyId::new(seeded.id),
            "node-a",
        )
        .await
        .unwrap();
    nodes[0]
        .0
        .extend_expiration(
            koentji::domain::authentication::IssuedKeyId::new(seeded.id),
            Some(Utc::now() - Duration::seconds(1)),
            "node-a",
        )
        .await
        .unwrap();
    for (_, _, handler) in &nodes {
        let (status, body) = authenticate(handler.clone(), &seeded.key, &seeded.device_id).await;
        assert_eq!(status, 401);
        assert!(body["error"]["en"].as_str().unwrap().contains("expired"));
    }
}

#[actix_web::test]
async fn stale_denials_and_reinserted_snapshots_cannot_override_current_policy() {
    let pool = common::fresh_pool().await;
    let seeded = common::a_key()
        .with_subscription("basic")
        .revoked()
        .expired()
        .insert(&pool)
        .await;
    let (repo, cache, handler) = instance(&pool).await;
    let stale = repo
        .find(&key(&seeded.key), &device(&seeded.device_id))
        .await
        .unwrap()
        .unwrap();
    cache.put(stale.clone()).await;
    let id = koentji::domain::authentication::IssuedKeyId::new(seeded.id);
    repo.unrevoke_key(id, "admin").await.unwrap();
    repo.extend_expiration(id, None, "admin").await.unwrap();
    repo.reset_rate_limit(id, Utc::now(), "admin")
        .await
        .unwrap();
    let (status, body) = authenticate(handler.clone(), &seeded.key, &seeded.device_id).await;
    assert_eq!(status, 200);
    assert!(body["data"]["valid_until"].is_null());
    assert_eq!(body["data"]["key"], seeded.key);
    assert_eq!(body["data"]["rate_limit_remaining"], 6000);

    repo.revoke_key(id, "admin").await.unwrap();
    cache
        .invalidate(&key(&seeded.key), &device(&seeded.device_id))
        .await;
    // Simulate an in-flight old response repopulating the cache after eviction.
    let mut stale_active = stale;
    stale_active.revoked_at = None;
    stale_active.expired_at = None;
    cache.put(stale_active).await;
    assert_eq!(
        authenticate(handler, &seeded.key, &seeded.device_id)
            .await
            .0,
        401
    );
}

#[actix_web::test]
async fn reassignment_and_metadata_changes_are_authoritative() {
    let pool = common::fresh_pool().await;
    let seeded = common::a_key()
        .with_subscription("basic")
        .insert(&pool)
        .await;
    let (repo, cache, handler) = instance(&pool).await;
    cache
        .put(
            repo.find(&key(&seeded.key), &device(&seeded.device_id))
                .await
                .unwrap()
                .unwrap(),
        )
        .await;
    sqlx::query("UPDATE authentication_keys SET subscription='pro',username='updated' WHERE id=$1")
        .bind(seeded.id)
        .execute(&pool)
        .await
        .unwrap();
    let (status, body) = authenticate(handler.clone(), &seeded.key, &seeded.device_id).await;
    assert_eq!(status, 200);
    assert_eq!(body["data"]["subscription"], "pro");
    assert_eq!(body["data"]["username"], "updated");
    repo.reassign_device(
        koentji::domain::authentication::IssuedKeyId::new(seeded.id),
        &device("new-device"),
        "admin",
    )
    .await
    .unwrap();
    assert_eq!(
        authenticate(handler.clone(), &seeded.key, &seeded.device_id)
            .await
            .0,
        401
    );
    assert_eq!(
        authenticate(handler, &seeded.key, "new-device").await.0,
        200
    );
}

#[tokio::test]
async fn authorization_waiting_behind_revocation_observes_the_committed_change() {
    let pool = common::fresh_pool().await;
    let seeded = common::a_key().insert(&pool).await;
    let (_, _, handler) = instance(&pool).await;
    let mut tx = pool.begin().await.unwrap();
    sqlx::query("UPDATE authentication_keys SET deleted_at=NOW(),deleted_by='admin' WHERE id=$1")
        .bind(seeded.id)
        .execute(&mut *tx)
        .await
        .unwrap();
    let raw_key = seeded.key.clone();
    let raw_device = seeded.device_id.clone();
    let pending = tokio::spawn(async move {
        handler
            .execute(
                key(&raw_key),
                device(&raw_device),
                RateLimitUsage::literal(1.0),
                Utc::now(),
            )
            .await
    });
    wait_for_locked_authorization(&pool).await;
    tx.commit().await.unwrap();
    assert!(matches!(
        pending.await.unwrap(),
        AuthOutcome::Denied {
            reason: DenialReason::Revoked { .. }
        }
    ));
}

#[tokio::test]
async fn expired_unknown_and_revoked_are_typed_repository_denials() {
    let pool = common::fresh_pool().await;
    let repo = PostgresIssuedKeyRepository::new(pool.clone());
    for (builder, expected) in [
        (
            common::a_key().with_subscription("basic").expired(),
            "expired",
        ),
        (common::a_key().with_subscription("free").expired(), "trial"),
        (common::a_key().revoked(), "revoked"),
    ] {
        let row = builder.insert(&pool).await;
        let outcome = repo
            .consume_quota(
                &key(&row.key),
                &device(&row.device_id),
                RateLimitUsage::literal(1.0),
                Utc::now(),
            )
            .await
            .unwrap();
        match (expected, outcome) {
            (
                "expired",
                koentji::domain::authentication::ConsumeOutcome::Denied {
                    reason: DenialReason::Expired { .. },
                },
            )
            | (
                "trial",
                koentji::domain::authentication::ConsumeOutcome::Denied {
                    reason: DenialReason::FreeTrialEnded { .. },
                },
            )
            | (
                "revoked",
                koentji::domain::authentication::ConsumeOutcome::Denied {
                    reason: DenialReason::Revoked { .. },
                },
            ) => {}
            (_, other) => panic!("unexpected denial {expected}: {other:?}"),
        }
    }
}

async fn wait_for_locked_authorization(pool: &sqlx::PgPool) {
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            let waiting: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM pg_stat_activity
                 WHERE datname = current_database()
                   AND application_name = 'koentji-revocation-test'
                   AND wait_event_type = 'Lock')",
            )
            .fetch_one(pool)
            .await
            .unwrap();
            if waiting {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("authorization must actually wait for the writer lock");
}

#[tokio::test]
async fn lock_wait_cannot_extend_an_expired_credentials_deadline() {
    let pool = common::fresh_pool().await;
    let seeded = common::a_key()
        .with_subscription("basic")
        .insert(&pool)
        .await;
    let (_, _, handler) = instance(&pool).await;
    let mut tx = pool.begin().await.unwrap();
    sqlx::query("UPDATE authentication_keys SET expired_at=clock_timestamp()+interval '200 milliseconds' WHERE id=$1")
        .bind(seeded.id).execute(&mut *tx).await.unwrap();
    let raw_key = seeded.key.clone();
    let raw_device = seeded.device_id.clone();
    let started_at = Utc::now();
    let pending = tokio::spawn(async move {
        handler
            .execute(
                key(&raw_key),
                device(&raw_device),
                RateLimitUsage::literal(1.0),
                started_at,
            )
            .await
    });
    wait_for_locked_authorization(&pool).await;
    // The credential was valid when the request began, but expires while
    // the primary database serializes it behind a policy writer.
    sqlx::query("SELECT pg_sleep(0.25)")
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert!(matches!(
        pending.await.unwrap(),
        AuthOutcome::Denied {
            reason: DenialReason::Expired { .. }
        }
    ));
}
