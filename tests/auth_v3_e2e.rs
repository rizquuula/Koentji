//! Full server API trial using real JOSE envelopes and disposable PostgreSQL.
#![cfg(feature = "ssr")]

mod common;

use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

use actix_web::{test, web, App};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use chrono::{Duration, Utc};
use josekit::jwk::{alg::ec::EcCurve, Jwk};
use koentji::{auth_v3::*, infrastructure::crypto};
use serde_json::{json, Value};

struct FixtureProvider {
    root: Jwk,
    signing: Jwk,
    encryption: Jwk,
    fail: AtomicBool,
}
impl FixtureProvider {
    fn new() -> Self {
        Self {
            root: Jwk::generate_ec_key(EcCurve::P256).unwrap(),
            signing: Jwk::generate_ec_key(EcCurve::P256).unwrap(),
            encryption: Jwk::generate_ec_key(EcCurve::P256).unwrap(),
            fail: AtomicBool::new(false),
        }
    }
    fn signing_public(&self) -> Value {
        crypto::public_jwk(&self.signing).unwrap()
    }
    fn encryption_public(&self) -> Value {
        crypto::public_jwk(&self.encryption).unwrap()
    }
}
#[async_trait::async_trait]
impl V3KeyProvider for FixtureProvider {
    fn manifest(&self) -> String {
        crypto::sign_jws(&json!({"v":3,"product":PRODUCT,"epoch":1,"iat":Utc::now().timestamp(),"exp":Utc::now().timestamp()+3600,
            "signing_keys":[{"kid":"server-sign","jwk":self.signing_public()}],"encryption_keys":[{"kid":"server-enc","jwk":self.encryption_public()}]}),&self.root,MANIFEST_TYPE,"root").unwrap()
    }
    fn encryption_kid(&self) -> String {
        "server-enc".into()
    }
    async fn decrypt_request(&self, envelope: &str) -> Result<String, ProviderError> {
        crypto::decrypt_jwe(
            envelope,
            &self.encryption,
            REQUEST_ENVELOPE_TYPE,
            "server-enc",
        )
        .map_err(|_| ProviderError)
    }
    async fn sign(&self, typ: &str, claims: &Value) -> Result<String, ProviderError> {
        if self.fail.load(Ordering::SeqCst) {
            return Err(ProviderError);
        }
        crypto::sign_jws(claims, &self.signing, typ, "server-sign").map_err(|_| ProviderError)
    }
    async fn seal(
        &self,
        typ: &str,
        claims: &Value,
        recipient: &Value,
        recipient_kid: &str,
    ) -> Result<String, ProviderError> {
        if self.fail.load(Ordering::SeqCst) {
            return Err(ProviderError);
        }
        let inner = crypto::sign_jws(claims, &self.signing, typ, "server-sign")
            .map_err(|_| ProviderError)?;
        crypto::encrypt_jwe(&inner, recipient, RESPONSE_ENVELOPE_TYPE, recipient_kid)
            .map_err(|_| ProviderError)
    }
}
struct Client {
    signing: Jwk,
    encryption: Jwk,
}
impl Client {
    fn new() -> Self {
        Self {
            signing: Jwk::generate_ec_key(EcCurve::P256).unwrap(),
            encryption: Jwk::generate_ec_key(EcCurve::P256).unwrap(),
        }
    }
    fn signing_public(&self) -> Value {
        crypto::public_jwk(&self.signing).unwrap()
    }
    fn encryption_public(&self) -> Value {
        crypto::public_jwk(&self.encryption).unwrap()
    }
    fn envelope(&self, provider: &FixtureProvider, payload: &Value, typ: &str) -> String {
        let kid = crypto::thumbprint(&self.signing_public()).unwrap();
        let inner = crypto::sign_jws(payload, &self.signing, typ, &kid).unwrap();
        crypto::encrypt_jwe(
            &inner,
            &provider.encryption_public(),
            REQUEST_ENVELOPE_TYPE,
            "server-enc",
        )
        .unwrap()
    }
    fn open(&self, provider: &FixtureProvider, response: &str, typ: &str) -> Value {
        let kid = crypto::thumbprint(&self.encryption_public()).unwrap();
        let inner =
            crypto::decrypt_jwe(response, &self.encryption, RESPONSE_ENVELOPE_TYPE, &kid).unwrap();
        crypto::verify_jws(&inner, &provider.signing_public(), typ, "server-sign").unwrap()
    }
}
fn id() -> String {
    use rand::RngCore;
    let mut bytes = [0; 32];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    URL_SAFE_NO_PAD.encode(bytes)
}
async fn server(pool: &sqlx::PgPool, provider: Arc<FixtureProvider>) -> Arc<V3Server> {
    Arc::new(V3Server::new(pool.clone(), provider, [23; 32], "test-pepper-1".into()).unwrap())
}
async fn request(server: Option<Arc<V3Server>>, path: &str, body: Option<String>) -> (u16, String) {
    let mut app = App::new().configure(configure);
    if let Some(server) = server {
        app = app.app_data(web::Data::new(server));
    }
    let app = test::init_service(app).await;
    let req = if let Some(body) = body {
        test::TestRequest::post()
            .uri(path)
            .set_payload(body)
            .to_request()
    } else {
        test::TestRequest::get().uri(path).to_request()
    };
    let res = test::call_service(&app, req).await;
    let status = res.status().as_u16();
    let bytes = test::read_body(res).await;
    (status, String::from_utf8(bytes.to_vec()).unwrap())
}
async fn legacy_request(pool: &sqlx::PgPool, path: &str, key: &str, device: &str) -> (u16, Value) {
    use koentji::domain::authentication::{AuthEventSink, NoopAuthEventSink};
    use koentji::interface::http::auth_endpoint::{auth_endpoint, auth_endpoint_v2};
    let repository =
        Arc::new(koentji::infrastructure::postgres::PostgresIssuedKeyRepository::new(pool.clone()));
    let cache = Arc::new(koentji::infrastructure::cache::MokaAuthCache::new(900));
    let handler = Arc::new(koentji::application::AuthenticateApiKey::new(
        repository, cache,
    ));
    let app = test::init_service(
        App::new()
            .app_data(web::Data::new(handler))
            .app_data(web::Data::from(
                Arc::new(NoopAuthEventSink) as Arc<dyn AuthEventSink>
            ))
            .service(auth_endpoint)
            .service(auth_endpoint_v2),
    )
    .await;
    let response = test::call_service(
        &app,
        test::TestRequest::post()
            .uri(path)
            .set_json(json!({"auth_key":key,"auth_device":device,"rate_limit_usage":0.5}))
            .to_request(),
    )
    .await;
    (
        response.status().as_u16(),
        test::read_body_json(response).await,
    )
}
async fn challenge(server: Arc<V3Server>, provider: &FixtureProvider, operation: &str) -> Value {
    let nonce = id();
    let (status, token) = request(
        Some(server),
        "/v3/challenge",
        Some(
            json!({"v":3,"product":PRODUCT,"operation":operation,"client_nonce":nonce}).to_string(),
        ),
    )
    .await;
    assert_eq!(status, 200, "{token}");
    let claims = crypto::verify_jws(
        &token,
        &provider.signing_public(),
        CHALLENGE_TYPE,
        "server-sign",
    )
    .unwrap();
    assert_eq!(claims["client_nonce"], nonce);
    assert!(claims["exp"].as_i64().unwrap() - claims["iat"].as_i64().unwrap() <= 60);
    claims
}
fn activation(
    client: &Client,
    challenge: &Value,
    credential: &str,
    device: Option<&str>,
    operation: &str,
) -> Value {
    let mut payload = json!({"v":3,"product":PRODUCT,"aud":"koentji","operation":operation,"method":"POST","path":"/v3/activate",
        "request_id":id(),"challenge_id":challenge["challenge_id"],"client_nonce":challenge["client_nonce"],
        "license_key":credential,"signing_jwk":client.signing_public(),"encryption_jwk":client.encryption_public()});
    if let Some(device) = device {
        payload["legacy_device"] = json!(device);
    }
    payload
}
fn auth_payload(challenge: &Value, installation: &str) -> Value {
    json!({"v":3,"product":PRODUCT,"aud":"koentji","operation":"auth","method":"POST","path":"/v3/auth",
        "request_id":id(),"challenge_id":challenge["challenge_id"],"client_nonce":challenge["client_nonce"],"installation_id":installation})
}
async fn enroll(
    pool: &sqlx::PgPool,
    server: Arc<V3Server>,
    provider: &FixtureProvider,
    client: &Client,
) -> (common::KeyBuilder, String, Value) {
    let builder = common::a_key().with_subscription("basic");
    let row = builder.clone().insert(pool).await;
    let ch = challenge(server.clone(), provider, "activate").await;
    let payload = activation(client, &ch, &row.key, Some(&row.device_id), "activate");
    let envelope = client.envelope(provider, &payload, ACTIVATION_TYPE);
    let (status, response) = request(Some(server), "/v3/activate", Some(envelope)).await;
    assert_eq!(status, 200, "{response}");
    let receipt = client.open(provider, &response, ENROLLMENT_TYPE);
    (builder, response, receipt)
}

#[actix_web::test]
async fn signed_bootstrap_activation_renewal_recovery_and_no_quota_charge() {
    let pool = common::fresh_pool().await;
    let provider = Arc::new(FixtureProvider::new());
    let server = server(&pool, provider.clone()).await;
    let client = Client::new();
    let (status, manifest) = request(Some(server.clone()), "/v3/keys", None).await;
    assert_eq!(status, 200);
    let manifest = crypto::verify_jws(
        &manifest,
        &crypto::public_jwk(&provider.root).unwrap(),
        MANIFEST_TYPE,
        "root",
    )
    .unwrap();
    assert_eq!(manifest["product"], PRODUCT);
    let (builder, _, receipt) = enroll(&pool, server.clone(), &provider, &client).await;
    let installation = receipt["installation_id"].as_str().unwrap();
    assert!(
        receipt["lease"]["exp"].as_i64().unwrap() - receipt["lease"]["iat"].as_i64().unwrap()
            <= 300
    );
    let ch = challenge(server.clone(), &provider, "auth").await;
    let payload = auth_payload(&ch, installation);
    let (status, response) = request(
        Some(server.clone()),
        "/v3/auth",
        Some(client.envelope(&provider, &payload, AUTH_TYPE)),
    )
    .await;
    assert_eq!(status, 200, "{response}");
    let lease = client.open(&provider, &response, LEASE_TYPE);
    assert_eq!(lease["request_id"], payload["request_id"]);
    assert_eq!(lease["subscription"], "basic");
    assert_eq!(
        lease["signing_key_thumbprint"],
        crypto::thumbprint(&client.signing_public()).unwrap()
    );
    assert!(lease.get("license_key").is_none());
    assert!(lease.get("email").is_none());
    let remaining: f64 =
        sqlx::query_scalar("SELECT rate_limit_remaining FROM authentication_keys WHERE key=$1")
            .bind(builder.key_string())
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(remaining, 6000.0);

    // Simulate returning after the ten-minute immutable-result retention.
    sqlx::query("DELETE FROM auth_v3_results")
        .execute(&pool)
        .await
        .unwrap();
    let ch = challenge(server.clone(), &provider, "recover").await;
    let payload = activation(
        &client,
        &ch,
        builder.key_string(),
        Some(builder.device_id()),
        "recover",
    );
    let (status, response) = request(
        Some(server),
        "/v3/activate",
        Some(client.envelope(&provider, &payload, ACTIVATION_TYPE)),
    )
    .await;
    assert_eq!(status, 200, "{response}");
    let recovered = client.open(&provider, &response, RECEIPT_TYPE);
    assert_eq!(recovered["installation_id"], installation);
    assert_eq!(recovered["requires_auth"], true);
    assert!(recovered.get("lease").is_none());
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM auth_v3_installations")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(count, 1);
    let raw: Option<Vec<u8>> =
        sqlx::query_scalar("SELECT credential_verifier FROM auth_v3_license_state LIMIT 1")
            .fetch_optional(&pool)
            .await
            .unwrap();
    assert_eq!(raw.unwrap().len(), 32);
}

#[actix_web::test]
async fn one_hundred_same_challenge_retries_have_one_effect_across_instances() {
    let pool = common::fresh_pool().await;
    let provider = Arc::new(FixtureProvider::new());
    let a = server(&pool, provider.clone()).await;
    let b = server(&pool, provider.clone()).await;
    let c = server(&pool, provider.clone()).await;
    let client = Client::new();
    let row = common::a_key().insert(&pool).await;
    let ch = challenge(a.clone(), &provider, "activate").await;
    let payload = activation(&client, &ch, &row.key, Some(&row.device_id), "activate");
    let envelope = client.envelope(&provider, &payload, ACTIVATION_TYPE);
    let mut tasks = Vec::new();
    for n in 0..100 {
        let server = [a.clone(), b.clone(), c.clone()][n % 3].clone();
        let envelope = envelope.clone();
        tasks.push(actix_web::rt::spawn(async move {
            request(Some(server), "/v3/activate", Some(envelope)).await
        }));
    }
    let mut responses = Vec::new();
    for task in tasks {
        responses.push(task.await.unwrap());
    }
    let mut original = None;
    for (status, response) in responses {
        assert_eq!(status, 200, "{response}");
        if let Some(original) = &original {
            assert_eq!(original, &response);
        } else {
            original = Some(response);
        }
    }
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM auth_v3_results")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(count, 1);
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM auth_v3_installations")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(count, 1);
    let count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM security_audit_log WHERE event_type='AuthV3Operation'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(count, 1);
    let mut conflict = payload.clone();
    conflict["client_nonce"] = json!(id());
    let (status, _) = request(
        Some(a),
        "/v3/activate",
        Some(client.envelope(&provider, &conflict, ACTIVATION_TYPE)),
    )
    .await;
    assert_eq!(status, 409);
}

#[actix_web::test]
async fn invalid_proofs_do_not_burn_challenges_or_replace_enrollment() {
    let pool = common::fresh_pool().await;
    let provider = Arc::new(FixtureProvider::new());
    let server = server(&pool, provider.clone()).await;
    let client = Client::new();
    let attacker = Client::new();
    let row = common::a_key().insert(&pool).await;
    let ch = challenge(server.clone(), &provider, "activate").await;
    let payload = activation(&client, &ch, &row.key, Some(&row.device_id), "activate");
    // Encrypting an attacker-signed request does not prove the claimed key.
    let kid = crypto::thumbprint(&client.signing_public()).unwrap();
    let wrong = crypto::sign_jws(&payload, &attacker.signing, ACTIVATION_TYPE, &kid).unwrap();
    let wrong = crypto::encrypt_jwe(
        &wrong,
        &provider.encryption_public(),
        REQUEST_ENVELOPE_TYPE,
        "server-enc",
    )
    .unwrap();
    assert_eq!(
        request(Some(server.clone()), "/v3/activate", Some(wrong))
            .await
            .0,
        400
    );
    let consumed: Option<String> =
        sqlx::query_scalar("SELECT consumed_request FROM auth_v3_challenges WHERE id=$1")
            .bind(ch["challenge_id"].as_str().unwrap())
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(consumed.is_none());
    let (status, response) = request(
        Some(server.clone()),
        "/v3/activate",
        Some(client.envelope(&provider, &payload, ACTIVATION_TYPE)),
    )
    .await;
    assert_eq!(status, 200, "{response}");
    let receipt = client.open(&provider, &response, ENROLLMENT_TYPE);
    let ch = challenge(server.clone(), &provider, "recover").await;
    let payload = activation(&attacker, &ch, &row.key, Some(&row.device_id), "recover");
    let (status, response) = request(
        Some(server.clone()),
        "/v3/activate",
        Some(attacker.envelope(&provider, &payload, ACTIVATION_TYPE)),
    )
    .await;
    assert_eq!(status, 401);
    assert_eq!(
        attacker.open(&provider, &response, DENIAL_TYPE)["reason"],
        "binding_mismatch"
    );
    let ch = challenge(server.clone(), &provider, "auth").await;
    let mut payload = auth_payload(&ch, receipt["installation_id"].as_str().unwrap());
    payload["path"] = json!("/v3/activate");
    assert_eq!(
        request(
            Some(server.clone()),
            "/v3/auth",
            Some(client.envelope(&provider, &payload, AUTH_TYPE))
        )
        .await
        .0,
        400
    );
    let mut bad = client
        .envelope(
            &provider,
            &activation(&client, &ch, &row.key, Some(&row.device_id), "activate"),
            ACTIVATION_TYPE,
        )
        .into_bytes();
    let n = bad.len() - 2;
    bad[n] = if bad[n] == b'A' { b'B' } else { b'A' };
    assert_eq!(
        request(
            Some(server),
            "/v3/activate",
            Some(String::from_utf8(bad).unwrap())
        )
        .await
        .0,
        400
    );
}

#[actix_web::test]
async fn committed_revocation_expiry_reassignment_and_signer_failure_fail_closed() {
    let pool = common::fresh_pool().await;
    let provider = Arc::new(FixtureProvider::new());
    let a = server(&pool, provider.clone()).await;
    let b = server(&pool, provider.clone()).await;
    let c = server(&pool, provider.clone()).await;
    let client = Client::new();
    let (builder, _, receipt) = enroll(&pool, a.clone(), &provider, &client).await;
    let installation = receipt["installation_id"].as_str().unwrap();
    sqlx::query("UPDATE authentication_keys SET deleted_at=clock_timestamp(),deleted_by='admin' WHERE key=$1")
        .bind(builder.key_string()).execute(&pool).await.unwrap();
    for server in [a.clone(), b, c] {
        let ch = challenge(server.clone(), &provider, "auth").await;
        let payload = auth_payload(&ch, installation);
        let (status, response) = request(
            Some(server),
            "/v3/auth",
            Some(client.envelope(&provider, &payload, AUTH_TYPE)),
        )
        .await;
        assert_eq!(status, 401);
        let denial = client.open(&provider, &response, DENIAL_TYPE);
        assert_eq!(denial["reason"], "revoked");
        assert!(denial["authorization_epoch"].as_i64().unwrap() > 1);
    }
    sqlx::query("UPDATE authentication_keys SET deleted_at=NULL,expired_at=$2 WHERE key=$1")
        .bind(builder.key_string())
        .bind(Utc::now() - Duration::seconds(1))
        .execute(&pool)
        .await
        .unwrap();
    let ch = challenge(a.clone(), &provider, "auth").await;
    let payload = auth_payload(&ch, installation);
    let (status, response) = request(
        Some(a.clone()),
        "/v3/auth",
        Some(client.envelope(&provider, &payload, AUTH_TYPE)),
    )
    .await;
    assert_eq!(status, 401);
    assert_eq!(
        client.open(&provider, &response, DENIAL_TYPE)["reason"],
        "expired"
    );
    sqlx::query(
        "UPDATE authentication_keys SET expired_at=NULL,device_id='replacement' WHERE key=$1",
    )
    .bind(builder.key_string())
    .execute(&pool)
    .await
    .unwrap();
    let ch = challenge(a.clone(), &provider, "auth").await;
    let payload = auth_payload(&ch, installation);
    let (status, response) = request(
        Some(a.clone()),
        "/v3/auth",
        Some(client.envelope(&provider, &payload, AUTH_TYPE)),
    )
    .await;
    assert_eq!(status, 401);
    assert_eq!(
        client.open(&provider, &response, DENIAL_TYPE)["reason"],
        "installation_revoked"
    );

    let row = common::a_key().insert(&pool).await;
    let ch = challenge(a.clone(), &provider, "activate").await;
    let payload = activation(&client, &ch, &row.key, Some(&row.device_id), "activate");
    provider.fail.store(true, Ordering::SeqCst);
    assert_eq!(
        request(
            Some(a.clone()),
            "/v3/activate",
            Some(client.envelope(&provider, &payload, ACTIVATION_TYPE))
        )
        .await
        .0,
        503
    );
    provider.fail.store(false, Ordering::SeqCst);
    let count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM auth_v3_license_state WHERE license_id=$1")
            .bind(row.id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(count, 0);
    let consumed: Option<String> =
        sqlx::query_scalar("SELECT consumed_request FROM auth_v3_challenges WHERE id=$1")
            .bind(ch["challenge_id"].as_str().unwrap())
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(consumed.is_none());
    assert_eq!(
        request(
            Some(a),
            "/v3/activate",
            Some(client.envelope(&provider, &payload, ACTIVATION_TYPE))
        )
        .await
        .0,
        200
    );
}

#[actix_web::test]
async fn duplicate_credentials_require_exact_license_mapping_and_legacy_floor_is_per_unit() {
    let pool = common::fresh_pool().await;
    let provider = Arc::new(FixtureProvider::new());
    let server = server(&pool, provider.clone()).await;
    let client = Client::new();
    let one = common::a_key()
        .with_key("same-legacy-key")
        .with_device("one")
        .insert(&pool)
        .await;
    let two = common::a_key()
        .with_key("same-legacy-key")
        .with_device("two")
        .insert(&pool)
        .await;
    let ch = challenge(server.clone(), &provider, "activate").await;
    let payload = activation(&client, &ch, &one.key, None, "activate");
    assert_eq!(
        request(
            Some(server.clone()),
            "/v3/activate",
            Some(client.envelope(&provider, &payload, ACTIVATION_TYPE))
        )
        .await
        .0,
        409
    );
    let payload = activation(&client, &ch, &one.key, Some("one"), "activate");
    assert_eq!(
        request(
            Some(server),
            "/v3/activate",
            Some(client.envelope(&provider, &payload, ACTIVATION_TYPE))
        )
        .await
        .0,
        200
    );
    use koentji::domain::authentication::{
        AuthKey, ConsumeOutcome, DeviceId, IssuedKeyRepository, RateLimitUsage,
    };
    let repo = koentji::infrastructure::postgres::PostgresIssuedKeyRepository::new(pool.clone());
    let migrated = repo
        .consume_quota(
            &AuthKey::parse(&one.key).unwrap(),
            &DeviceId::parse("one").unwrap(),
            RateLimitUsage::literal(1.0),
            Utc::now(),
        )
        .await
        .unwrap();
    assert!(
        matches!(migrated, ConsumeOutcome::Denied { .. }),
        "migrated unit must reject legacy"
    );
    let unmigrated = repo
        .consume_quota(
            &AuthKey::parse(&two.key).unwrap(),
            &DeviceId::parse("two").unwrap(),
            RateLimitUsage::literal(1.0),
            Utc::now(),
        )
        .await
        .unwrap();
    assert!(
        matches!(unmigrated, ConsumeOutcome::Allowed { .. }),
        "other legacy unit remains available"
    );
    for path in ["/v1/auth", "/v2/auth"] {
        assert_eq!(legacy_request(&pool, path, &one.key, "one").await.0, 401);
        let (status, body) = legacy_request(&pool, path, &two.key, "two").await;
        assert_eq!(status, 200);
        assert_eq!(body["status"], "success");
        assert_eq!(body["data"]["key"], two.key);
        assert_eq!(body["data"]["device"], "two");
        assert!(body["data"]["rate_limit_remaining"].is_i64());
    }
}

#[actix_web::test]
async fn disabled_service_parser_limits_and_expired_challenges_are_rejected() {
    assert_eq!(request(None, "/v3/keys", None).await.0, 503);
    let pool = common::fresh_pool().await;
    let provider = Arc::new(FixtureProvider::new());
    let server = server(&pool, provider.clone()).await;
    let duplicate=format!("{{\"v\":3,\"v\":3,\"product\":\"{PRODUCT}\",\"operation\":\"activate\",\"client_nonce\":\"{}\"}}",id());
    assert_eq!(
        request(Some(server.clone()), "/v3/challenge", Some(duplicate))
            .await
            .0,
        400
    );
    assert_eq!(
        request(
            Some(server.clone()),
            "/v3/activate",
            Some("A".repeat(32769))
        )
        .await
        .0,
        413
    );
    let client = Client::new();
    let row = common::a_key().insert(&pool).await;
    let ch = challenge(server.clone(), &provider, "activate").await;
    sqlx::query("UPDATE auth_v3_challenges SET created_at=statement_timestamp()-interval '61 seconds',expires_at=statement_timestamp()-interval '1 second' WHERE id=$1")
        .bind(ch["challenge_id"].as_str().unwrap()).execute(&pool).await.unwrap();
    let payload = activation(&client, &ch, &row.key, Some(&row.device_id), "activate");
    assert_eq!(
        request(
            Some(server),
            "/v3/activate",
            Some(client.envelope(&provider, &payload, ACTIVATION_TYPE))
        )
        .await
        .0,
        409
    );
}

#[actix_web::test]
async fn operator_reset_preserves_floor_and_identity_then_allows_new_keys() {
    let pool = common::fresh_pool().await;
    let provider = Arc::new(FixtureProvider::new());
    let server = server(&pool, provider.clone()).await;
    let old = Client::new();
    let (builder, _, receipt) = enroll(&pool, server.clone(), &provider, &old).await;
    let license_id: i32 = sqlx::query_scalar("SELECT id FROM authentication_keys WHERE key=$1")
        .bind(builder.key_string())
        .fetch_one(&pool)
        .await
        .unwrap();
    assert!(server
        .reset_installation(license_id, "test-operator")
        .await
        .unwrap());
    let ch = challenge(server.clone(), &provider, "recover").await;
    let payload = activation(
        &old,
        &ch,
        builder.key_string(),
        Some(builder.device_id()),
        "recover",
    );
    assert_eq!(
        request(
            Some(server.clone()),
            "/v3/activate",
            Some(old.envelope(&provider, &payload, ACTIVATION_TYPE))
        )
        .await
        .0,
        401
    );
    let fresh = Client::new();
    let proposed_pairs = [
        Client {
            signing: old.signing.clone(),
            encryption: old.encryption.clone(),
        },
        Client {
            signing: old.signing.clone(),
            encryption: fresh.encryption.clone(),
        },
        Client {
            signing: fresh.signing.clone(),
            encryption: old.encryption.clone(),
        },
        // Retired material cannot return in the other cryptographic role.
        Client {
            signing: old.encryption.clone(),
            encryption: fresh.encryption.clone(),
        },
        Client {
            signing: fresh.signing.clone(),
            encryption: old.signing.clone(),
        },
    ];
    for proposed in proposed_pairs {
        let ch = challenge(server.clone(), &provider, "activate").await;
        let payload = activation(
            &proposed,
            &ch,
            builder.key_string(),
            Some(builder.device_id()),
            "activate",
        );
        let (status, response) = request(
            Some(server.clone()),
            "/v3/activate",
            Some(proposed.envelope(&provider, &payload, ACTIVATION_TYPE)),
        )
        .await;
        assert_eq!(status, 401, "{response}");
        assert_eq!(
            proposed.open(&provider, &response, DENIAL_TYPE)["reason"],
            "retired_key"
        );
    }
    let active_before_replacement: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM auth_v3_installations WHERE license_id=$1 AND revoked_at IS NULL",
    )
    .bind(license_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        active_before_replacement, 0,
        "retired pairs cannot create another identity"
    );
    let new = Client::new();
    let ch = challenge(server.clone(), &provider, "activate").await;
    let payload = activation(
        &new,
        &ch,
        builder.key_string(),
        Some(builder.device_id()),
        "activate",
    );
    let (status, response) = request(
        Some(server.clone()),
        "/v3/activate",
        Some(new.envelope(&provider, &payload, ACTIVATION_TYPE)),
    )
    .await;
    assert_eq!(status, 200, "{response}");
    let new_receipt = new.open(&provider, &response, ENROLLMENT_TYPE);
    assert_ne!(new_receipt["installation_id"], receipt["installation_id"]);
    assert_eq!(new_receipt["license_id"], receipt["license_id"]);
    assert!(
        new_receipt["authorization_epoch"].as_i64().unwrap()
            > receipt["authorization_epoch"].as_i64().unwrap()
    );
    let ch = challenge(server.clone(), &provider, "auth").await;
    let payload = auth_payload(&ch, receipt["installation_id"].as_str().unwrap());
    let (status, response) = request(
        Some(server.clone()),
        "/v3/auth",
        Some(old.envelope(&provider, &payload, AUTH_TYPE)),
    )
    .await;
    assert_eq!(status, 401);
    assert_eq!(
        old.open(&provider, &response, DENIAL_TYPE)["reason"],
        "installation_revoked"
    );
    let ch = challenge(server.clone(), &provider, "recover").await;
    let payload = activation(
        &old,
        &ch,
        builder.key_string(),
        Some(builder.device_id()),
        "recover",
    );
    let (status, response) = request(
        Some(server),
        "/v3/activate",
        Some(old.envelope(&provider, &payload, ACTIVATION_TYPE)),
    )
    .await;
    assert_eq!(status, 401);
    assert_eq!(
        old.open(&provider, &response, DENIAL_TYPE)["reason"],
        "binding_mismatch"
    );
    let floors: Vec<i16> =
        sqlx::query_scalar("SELECT protocol_floor FROM auth_v3_license_state WHERE license_id=$1")
            .bind(license_id)
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(floors, vec![3]);
    let active: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM auth_v3_installations WHERE license_id=$1 AND revoked_at IS NULL",
    )
    .bind(license_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(active, 1);
}

#[actix_web::test]
async fn durable_audit_failure_rolls_back_enrollment_result_and_challenge() {
    let pool = common::fresh_pool().await;
    let provider = Arc::new(FixtureProvider::new());
    let server = server(&pool, provider.clone()).await;
    let client = Client::new();
    let row = common::a_key().insert(&pool).await;
    let ch = challenge(server.clone(), &provider, "activate").await;
    let payload = activation(&client, &ch, &row.key, Some(&row.device_id), "activate");
    sqlx::raw_sql("CREATE OR REPLACE FUNCTION reject_v3_test_audit() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RAISE EXCEPTION 'test rejection'; END; $$;
        CREATE TRIGGER reject_v3_test_audit BEFORE INSERT ON security_audit_log FOR EACH ROW WHEN (NEW.event_type='AuthV3Operation') EXECUTE FUNCTION reject_v3_test_audit();")
        .execute(&pool).await.unwrap();
    let (status, response) = request(
        Some(server.clone()),
        "/v3/activate",
        Some(client.envelope(&provider, &payload, ACTIVATION_TYPE)),
    )
    .await;
    sqlx::raw_sql("DROP TRIGGER reject_v3_test_audit ON security_audit_log; DROP FUNCTION reject_v3_test_audit();").execute(&pool).await.unwrap();
    assert_eq!(status, 503, "{response}");
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM auth_v3_license_state")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(count, 0);
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM auth_v3_results")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(count, 0);
    let consumed: Option<String> =
        sqlx::query_scalar("SELECT consumed_request FROM auth_v3_challenges WHERE id=$1")
            .bind(ch["challenge_id"].as_str().unwrap())
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(consumed.is_none());
    assert_eq!(
        request(
            Some(server),
            "/v3/activate",
            Some(client.envelope(&provider, &payload, ACTIVATION_TYPE))
        )
        .await
        .0,
        200
    );
}

#[actix_web::test]
async fn public_challenge_limits_are_shared_and_capacity_is_bounded() {
    let pool = common::fresh_pool().await;
    let provider = Arc::new(FixtureProvider::new());
    let a = server(&pool, provider.clone()).await;
    let b = server(&pool, provider.clone()).await;
    let c = server(&pool, provider).await;
    let nodes = [a.clone(), b, c];
    let mut limited = false;
    // Allow a minute boundary without weakening the shared-state check:
    // 241 attempts cannot exhaust three independent 120-attempt buckets.
    // A shared bucket reaches its limit within this budget even if it
    // rolls over once while the API requests run.
    for n in 0..241 {
        let status = request(
            Some(nodes[n % 3].clone()),
            "/v3/challenge",
            Some("{}".into()),
        )
        .await
        .0;
        if status == 429 {
            assert!(n >= 120);
            limited = true;
            break;
        }
        assert_eq!(status, 400);
    }
    assert!(
        limited,
        "all service instances must share the source budget"
    );
    sqlx::query("TRUNCATE auth_v3_limits")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO auth_v3_challenges(id,product,operation,client_nonce,encryption_kid,created_at,expires_at)
        SELECT 'capacity_'||n,'retailplay-addon','activate','fixture','server-enc',clock_timestamp(),clock_timestamp()+interval '59 seconds' FROM generate_series(1,10000) n")
        .execute(&pool).await.unwrap();
    let (status, _) = request(
        Some(a),
        "/v3/challenge",
        Some(
            json!({"v":3,"product":PRODUCT,"operation":"activate","client_nonce":id()}).to_string(),
        ),
    )
    .await;
    assert_eq!(status, 429);
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM auth_v3_challenges")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(count, 10000);
}

#[actix_web::test]
async fn generic_credential_updates_cannot_leave_an_old_v3_verifier_active() {
    let pool = common::fresh_pool().await;
    let provider = Arc::new(FixtureProvider::new());
    let server = server(&pool, provider.clone()).await;
    let client = Client::new();
    let (builder, _, receipt) = enroll(&pool, server, &provider, &client).await;
    let before:(String,i64,Vec<u8>)=sqlx::query_as("SELECT ak.key,s.authorization_epoch,s.credential_verifier FROM authentication_keys ak JOIN auth_v3_license_state s ON s.license_id=ak.id WHERE ak.key=$1")
        .bind(builder.key_string()).fetch_one(&pool).await.unwrap();
    let rejected=sqlx::query("UPDATE authentication_keys SET key='replacement-credential',updated_by='operator' WHERE key=$1")
        .bind(builder.key_string()).execute(&pool).await;
    assert!(
        rejected.is_err(),
        "generic updates must not preserve a verifier for the old credential"
    );
    let after:(String,i64,Vec<u8>)=sqlx::query_as("SELECT ak.key,s.authorization_epoch,s.credential_verifier FROM authentication_keys ak JOIN auth_v3_license_state s ON s.license_id=ak.id WHERE ak.key=$1")
        .bind(builder.key_string()).fetch_one(&pool).await.unwrap();
    assert_eq!(
        before, after,
        "credential, epoch and verifier must roll back together"
    );
    let retired: Option<chrono::DateTime<Utc>> =
        sqlx::query_scalar("SELECT revoked_at FROM auth_v3_installations WHERE id=$1")
            .bind(receipt["installation_id"].as_str().unwrap())
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(
        retired.is_none(),
        "a rejected update must not mutate installation state"
    );
}

#[actix_web::test]
async fn encoded_v3_bodies_are_rejected_before_payload_decompression() {
    let app = test::init_service(App::new().configure(configure)).await;
    for path in ["/v3/challenge", "/v3/activate", "/v3/auth"] {
        let req = test::TestRequest::post()
            .uri(path)
            .insert_header(("Content-Encoding", "gzip"))
            .set_payload("invalid compressed input that must never reach an extractor")
            .to_request();
        let res = test::call_service(&app, req).await;
        assert_eq!(res.status().as_u16(), 415);
    }
}
