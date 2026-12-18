//! Full server API trial using real JOSE envelopes and disposable PostgreSQL.
#![cfg(feature = "ssr")]

mod common;

const PRODUCT: &str = "example-addon";
const OTHER_PRODUCT: &str = "Sample_2.0-addon";

use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

use actix_web::{test, web, App};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use chrono::{DateTime, Duration, Utc};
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
        crypto::sign_jws(&json!({"v":3,"product":self.product_scope(),"epoch":1,"iat":Utc::now().timestamp(),"exp":Utc::now().timestamp()+3600,
            "signing_keys":[{"kid":"server-sign","jwk":self.signing_public()}],"encryption_keys":[{"kid":"server-enc","jwk":self.encryption_public()}]}),&self.root,MANIFEST_TYPE,"root").unwrap()
    }
    fn product_scope(&self) -> &str {
        "*"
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
    product_challenge(server, provider, operation, PRODUCT).await
}
fn assert_product(claims: &Value, product: &str) {
    assert_eq!(claims["product"], product);
    assert_eq!(claims["aud"], product);
}
async fn product_challenge(
    server: Arc<V3Server>,
    provider: &FixtureProvider,
    operation: &str,
    product: &str,
) -> Value {
    let nonce = id();
    let (status, token) = request(
        Some(server),
        "/v3/challenge",
        Some(
            json!({"v":3,"product":product,"operation":operation,"client_nonce":nonce}).to_string(),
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
    assert_product(&claims, product);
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
    let mut payload = json!({"v":3,"product":challenge["product"],"aud":"koentji","operation":operation,"method":"POST","path":"/v3/activate",
        "request_id":id(),"challenge_id":challenge["challenge_id"],"client_nonce":challenge["client_nonce"],
        "license_key":credential,"signing_jwk":client.signing_public(),"encryption_jwk":client.encryption_public()});
    if let Some(device) = device {
        payload["legacy_device"] = json!(device);
    }
    payload
}
fn auth_payload(challenge: &Value, installation: &str) -> Value {
    json!({"v":3,"product":challenge["product"],"aud":"koentji","operation":"auth","method":"POST","path":"/v3/auth",
        "request_id":id(),"challenge_id":challenge["challenge_id"],"client_nonce":challenge["client_nonce"],"installation_id":installation})
}
async fn quota_state(pool: &sqlx::PgPool, license_id: i32) -> (f64, Option<DateTime<Utc>>) {
    sqlx::query_as(
        "SELECT rate_limit_remaining,rate_limit_updated_at FROM authentication_keys WHERE id=$1",
    )
    .bind(license_id)
    .fetch_one(pool)
    .await
    .unwrap()
}
async fn last_auth_version(pool: &sqlx::PgPool, license_id: i32) -> Option<i16> {
    sqlx::query_scalar("SELECT last_auth_version FROM authentication_keys WHERE id=$1")
        .bind(license_id)
        .fetch_one(pool)
        .await
        .unwrap()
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
async fn products_are_concrete_and_bound_to_challenges_installations_and_retries() {
    let pool = common::fresh_pool().await;
    let provider = Arc::new(FixtureProvider::new());
    let server = server(&pool, provider.clone()).await;
    for product in ["", "*", ".addon", "a/b", "a b", "x\n", "é", &"x".repeat(65)] {
        let body = json!({"v":3,"product":product,"operation":"activate","client_nonce":id()});
        assert_eq!(
            request(
                Some(server.clone()),
                "/v3/challenge",
                Some(body.to_string())
            )
            .await
            .0,
            400
        );
    }
    product_challenge(server.clone(), &provider, "activate", &"x".repeat(64)).await;
    let client = Client::new();
    let row = common::a_key()
        .with_subscription("basic")
        .insert(&pool)
        .await;
    let proof = product_challenge(server.clone(), &provider, "activate", OTHER_PRODUCT).await;
    let mut claims = activation(&client, &proof, &row.key, None, "activate");
    for (product, expected) in [("*", 400), (PRODUCT, 409)] {
        claims["product"] = json!(product);
        let token = client.envelope(&provider, &claims, ACTIVATION_TYPE);
        assert_eq!(
            request(Some(server.clone()), "/v3/activate", Some(token))
                .await
                .0,
            expected
        );
    }
    // A mismatched request must leave the original challenge usable.
    claims["product"] = json!(OTHER_PRODUCT);
    let token = client.envelope(&provider, &claims, ACTIVATION_TYPE);
    let original = request(Some(server.clone()), "/v3/activate", Some(token.clone())).await;
    assert_eq!(original.0, 200);
    let receipt = client.open(&provider, &original.1, ENROLLMENT_TYPE);
    assert_product(&receipt, OTHER_PRODUCT);
    assert_product(&receipt["lease"], OTHER_PRODUCT);
    let installation = receipt["installation_id"].as_str().unwrap();
    assert_eq!(
        request(Some(server.clone()), "/v3/activate", Some(token)).await,
        original
    );
    claims["product"] = json!(PRODUCT);
    let relabeled = client.envelope(&provider, &claims, ACTIVATION_TYPE);
    assert_eq!(
        request(Some(server.clone()), "/v3/activate", Some(relabeled))
            .await
            .0,
        409
    );

    for operation in ["auth", "recover", "activate"] {
        for product in [PRODUCT, OTHER_PRODUCT] {
            let proof = product_challenge(server.clone(), &provider, operation, product).await;
            let (path, token) = if operation == "auth" {
                let payload = auth_payload(&proof, installation);
                ("/v3/auth", client.envelope(&provider, &payload, AUTH_TYPE))
            } else {
                let payload = activation(&client, &proof, &row.key, None, operation);
                (
                    "/v3/activate",
                    client.envelope(&provider, &payload, ACTIVATION_TYPE),
                )
            };
            let (status, response) = request(Some(server.clone()), path, Some(token)).await;
            let claims = if product == OTHER_PRODUCT {
                if operation == "activate" {
                    assert_eq!(status, 409, "{response}");
                    continue;
                }
                assert_eq!(status, 200);
                let typ = if operation == "auth" {
                    LEASE_TYPE
                } else {
                    RECEIPT_TYPE
                };
                client.open(&provider, &response, typ)
            } else {
                assert_eq!(status, 401);
                let denial = client.open(&provider, &response, DENIAL_TYPE);
                assert_eq!(denial["reason"], "binding_mismatch");
                denial
            };
            assert_product(&claims, product);
            assert_eq!(claims["installation_id"], installation);
        }
    }
    assert_eq!(quota_state(&pool, row.id).await.0, 5999.0);
}

#[actix_web::test]
async fn signed_bootstrap_activation_renewal_and_recovery_charge_only_renewal() {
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
    assert_eq!(manifest["product"], "*");
    let (builder, _, receipt) = enroll(&pool, server.clone(), &provider, &client).await;
    let installation = receipt["installation_id"].as_str().unwrap();
    let license_id: i32 =
        sqlx::query_scalar("SELECT license_id FROM auth_v3_installations WHERE id=$1")
            .bind(installation)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(quota_state(&pool, license_id).await, (6000.0, None));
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
    let renewed_quota = quota_state(&pool, license_id).await;
    assert_eq!(renewed_quota.0, 5999.0);
    assert!(renewed_quota.1.is_some());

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
    assert_eq!(quota_state(&pool, license_id).await, renewed_quota);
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
    let row = common::a_key().with_rate_limit(1.0).insert(&pool).await;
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
        Some(a.clone()),
        "/v3/activate",
        Some(client.envelope(&provider, &conflict, ACTIVATION_TYPE)),
    )
    .await;
    assert_eq!(status, 409);
    assert_eq!(quota_state(&pool, row.id).await, (1.0, None));

    let receipt = client.open(&provider, &original.unwrap(), ENROLLMENT_TYPE);
    let installation = receipt["installation_id"].as_str().unwrap();
    let ch = challenge(a.clone(), &provider, "auth").await;
    let payload = auth_payload(&ch, installation);
    let envelope = client.envelope(&provider, &payload, AUTH_TYPE);
    let (first, second, third) = tokio::join!(
        request(Some(a), "/v3/auth", Some(envelope.clone())),
        request(Some(b), "/v3/auth", Some(envelope.clone())),
        request(Some(c), "/v3/auth", Some(envelope)),
    );
    assert_eq!(first.0, 200, "{}", first.1);
    assert_eq!(first, second);
    assert_eq!(first, third);
    assert_eq!(
        client.open(&provider, &first.1, LEASE_TYPE)["installation_id"],
        installation
    );
    assert_eq!(quota_state(&pool, row.id).await.0, 0.0);
    let count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM auth_v3_results WHERE operation='auth'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(count, 1);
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
async fn duplicate_credentials_keep_exact_v3_mapping_and_same_row_legacy_access() {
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
    let ambiguous = activation(&client, &ch, &one.key, None, "activate");
    assert_eq!(
        request(
            Some(server.clone()),
            "/v3/activate",
            Some(client.envelope(&provider, &ambiguous, ACTIVATION_TYPE))
        )
        .await
        .0,
        409
    );
    let payload = activation(&client, &ch, &one.key, Some("one"), "activate");
    let (status, response) = request(
        Some(server.clone()),
        "/v3/activate",
        Some(client.envelope(&provider, &payload, ACTIVATION_TYPE)),
    )
    .await;
    assert_eq!(status, 200, "{response}");
    let receipt = client.open(&provider, &response, ENROLLMENT_TYPE);
    let installation = receipt["installation_id"].as_str().unwrap();
    for path in ["/v1/auth", "/v2/auth"] {
        for row in [&one, &two] {
            let (status, body) = legacy_request(&pool, path, &row.key, &row.device_id).await;
            assert_eq!(status, 200, "{path}: {body}");
            assert_eq!(body["status"], "success");
            assert_eq!(body["data"]["key"], row.key);
            assert_eq!(body["data"]["device"], row.device_id);
            assert!(body["data"]["rate_limit_remaining"].is_i64());
        }
        assert_eq!(
            legacy_request(&pool, path, &one.key, "unregistered-device")
                .await
                .0,
            401
        );
    }
    let before: Vec<(i32, f64)> = sqlx::query_as(
        "SELECT id,rate_limit_remaining FROM authentication_keys WHERE key=$1 ORDER BY id",
    )
    .bind(&one.key)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(before, vec![(one.id, 5999.0), (two.id, 5999.0)]);
    let ch = challenge(server.clone(), &provider, "auth").await;
    let payload = auth_payload(&ch, installation);
    let (status, response) = request(
        Some(server),
        "/v3/auth",
        Some(client.envelope(&provider, &payload, AUTH_TYPE)),
    )
    .await;
    assert_eq!(status, 200, "{response}");
    assert_eq!(
        client.open(&provider, &response, LEASE_TYPE)["installation_id"],
        installation
    );
    let after: Vec<(i32, f64)> = sqlx::query_as(
        "SELECT id,rate_limit_remaining FROM authentication_keys WHERE key=$1 ORDER BY id",
    )
    .bind(&one.key)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(
        after,
        vec![(one.id, 5998.0), (two.id, 5999.0)],
        "v3 renewal consumes the quota of its bound key row"
    );
    let mapping:(i32,i16)=sqlx::query_as("SELECT i.license_id,s.protocol_floor FROM auth_v3_installations i JOIN auth_v3_license_state s ON s.license_id=i.license_id WHERE i.id=$1")
        .bind(installation).fetch_one(&pool).await.unwrap();
    assert_eq!(
        mapping,
        (one.id, 1),
        "v3 identity is bound to one exact row without disabling legacy"
    );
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
async fn admin_device_reset_allows_new_legacy_and_v3_devices() {
    use actix_web::http::header;
    use koentji::{
        admin_session::{AdminSessionMiddleware, Session},
        domain::authentication::AuthCachePort,
        infrastructure::cache::MokaAuthCache,
        models::KeyListResponse,
        server::key_service::{ListKeys, ResetDevice},
    };
    use leptos::server_fn::ServerFn;

    let pool = common::fresh_pool().await;
    let provider = Arc::new(FixtureProvider::new());
    let server = server(&pool, provider.clone()).await;
    let old = Client::new();
    let (builder, _, receipt) = enroll(&pool, server.clone(), &provider, &old).await;
    let cache: Arc<dyn AuthCachePort> = Arc::new(MokaAuthCache::new(900));
    let app = test::init_service(
        App::new()
            .app_data(web::Data::new(pool.clone()))
            .app_data(web::Data::new(cache))
            .wrap(AdminSessionMiddleware::new(cookie::Key::generate(), false))
            .route(
                "/session",
                web::post().to(|session: Session| async move {
                    session.insert("username", "device-admin").unwrap();
                    actix_web::HttpResponse::Ok().finish()
                }),
            )
            .route("/api/{tail:.*}", leptos_actix::handle_server_fns()),
    )
    .await;
    let login =
        test::call_service(&app, test::TestRequest::post().uri("/session").to_request()).await;
    let cookie = login
        .headers()
        .get(header::SET_COOKIE)
        .unwrap()
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap();
    let list = || {
        test::TestRequest::post()
            .uri(ListKeys::PATH)
            .insert_header((header::COOKIE, cookie))
            .set_form(ListKeys {
                page: 1,
                search: String::new(),
                subscription: String::new(),
                status: String::new(),
            })
            .to_request()
    };
    let before: KeyListResponse = test::call_and_read_body_json(&app, list()).await;
    let key = &before.keys[0];
    assert_eq!(
        key.v3_installation_id.as_deref(),
        Some(receipt["installation_id"].as_str().unwrap())
    );
    let reset = || {
        test::TestRequest::post()
            .uri(ResetDevice::PATH)
            .set_form(ResetDevice {
                id: key.id,
                expected_device_id: key.device_id.clone(),
                expected_installation_id: key.v3_installation_id.clone(),
            })
    };
    let denied = test::call_service(&app, reset().to_request()).await;
    assert!(!denied.status().is_success());
    let response = test::call_service(
        &app,
        reset().insert_header((header::COOKIE, cookie)).to_request(),
    )
    .await;
    assert!(response.status().is_success());
    let after: KeyListResponse = test::call_and_read_body_json(&app, list()).await;
    let updated = &after.keys[0];
    assert_eq!(updated.device_id, "-");
    assert_eq!(updated.v3_installation_id, None);
    assert!(updated.v3_previously_enrolled);
    assert_eq!(updated.rate_limit_remaining, key.rate_limit_remaining);
    assert_eq!(updated.updated_by.as_deref(), Some("device-admin"));

    let ch = challenge(server.clone(), &provider, "auth").await;
    let payload = auth_payload(&ch, key.v3_installation_id.as_deref().unwrap());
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

    let fresh = Client::new();
    let ch = challenge(server.clone(), &provider, "activate").await;
    let payload = activation(&fresh, &ch, builder.key_string(), None, "activate");
    let (status, response) = request(
        Some(server),
        "/v3/activate",
        Some(fresh.envelope(&provider, &payload, ACTIVATION_TYPE)),
    )
    .await;
    assert_eq!(status, 200);
    let new_receipt = fresh.open(&provider, &response, ENROLLMENT_TYPE);
    assert_ne!(new_receipt["installation_id"], receipt["installation_id"]);
    for path in ["/v1/auth", "/v2/auth"] {
        assert_eq!(
            legacy_request(&pool, path, builder.key_string(), "replacement")
                .await
                .0,
            200
        );
    }
    let rebound: KeyListResponse = test::call_and_read_body_json(&app, list()).await;
    assert_eq!(rebound.keys[0].device_id, "replacement");
    assert_eq!(
        rebound.keys[0].v3_installation_id.as_deref(),
        new_receipt["installation_id"].as_str()
    );
}

#[actix_web::test]
async fn operator_reset_preserves_legacy_access_and_identity_then_allows_new_keys() {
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
    for path in ["/v1/auth", "/v2/auth"] {
        assert_eq!(
            legacy_request(&pool, path, builder.key_string(), builder.device_id())
                .await
                .0,
            200,
            "v3 installation reset must not revoke eligible legacy authentication"
        );
    }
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
        let ch = product_challenge(server.clone(), &provider, "activate", OTHER_PRODUCT).await;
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
    let ch = product_challenge(server.clone(), &provider, "activate", OTHER_PRODUCT).await;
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
    assert_product(&new_receipt, OTHER_PRODUCT);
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
    assert_eq!(floors, vec![1]);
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
async fn failed_enrollment_and_renewal_roll_back_operation_state() {
    let pool = common::fresh_pool().await;
    let provider = Arc::new(FixtureProvider::new());
    let server = server(&pool, provider.clone()).await;
    let client = Client::new();
    let row = common::a_key().insert(&pool).await;
    let ch = challenge(server.clone(), &provider, "activate").await;
    let payload = activation(&client, &ch, &row.key, Some(&row.device_id), "activate");
    let reject_audit = "CREATE OR REPLACE FUNCTION reject_v3_test_audit() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RAISE EXCEPTION 'test rejection'; END; $$;
        CREATE TRIGGER reject_v3_test_audit BEFORE INSERT ON security_audit_log FOR EACH ROW WHEN (NEW.event_type='AuthV3Operation') EXECUTE FUNCTION reject_v3_test_audit();";
    let restore_audit = "DROP TRIGGER reject_v3_test_audit ON security_audit_log; DROP FUNCTION reject_v3_test_audit();";
    sqlx::raw_sql(reject_audit).execute(&pool).await.unwrap();
    let (status, response) = request(
        Some(server.clone()),
        "/v3/activate",
        Some(client.envelope(&provider, &payload, ACTIVATION_TYPE)),
    )
    .await;
    sqlx::raw_sql(restore_audit).execute(&pool).await.unwrap();
    assert_eq!(status, 503, "{response}");
    assert_eq!(last_auth_version(&pool, row.id).await, None);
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
    let (status, response) = request(
        Some(server.clone()),
        "/v3/activate",
        Some(client.envelope(&provider, &payload, ACTIVATION_TYPE)),
    )
    .await;
    assert_eq!(status, 200, "{response}");

    let receipt = client.open(&provider, &response, ENROLLMENT_TYPE);
    let installation = receipt["installation_id"].as_str().unwrap();
    assert_eq!(
        legacy_request(&pool, "/v2/auth", &row.key, &row.device_id)
            .await
            .0,
        200
    );
    assert_eq!(last_auth_version(&pool, row.id).await, Some(2));
    let proof = challenge(server.clone(), &provider, "auth").await;
    let payload = auth_payload(&proof, installation);
    let envelope = client.envelope(&provider, &payload, AUTH_TYPE);
    let quota_before_renewal = quota_state(&pool, row.id).await;

    provider.fail.store(true, Ordering::SeqCst);
    let (status, response) =
        request(Some(server.clone()), "/v3/auth", Some(envelope.clone())).await;
    provider.fail.store(false, Ordering::SeqCst);
    assert_eq!(status, 503, "{response}");
    assert_eq!(quota_state(&pool, row.id).await, quota_before_renewal);
    assert_eq!(last_auth_version(&pool, row.id).await, Some(2));

    sqlx::raw_sql(reject_audit).execute(&pool).await.unwrap();
    let (status, response) =
        request(Some(server.clone()), "/v3/auth", Some(envelope.clone())).await;
    sqlx::raw_sql(restore_audit).execute(&pool).await.unwrap();
    assert_eq!(status, 503, "{response}");
    assert_eq!(quota_state(&pool, row.id).await, quota_before_renewal);
    assert_eq!(last_auth_version(&pool, row.id).await, Some(2));
    let count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM auth_v3_results WHERE operation='auth'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(count, 0);

    let (status, response) =
        request(Some(server.clone()), "/v3/auth", Some(envelope.clone())).await;
    assert_eq!(status, 200, "{response}");
    assert_eq!(last_auth_version(&pool, row.id).await, Some(3));
    assert_eq!(
        quota_state(&pool, row.id).await.0,
        quota_before_renewal.0 - 1.0
    );

    assert_eq!(
        legacy_request(&pool, "/v1/auth", &row.key, &row.device_id)
            .await
            .0,
        200
    );
    assert_eq!(last_auth_version(&pool, row.id).await, Some(1));
    assert_eq!(
        request(Some(server), "/v3/auth", Some(envelope)).await,
        (200, response)
    );
    assert_eq!(last_auth_version(&pool, row.id).await, Some(1));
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
        SELECT 'capacity_'||n,$1,'activate','fixture','server-enc',clock_timestamp(),clock_timestamp()+interval '59 seconds' FROM generate_series(1,10000) n")
        .bind(PRODUCT)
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

async fn renewed_claims(
    server: Arc<V3Server>,
    provider: &FixtureProvider,
    client: &Client,
    installation: &str,
) -> (u16, Value) {
    let proof = challenge(server.clone(), provider, "auth").await;
    let payload = auth_payload(&proof, installation);
    let (status, response) = request(
        Some(server),
        "/v3/auth",
        Some(client.envelope(provider, &payload, AUTH_TYPE)),
    )
    .await;
    let typ = match status {
        200 => LEASE_TYPE,
        401 => DENIAL_TYPE,
        _ => panic!("unexpected v3 renewal response {status}: {response}"),
    };
    (status, client.open(provider, &response, typ))
}

#[actix_web::test]
async fn legacy_and_renewal_cannot_both_spend_the_last_shared_unit() {
    let pool = common::fresh_pool().await;
    let provider = Arc::new(FixtureProvider::new());
    let server = server(&pool, provider.clone()).await;
    let client = Client::new();
    let (key, _, receipt) = enroll(&pool, server.clone(), &provider, &client).await;
    let license_id: i32 = sqlx::query_scalar(
        "UPDATE authentication_keys SET rate_limit_remaining=1, rate_limit_updated_at=clock_timestamp()
         WHERE key=$1 RETURNING id",
    )
    .bind(key.key_string())
    .fetch_one(&pool)
    .await
    .unwrap();
    let challenge = challenge(server.clone(), &provider, "auth").await;
    let payload = auth_payload(&challenge, receipt["installation_id"].as_str().unwrap());
    let envelope = client.envelope(&provider, &payload, AUTH_TYPE);
    let (renewal, legacy) = tokio::join!(
        request(Some(server), "/v3/auth", Some(envelope)),
        legacy_request(&pool, "/v2/auth", key.key_string(), key.device_id()),
    );
    let remaining = quota_state(&pool, license_id).await.0;
    match (renewal.0, legacy.0) {
        (200, 429) => assert_eq!(remaining, 0.0),
        (429, 200) => assert_eq!(remaining, 0.5),
        statuses => panic!("expected only one successful consumer, got {statuses:?}"),
    }
}

#[actix_web::test]
async fn enrolled_row_keeps_legacy_policy_checks_and_v3_proof_integrity() {
    let pool = common::fresh_pool().await;
    let provider = Arc::new(FixtureProvider::new());
    let server = server(&pool, provider.clone()).await;
    let client = Client::new();
    let row = common::a_key()
        .with_subscription("basic")
        .with_rate_limit(3.5)
        .with_interval("hourly")
        .insert(&pool)
        .await;
    let proof = challenge(server.clone(), &provider, "activate").await;
    let payload = activation(&client, &proof, &row.key, Some(&row.device_id), "activate");
    let (status, response) = request(
        Some(server.clone()),
        "/v3/activate",
        Some(client.envelope(&provider, &payload, ACTIVATION_TYPE)),
    )
    .await;
    assert_eq!(status, 200, "{response}");
    let receipt = client.open(&provider, &response, ENROLLMENT_TYPE);
    let installation = receipt["installation_id"].as_str().unwrap();
    for path in ["/v1/auth", "/v2/auth"] {
        assert_eq!(
            legacy_request(&pool, path, &row.key, &row.device_id)
                .await
                .0,
            200
        );
        let (status, body) = legacy_request(&pool, path, &row.key, "wrong-device").await;
        assert_eq!(status, 401);
        assert_eq!(
            body["error"]["en"],
            "Authentication key invalid or not exists in our system."
        );
    }
    assert_eq!(
        quota_state(&pool, row.id).await.0,
        2.5,
        "only the two valid legacy requests consume half a unit each"
    );
    let (status, lease) = renewed_claims(server.clone(), &provider, &client, installation).await;
    assert_eq!(status, 200);
    assert_eq!(lease["installation_id"], installation);
    let quota_after_renewal = quota_state(&pool, row.id).await;
    assert_eq!(quota_after_renewal.0, 1.5);

    // Coexistence cannot authorize v3 using another installation's proof.
    let proof = challenge(server.clone(), &provider, "auth").await;
    let payload = auth_payload(&proof, installation);
    let attacker = Client::new();
    let victim_kid = crypto::thumbprint(&client.signing_public()).unwrap();
    let forged = crypto::sign_jws(&payload, &attacker.signing, AUTH_TYPE, &victim_kid).unwrap();
    let forged = crypto::encrypt_jwe(
        &forged,
        &provider.encryption_public(),
        REQUEST_ENVELOPE_TYPE,
        "server-enc",
    )
    .unwrap();
    assert_eq!(
        request(Some(server.clone()), "/v3/auth", Some(forged))
            .await
            .0,
        400
    );
    let consumed: Option<String> =
        sqlx::query_scalar("SELECT consumed_request FROM auth_v3_challenges WHERE id=$1")
            .bind(proof["challenge_id"].as_str().unwrap())
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(
        consumed.is_none(),
        "invalid proof cannot consume the legitimate challenge"
    );
    assert_eq!(quota_state(&pool, row.id).await, quota_after_renewal);
    assert_eq!(
        request(
            Some(server.clone()),
            "/v3/auth",
            Some(client.envelope(&provider, &payload, AUTH_TYPE))
        )
        .await
        .0,
        200
    );
    let quota_before_denials = quota_state(&pool, row.id).await;
    assert_eq!(quota_before_denials.0, 0.5);

    sqlx::query("UPDATE authentication_keys SET deleted_at=statement_timestamp(),deleted_by='coexistence-test' WHERE id=$1")
        .bind(row.id).execute(&pool).await.unwrap();
    for path in ["/v1/auth", "/v2/auth"] {
        let (status, body) = legacy_request(&pool, path, &row.key, &row.device_id).await;
        assert_eq!(status, 401);
        assert!(body["error"]["en"]
            .as_str()
            .unwrap()
            .contains("already revoked"));
    }
    let (status, denial) = renewed_claims(server.clone(), &provider, &client, installation).await;
    assert_eq!(status, 401);
    assert_eq!(denial["reason"], "revoked");

    sqlx::query(
        "UPDATE authentication_keys SET deleted_at=NULL,deleted_by=NULL,expired_at=$2 WHERE id=$1",
    )
    .bind(row.id)
    .bind(Utc::now() - Duration::seconds(1))
    .execute(&pool)
    .await
    .unwrap();
    for path in ["/v1/auth", "/v2/auth"] {
        let (status, body) = legacy_request(&pool, path, &row.key, &row.device_id).await;
        assert_eq!(status, 401);
        assert!(body["error"]["en"].as_str().unwrap().contains("expired"));
    }
    let (status, denial) = renewed_claims(server.clone(), &provider, &client, installation).await;
    assert_eq!(status, 401);
    assert_eq!(denial["reason"], "expired");
    assert_eq!(quota_state(&pool, row.id).await, quota_before_denials);

    sqlx::query("UPDATE authentication_keys SET expired_at=NULL WHERE id=$1")
        .bind(row.id)
        .execute(&pool)
        .await
        .unwrap();
    let proof = challenge(server.clone(), &provider, "auth").await;
    let payload = auth_payload(&proof, installation);
    let envelope = client.envelope(&provider, &payload, AUTH_TYPE);
    let (status, body) = request(Some(server.clone()), "/v3/auth", Some(envelope.clone())).await;
    assert_eq!(status, 429);
    assert_eq!(
        serde_json::from_str::<Value>(&body).unwrap(),
        json!({"error":"License quota exceeded."})
    );
    assert_eq!(quota_state(&pool, row.id).await, quota_before_denials);

    assert_eq!(
        legacy_request(&pool, "/v1/auth", &row.key, &row.device_id)
            .await
            .0,
        200,
        "legacy can spend the final half-unit"
    );
    let exhausted_quota = quota_state(&pool, row.id).await;
    assert_eq!(exhausted_quota.0, 0.0);
    for path in ["/v1/auth", "/v2/auth"] {
        let (status, body) = legacy_request(&pool, path, &row.key, &row.device_id).await;
        assert_eq!(status, 429);
        assert!(body["error"]["en"]
            .as_str()
            .unwrap()
            .contains("Rate limit exceeded"));
    }
    assert_eq!(quota_state(&pool, row.id).await, exhausted_quota);

    let previous_window: DateTime<Utc> = sqlx::query_scalar(
        "UPDATE authentication_keys
         SET rate_limit_updated_at=statement_timestamp()-interval '2 hours'
         WHERE id=$1 RETURNING rate_limit_updated_at",
    )
    .bind(row.id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let (status, response) = request(Some(server), "/v3/auth", Some(envelope)).await;
    assert_eq!(status, 200, "{response}");
    assert_eq!(
        client.open(&provider, &response, LEASE_TYPE)["installation_id"],
        installation
    );
    let refilled_quota = quota_state(&pool, row.id).await;
    assert_eq!(refilled_quota.0, 2.5);
    assert!(refilled_quota.1.unwrap() > previous_window);
    assert_eq!(
        legacy_request(&pool, "/v2/auth", &row.key, &row.device_id)
            .await
            .0,
        200
    );
    assert_eq!(quota_state(&pool, row.id).await.0, 2.0);
}

#[actix_web::test]
async fn initial_legacy_claim_preserves_v3_but_admin_reassignment_retires_it() {
    let pool = common::fresh_pool().await;
    let provider = Arc::new(FixtureProvider::new());
    let server = server(&pool, provider.clone()).await;
    let client = Client::new();
    let row = common::a_key()
        .with_subscription("basic")
        .with_device("-")
        .with_rate_limit(10.0)
        .insert(&pool)
        .await;
    let proof = challenge(server.clone(), &provider, "activate").await;
    let payload = activation(&client, &proof, &row.key, None, "activate");
    let (status, response) = request(
        Some(server.clone()),
        "/v3/activate",
        Some(client.envelope(&provider, &payload, ACTIVATION_TYPE)),
    )
    .await;
    assert_eq!(status, 200, "{response}");
    let receipt = client.open(&provider, &response, ENROLLMENT_TYPE);
    let installation = receipt["installation_id"].as_str().unwrap();
    for path in ["/v1/auth", "/v2/auth"] {
        let (status, body) = legacy_request(&pool, path, &row.key, "adopted-device").await;
        assert_eq!(status, 200, "{path}: {body}");
        assert_eq!(body["data"]["device"], "adopted-device");
    }
    let state: (String, f64) = sqlx::query_as(
        "SELECT device_id,rate_limit_remaining FROM authentication_keys WHERE id=$1",
    )
    .bind(row.id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(state, ("adopted-device".to_string(), 9.0));
    let retired: Option<chrono::DateTime<Utc>> =
        sqlx::query_scalar("SELECT revoked_at FROM auth_v3_installations WHERE id=$1")
            .bind(installation)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(
        retired.is_none(),
        "initial claim preserves the active v3 identity"
    );
    let (status, lease) = renewed_claims(server.clone(), &provider, &client, installation).await;
    assert_eq!(status, 200);
    assert_eq!(lease["installation_id"], installation);
    assert!(
        lease["authorization_epoch"].as_i64().unwrap()
            > receipt["authorization_epoch"].as_i64().unwrap()
    );

    use koentji::domain::authentication::{DeviceId, IssuedKeyId, IssuedKeyRepository};
    let repo = koentji::infrastructure::postgres::PostgresIssuedKeyRepository::new(pool.clone());
    repo.reassign_device(
        IssuedKeyId::new(row.id),
        &DeviceId::parse("operator-device").unwrap(),
        "test-operator",
    )
    .await
    .unwrap()
    .unwrap();
    for path in ["/v1/auth", "/v2/auth"] {
        assert_eq!(
            legacy_request(&pool, path, &row.key, "adopted-device")
                .await
                .0,
            401
        );
        assert_eq!(
            legacy_request(&pool, path, &row.key, "operator-device")
                .await
                .0,
            200
        );
    }
    let (status, denial) = renewed_claims(server, &provider, &client, installation).await;
    assert_eq!(status, 401);
    assert_eq!(
        denial["reason"], "installation_revoked",
        "the initial-claim exception must not cover ordinary admin reassignments"
    );
    let remaining: f64 =
        sqlx::query_scalar("SELECT rate_limit_remaining FROM authentication_keys WHERE id=$1")
            .bind(row.id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(remaining, 7.0);
}

#[actix_web::test]
async fn pending_sentinel_activation_retries_and_recovers_after_legacy_adoption() {
    let pool = common::fresh_pool().await;
    let provider = Arc::new(FixtureProvider::new());
    let server = server(&pool, provider.clone()).await;
    let client = Client::new();
    let other_client = Client::new();
    let row = common::a_key()
        .with_key("pending-shared-credential")
        .with_device("-")
        .with_subscription("basic")
        .insert(&pool)
        .await;
    let other = common::a_key()
        .with_key(&row.key)
        .with_device("other-real-device")
        .with_subscription("basic")
        .insert(&pool)
        .await;
    assert_eq!(last_auth_version(&pool, row.id).await, None);
    assert_eq!(last_auth_version(&pool, other.id).await, None);
    // A different active identity using the same credential must remain
    // independent when the pending sentinel mapping becomes stale.
    let proof = challenge(server.clone(), &provider, "activate").await;
    let other_payload = activation(
        &other_client,
        &proof,
        &other.key,
        Some(&other.device_id),
        "activate",
    );
    let (status, response) = request(
        Some(server.clone()),
        "/v3/activate",
        Some(other_client.envelope(&provider, &other_payload, ACTIVATION_TYPE)),
    )
    .await;
    assert_eq!(status, 200, "{response}");
    let other_receipt = other_client.open(&provider, &response, ENROLLMENT_TYPE);
    assert_eq!(last_auth_version(&pool, row.id).await, None);
    assert_eq!(last_auth_version(&pool, other.id).await, Some(3));
    let proof = challenge(server.clone(), &provider, "activate").await;
    let pending = activation(&client, &proof, &row.key, Some("-"), "activate");
    let pending_envelope = client.envelope(&provider, &pending, ACTIVATION_TYPE);
    let (status, original) = request(
        Some(server.clone()),
        "/v3/activate",
        Some(pending_envelope.clone()),
    )
    .await;
    assert_eq!(status, 200, "{original}");
    let receipt = client.open(&provider, &original, ENROLLMENT_TYPE);
    assert_eq!(last_auth_version(&pool, row.id).await, Some(3));
    let installation = receipt["installation_id"].as_str().unwrap();
    assert_ne!(receipt["installation_id"], other_receipt["installation_id"]);
    assert_ne!(receipt["license_id"], other_receipt["license_id"]);
    assert_eq!(
        legacy_request(&pool, "/v1/auth", &row.key, "adopted-pending-device")
            .await
            .0,
        200
    );
    assert_eq!(last_auth_version(&pool, row.id).await, Some(1));
    assert_eq!(last_auth_version(&pool, other.id).await, Some(3));
    assert_eq!(
        legacy_request(&pool, "/v2/auth", &row.key, "wrong-device")
            .await
            .0,
        401
    );
    assert_eq!(last_auth_version(&pool, row.id).await, Some(1));
    let retry = request(Some(server.clone()), "/v3/activate", Some(pending_envelope)).await;
    assert_eq!(
        retry,
        (200, original),
        "an exact pending retry must keep its original ciphertext and expiry after adoption"
    );
    assert_eq!(last_auth_version(&pool, row.id).await, Some(1));

    for remove_results in [false, true] {
        if remove_results {
            sqlx::query("DELETE FROM auth_v3_results WHERE license_id=$1")
                .bind(row.id)
                .execute(&pool)
                .await
                .unwrap();
        }
        let proof = challenge(server.clone(), &provider, "recover").await;
        let recovery = activation(&client, &proof, &row.key, Some("-"), "recover");
        let (status, response) = request(
            Some(server.clone()),
            "/v3/activate",
            Some(client.envelope(&provider, &recovery, ACTIVATION_TYPE)),
        )
        .await;
        assert_eq!(status, 200, "{response}");
        let recovered = client.open(&provider, &response, RECEIPT_TYPE);
        assert_eq!(recovered["installation_id"], receipt["installation_id"]);
        assert_eq!(recovered["license_id"], receipt["license_id"]);
        assert_eq!(recovered["requires_auth"], true);
        assert!(
            recovered.get("lease").is_none(),
            "identity recovery cannot extend a lease"
        );
        assert_eq!(last_auth_version(&pool, row.id).await, Some(1));
    }
    let (status, lease) = renewed_claims(server.clone(), &provider, &client, installation).await;
    assert_eq!(status, 200);
    assert_eq!(lease["installation_id"], installation);
    assert_eq!(last_auth_version(&pool, row.id).await, Some(3));
    // Explicit real-device mappings still select that exact unit rather
    // than using the stale-sentinel recovery exception for another row.
    let proof = challenge(server.clone(), &provider, "recover").await;
    let wrong_mapping = activation(&client, &proof, &row.key, Some(&other.device_id), "recover");
    let (status, response) = request(
        Some(server),
        "/v3/activate",
        Some(client.envelope(&provider, &wrong_mapping, ACTIVATION_TYPE)),
    )
    .await;
    assert_eq!(status, 401);
    assert_eq!(
        client.open(&provider, &response, DENIAL_TYPE)["reason"],
        "binding_mismatch"
    );
    let rows:Vec<(i32,String,f64)>=sqlx::query_as("SELECT id,device_id,rate_limit_remaining FROM authentication_keys WHERE key=$1 ORDER BY id")
        .bind(&row.key).fetch_all(&pool).await.unwrap();
    assert_eq!(
        rows,
        vec![
            (row.id, "adopted-pending-device".into(), 5998.5),
            (other.id, "other-real-device".into(), 6000.0)
        ]
    );
    let active:Vec<(i32,String)>=sqlx::query_as("SELECT license_id,id FROM auth_v3_installations WHERE license_id IN($1,$2) AND revoked_at IS NULL ORDER BY license_id")
        .bind(row.id).bind(other.id).fetch_all(&pool).await.unwrap();
    assert_eq!(
        active,
        vec![
            (row.id, installation.to_string()),
            (
                other.id,
                other_receipt["installation_id"]
                    .as_str()
                    .unwrap()
                    .to_string()
            )
        ]
    );
}

async fn enrolled_sentinel(
    pool: &sqlx::PgPool,
    server: Arc<V3Server>,
    provider: &FixtureProvider,
    client: &Client,
) -> (koentji::models::AuthenticationKey, Value) {
    let row = common::a_key()
        .with_device("-")
        .with_subscription("basic")
        .insert(pool)
        .await;
    let proof = challenge(server.clone(), provider, "activate").await;
    let payload = activation(client, &proof, &row.key, Some("-"), "activate");
    let (status, response) = request(
        Some(server),
        "/v3/activate",
        Some(client.envelope(provider, &payload, ACTIVATION_TYPE)),
    )
    .await;
    assert_eq!(status, 200, "{response}");
    (row, client.open(provider, &response, ENROLLMENT_TYPE))
}

#[actix_web::test]
async fn initial_claim_marker_is_local_and_unmarked_admin_sentinel_updates_retire_v3() {
    use sqlx::ConnectOptions;
    let pool = common::fresh_pool().await;
    let provider = Arc::new(FixtureProvider::new());
    let server = server(&pool, provider.clone()).await;
    let claimed_client = Client::new();
    let (claimed, receipt) =
        enrolled_sentinel(&pool, server.clone(), &provider, &claimed_client).await;
    let single = sqlx::postgres::PgPoolOptions::new()
        .max_connections(1)
        .connect_with((*pool.connect_options()).clone())
        .await
        .unwrap();
    let backend: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&single)
        .await
        .unwrap();
    assert_eq!(
        legacy_request(&single, "/v1/auth", &claimed.key, "claimed-through-legacy")
            .await
            .0,
        200
    );
    let (marker, after_backend): (Option<String>, i32) = sqlx::query_as(
        "SELECT current_setting('koentji.security_operation',true),pg_backend_pid()",
    )
    .fetch_one(&single)
    .await
    .unwrap();
    assert_eq!(
        backend, after_backend,
        "the marker check must reuse the claim connection"
    );
    assert!(
        marker.as_deref().unwrap_or_default().is_empty(),
        "the initial-claim marker must reset at commit"
    );
    assert_eq!(
        renewed_claims(
            server.clone(),
            &provider,
            &claimed_client,
            receipt["installation_id"].as_str().unwrap()
        )
        .await
        .0,
        200
    );

    let fresh_client = Client::new();
    let (fresh_row, fresh_receipt) =
        enrolled_sentinel(&pool, server.clone(), &provider, &fresh_client).await;
    let mut fresh = pool.connect_options().connect().await.unwrap();
    let absent: Option<String> =
        sqlx::query_scalar("SELECT current_setting('koentji.security_operation',true)")
            .fetch_one(&mut fresh)
            .await
            .unwrap();
    assert!(
        absent.is_none(),
        "a fresh connection must exercise the absent-marker trigger branch"
    );
    sqlx::query("UPDATE authentication_keys SET device_id='fresh-admin-device',updated_by='test-operator' WHERE id=$1")
        .bind(fresh_row.id).execute(&mut fresh).await.unwrap();
    let (status, denial) = renewed_claims(
        server.clone(),
        &provider,
        &fresh_client,
        fresh_receipt["installation_id"].as_str().unwrap(),
    )
    .await;
    assert_eq!(status, 401);
    assert_eq!(
        denial["reason"], "installation_revoked",
        "an unmarked admin sentinel update must retire v3 even when the GUC is NULL"
    );

    let reused_client = Client::new();
    let (reused_row, reused_receipt) =
        enrolled_sentinel(&pool, server.clone(), &provider, &reused_client).await;
    // This is the same pooled backend that performed the legitimate claim.
    // Its empty transaction-local marker must not exempt a later admin edit.
    sqlx::query("UPDATE authentication_keys SET device_id='pooled-admin-device',updated_by='test-operator' WHERE id=$1")
        .bind(reused_row.id).execute(&single).await.unwrap();
    let reused_backend: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&single)
        .await
        .unwrap();
    assert_eq!(backend, reused_backend);
    let (status, denial) = renewed_claims(
        server,
        &provider,
        &reused_client,
        reused_receipt["installation_id"].as_str().unwrap(),
    )
    .await;
    assert_eq!(status, 401);
    assert_eq!(
        denial["reason"], "installation_revoked",
        "a completed claim must not exempt later edits on the reused connection"
    );
    single.close().await;
}

#[actix_web::test]
async fn stale_sentinel_recovery_rejects_ambiguous_registered_key_pairs() {
    let pool = common::fresh_pool().await;
    let provider = Arc::new(FixtureProvider::new());
    let server = server(&pool, provider.clone()).await;
    let client = Client::new();
    let one = common::a_key()
        .with_key("shared-credential-and-proof")
        .with_device("real-device-one")
        .with_subscription("basic")
        .insert(&pool)
        .await;
    let two = common::a_key()
        .with_key(&one.key)
        .with_device("real-device-two")
        .with_subscription("basic")
        .insert(&pool)
        .await;
    let mut receipts = Vec::new();
    for row in [&one, &two] {
        let proof = challenge(server.clone(), &provider, "activate").await;
        let payload = activation(&client, &proof, &row.key, Some(&row.device_id), "activate");
        let (status, response) = request(
            Some(server.clone()),
            "/v3/activate",
            Some(client.envelope(&provider, &payload, ACTIVATION_TYPE)),
        )
        .await;
        assert_eq!(status, 200, "{response}");
        receipts.push(client.open(&provider, &response, ENROLLMENT_TYPE));
    }
    assert_ne!(
        receipts[0]["installation_id"],
        receipts[1]["installation_id"]
    );
    assert_ne!(receipts[0]["license_id"], receipts[1]["license_id"]);
    // The same registered pair on a different product can still identify
    // one row. The two original rows must remain ambiguous for their product.
    let third = common::a_key()
        .with_key(&one.key)
        .with_device("real-device-three")
        .with_subscription("basic")
        .insert(&pool)
        .await;
    for (op, device, typ) in [
        ("activate", third.device_id.as_str(), ENROLLMENT_TYPE),
        ("recover", "-", RECEIPT_TYPE),
    ] {
        let proof = product_challenge(server.clone(), &provider, op, OTHER_PRODUCT).await;
        let payload = activation(&client, &proof, &third.key, Some(device), op);
        let (status, response) = request(
            Some(server.clone()),
            "/v3/activate",
            Some(client.envelope(&provider, &payload, ACTIVATION_TYPE)),
        )
        .await;
        assert_eq!(status, 200, "{response}");
        let result = client.open(&provider, &response, typ);
        assert_product(&result, OTHER_PRODUCT);
        receipts.push(result);
    }
    assert_eq!(
        receipts[2]["installation_id"],
        receipts[3]["installation_id"]
    );
    let before: Vec<(i32, String, Option<chrono::DateTime<Utc>>)> = sqlx::query_as(
        "SELECT license_id,id,revoked_at FROM auth_v3_installations ORDER BY license_id",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(before.len(), 3);
    assert!(before.iter().all(|(_, _, revoked)| revoked.is_none()));
    let state_before:Vec<(i32,String,i64,i16)>=sqlx::query_as("SELECT license_id,public_id,authorization_epoch,protocol_floor FROM auth_v3_license_state ORDER BY license_id")
        .fetch_all(&pool).await.unwrap();
    let results_before: i64 = sqlx::query_scalar("SELECT count(*) FROM auth_v3_results")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(results_before, 4);

    let proof = challenge(server.clone(), &provider, "recover").await;
    let ambiguous = activation(&client, &proof, &one.key, Some("-"), "recover");
    let (status, _) = request(
        Some(server.clone()),
        "/v3/activate",
        Some(client.envelope(&provider, &ambiguous, ACTIVATION_TYPE)),
    )
    .await;
    assert_eq!(
        status, 409,
        "a shared registered pair cannot resolve a stale sentinel to one license unit"
    );
    let consumed: Option<String> =
        sqlx::query_scalar("SELECT consumed_request FROM auth_v3_challenges WHERE id=$1")
            .bind(proof["challenge_id"].as_str().unwrap())
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(
        consumed.is_none(),
        "ambiguity must not consume a legitimate challenge"
    );
    let after: Vec<(i32, String, Option<chrono::DateTime<Utc>>)> = sqlx::query_as(
        "SELECT license_id,id,revoked_at FROM auth_v3_installations ORDER BY license_id",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(
        after, before,
        "ambiguous recovery cannot merge or change active slots"
    );
    let state_after:Vec<(i32,String,i64,i16)>=sqlx::query_as("SELECT license_id,public_id,authorization_epoch,protocol_floor FROM auth_v3_license_state ORDER BY license_id")
        .fetch_all(&pool).await.unwrap();
    assert_eq!(state_after, state_before);
    let results_after: i64 = sqlx::query_scalar("SELECT count(*) FROM auth_v3_results")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(
        results_after, results_before,
        "ambiguity cannot mint or persist a result"
    );

    for (row, receipt) in [(&one, &receipts[0]), (&two, &receipts[1])] {
        let proof = challenge(server.clone(), &provider, "recover").await;
        let exact = activation(&client, &proof, &row.key, Some(&row.device_id), "recover");
        let (status, response) = request(
            Some(server.clone()),
            "/v3/activate",
            Some(client.envelope(&provider, &exact, ACTIVATION_TYPE)),
        )
        .await;
        assert_eq!(
            status, 200,
            "explicit real-device mappings must retain their exact unit: {response}"
        );
        let recovered = client.open(&provider, &response, RECEIPT_TYPE);
        assert_eq!(recovered["installation_id"], receipt["installation_id"]);
        assert_eq!(recovered["license_id"], receipt["license_id"]);
        assert!(recovered.get("lease").is_none());
    }
}
