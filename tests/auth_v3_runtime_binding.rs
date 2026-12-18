//! Configured providers share a transaction fence, including already running
//! services. Test-only explicit provider injection remains independently usable.
#![cfg(feature = "ssr")]

mod common;

const PRODUCT: &str = "example-addon";

use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::time::Duration;

use actix_web::{test, web, App};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use chrono::Utc;
use josekit::jwk::{alg::ec::EcCurve, Jwk};
use koentji::{
    auth_v3::*,
    infrastructure::crypto::{self, local_provider::*},
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::{postgres::PgPoolOptions, PgPool};
use tokio::sync::{Notify, Semaphore};

struct Material {
    root: Jwk,
    config: TrialConfig,
}
impl Material {
    fn new() -> Self {
        let (mut config, _) = generate_trial_config(Utc::now().timestamp(), 1).unwrap();
        let claims = manifest(&config);
        let root = Jwk::generate_ec_key(EcCurve::P256).unwrap();
        config.root_public_jwk = crypto::public_jwk(&root).unwrap();
        config.manifest =
            crypto::sign_jws(&claims, &root, MANIFEST_TYPE, &config.root_kid).unwrap();
        Self { root, config }
    }
    fn next(&self) -> TrialConfig {
        let mut config = copy_config(&self.config);
        let mut claims = manifest(&config);
        claims["epoch"] = json!(2);
        config.manifest =
            crypto::sign_jws(&claims, &self.root, MANIFEST_TYPE, &config.root_kid).unwrap();
        config.minimum_manifest_epoch = 2;
        config
    }
}
fn copy_config(config: &TrialConfig) -> TrialConfig {
    serde_json::from_value(serde_json::to_value(config).unwrap()).unwrap()
}
fn manifest(config: &TrialConfig) -> Value {
    crypto::verify_jws(
        &config.manifest,
        &config.root_public_jwk,
        MANIFEST_TYPE,
        &config.root_kid,
    )
    .unwrap()
}
fn load_provider(config: &TrialConfig) -> (ExperimentalFileProvider, [u8; 32], String) {
    ExperimentalFileProvider::from_bytes(&serde_json::to_vec(config).unwrap()).unwrap()
}
async fn configured(pool: &PgPool, config: &TrialConfig) -> Arc<V3Server> {
    let (provider, pepper, version) = load_provider(config);
    let binding = provider.runtime_binding(&pepper, &version).unwrap();
    let service = V3Server::new(pool.clone(), Arc::new(provider), pepper, version)
        .unwrap()
        .with_runtime_binding(binding.clone())
        .unwrap();
    binding.promote(pool).await.unwrap();
    Arc::new(service)
}
async fn request(service: Arc<V3Server>, path: &str, body: Option<String>) -> (u16, String) {
    let app = test::init_service(
        App::new()
            .app_data(web::Data::new(service))
            .configure(configure),
    )
    .await;
    let request = if let Some(body) = body {
        test::TestRequest::post()
            .uri(path)
            .set_payload(body)
            .to_request()
    } else {
        test::TestRequest::get().uri(path).to_request()
    };
    let response = test::call_service(&app, request).await;
    let status = response.status().as_u16();
    (
        status,
        String::from_utf8(test::read_body(response).await.to_vec()).unwrap(),
    )
}
fn id() -> String {
    use rand::RngCore;
    let mut bytes = [0; 32];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    URL_SAFE_NO_PAD.encode(bytes)
}
fn challenge_body(operation: &str) -> String {
    json!({"v":3,"product":PRODUCT,"operation":operation,"client_nonce":id()}).to_string()
}
async fn challenge(service: Arc<V3Server>, config: &TrialConfig, operation: &str) -> Value {
    let (status, token) = request(service, "/v3/challenge", Some(challenge_body(operation))).await;
    assert_eq!(status, 200);
    let trusted = manifest(config);
    crypto::verify_jws(
        &token,
        &trusted["signing_keys"][0]["jwk"],
        CHALLENGE_TYPE,
        &config.signing_kid,
    )
    .unwrap()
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
    fn envelope(&self, config: &TrialConfig, claims: &Value, typ: &str) -> String {
        let signing_kid = crypto::thumbprint(&crypto::public_jwk(&self.signing).unwrap()).unwrap();
        let signed = crypto::sign_jws(claims, &self.signing, typ, &signing_kid).unwrap();
        crypto::encrypt_jwe(
            &signed,
            &manifest(config)["encryption_keys"][0]["jwk"],
            REQUEST_ENVELOPE_TYPE,
            &config.current_encryption_kid,
        )
        .unwrap()
    }
}
async fn enroll(pool: &PgPool, service: Arc<V3Server>, config: &TrialConfig) -> (Client, String) {
    let row = common::a_key()
        .with_subscription("basic")
        .insert(pool)
        .await;
    let client = Client::new();
    let challenge = challenge(service.clone(), config, "activate").await;
    let claims = json!({"v":3,"product":PRODUCT,"aud":"koentji","operation":"activate","method":"POST","path":"/v3/activate",
        "request_id":id(),"client_nonce":challenge["client_nonce"],"challenge_id":challenge["challenge_id"],
        "license_key":row.key,"legacy_device":row.device_id,
        "signing_jwk":crypto::public_jwk(&client.signing).unwrap(),"encryption_jwk":crypto::public_jwk(&client.encryption).unwrap()});
    let (status, response) = request(
        service,
        "/v3/activate",
        Some(client.envelope(config, &claims, ACTIVATION_TYPE)),
    )
    .await;
    assert_eq!(status, 200);
    let recipient = crypto::thumbprint(&crypto::public_jwk(&client.encryption).unwrap()).unwrap();
    let inner = crypto::decrypt_jwe(
        &response,
        &client.encryption,
        RESPONSE_ENVELOPE_TYPE,
        &recipient,
    )
    .unwrap();
    let claims = crypto::verify_jws(
        &inner,
        &manifest(config)["signing_keys"][0]["jwk"],
        ENROLLMENT_TYPE,
        &config.signing_kid,
    )
    .unwrap();
    (
        client,
        claims["installation_id"].as_str().unwrap().to_string(),
    )
}
async fn domain_snapshot(pool: &PgPool) -> Value {
    sqlx::query_scalar("SELECT jsonb_build_object(
        'states',(SELECT jsonb_agg(to_jsonb(s) ORDER BY license_id) FROM auth_v3_license_state s),
        'installations',(SELECT jsonb_agg(to_jsonb(i) ORDER BY id) FROM auth_v3_installations i),
        'results',(SELECT jsonb_agg(to_jsonb(r) ORDER BY license_id,request_id) FROM auth_v3_results r),
        'challenges',(SELECT jsonb_agg(to_jsonb(c) ORDER BY id) FROM auth_v3_challenges c),
        'limits',(SELECT jsonb_agg(to_jsonb(l) ORDER BY scope) FROM auth_v3_limits l),
        'audit',(SELECT jsonb_agg(to_jsonb(a) ORDER BY id) FROM security_audit_log a))")
        .fetch_one(pool).await.unwrap()
}

#[actix_web::test]
async fn snapshot_promotion_requires_installation_product_and_last_auth_version() {
    let pool = common::fresh_pool().await;
    let material = Material::new();
    let (provider, pepper, version) = load_provider(&material.config);
    let binding = provider.runtime_binding(&pepper, &version).unwrap();
    // Shadow the current table on a private connection to simulate schema 011.
    let old_schema = PgPoolOptions::new()
        .max_connections(1)
        .connect_with((*pool.connect_options()).clone())
        .await
        .unwrap();
    sqlx::query("CREATE TEMP TABLE auth_v3_installations (id text)")
        .execute(&old_schema)
        .await
        .unwrap();
    assert!(binding.promote(&old_schema).await.is_err());
    // Schema 012 has the product but cannot record successful logins.
    sqlx::raw_sql("DROP TABLE pg_temp.auth_v3_installations; CREATE TEMP TABLE authentication_keys (id integer)")
        .execute(&old_schema)
        .await
        .unwrap();
    assert!(binding.promote(&old_schema).await.is_err());
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM auth_v3_manifest_epoch")
            .fetch_one(&pool)
            .await
            .unwrap(),
        0
    );
    binding.promote(&pool).await.unwrap();
}

#[actix_web::test]
async fn narrowed_manifest_rejects_other_products_even_with_a_previous_challenge() {
    let pool = common::fresh_pool().await;
    let material = Material::new();
    let all = configured(&pool, &material.config).await;
    let (client, installation) = enroll(&pool, all.clone(), &material.config).await;
    let pending = challenge(all, &material.config, "auth").await;
    let claims = json!({"v":3,"product":PRODUCT,"aud":"koentji","operation":"auth","method":"POST","path":"/v3/auth",
        "request_id":id(),"client_nonce":pending["client_nonce"],"challenge_id":pending["challenge_id"],"installation_id":installation});
    let token = client.envelope(&material.config, &claims, AUTH_TYPE);

    let mut next = material.next();
    let mut payload = manifest(&next);
    for product in ["", "addon/*", "bad id", &"a".repeat(65)] {
        payload["product"] = json!(product);
        next.manifest =
            crypto::sign_jws(&payload, &material.root, MANIFEST_TYPE, &next.root_kid).unwrap();
        assert!(ExperimentalFileProvider::from_bytes(&serde_json::to_vec(&next).unwrap()).is_err());
    }
    payload["product"] = json!("store-addon");
    next.manifest =
        crypto::sign_jws(&payload, &material.root, MANIFEST_TYPE, &next.root_kid).unwrap();
    let restricted = configured(&pool, &next).await;
    assert_eq!(
        request(restricted.clone(), "/v3/auth", Some(token)).await.0,
        400
    );
    assert_eq!(
        request(
            restricted.clone(),
            "/v3/challenge",
            Some(challenge_body("auth"))
        )
        .await
        .0,
        400
    );
    let body = json!({"v":3,"product":"store-addon","operation":"activate","client_nonce":id()});
    assert_eq!(
        request(restricted, "/v3/challenge", Some(body.to_string()))
            .await
            .0,
        200
    );
}

#[actix_web::test]
async fn promotion_fences_existing_services_without_changing_enrollment_or_replay_state() {
    let pool = common::fresh_pool().await;
    let material = Material::new();
    let old = configured(&pool, &material.config).await;
    let (client, installation) = enroll(&pool, old.clone(), &material.config).await;
    let pending = challenge(old.clone(), &material.config, "auth").await;
    let claims = json!({"v":3,"product":PRODUCT,"aud":"koentji","operation":"auth","method":"POST","path":"/v3/auth",
        "request_id":id(),"client_nonce":pending["client_nonce"],"challenge_id":pending["challenge_id"],"installation_id":installation});
    let pending_envelope = client.envelope(&material.config, &claims, AUTH_TYPE);
    let before = domain_snapshot(&pool).await;
    let current = configured(&pool, &material.next()).await;
    assert_eq!(request(old.clone(), "/v3/keys", None).await.0, 503);
    assert_eq!(
        request(old.clone(), "/v3/challenge", Some(challenge_body("auth")))
            .await
            .0,
        503
    );
    assert_eq!(
        request(old, "/v3/auth", Some(pending_envelope)).await.0,
        503
    );
    assert_eq!(domain_snapshot(&pool).await, before);
    assert_eq!(request(current, "/v3/keys", None).await.0, 200);
}

struct BlockingProvider {
    inner: ExperimentalFileProvider,
    block: AtomicBool,
    entered: Arc<Notify>,
    release: Arc<Semaphore>,
}
#[async_trait::async_trait]
impl V3KeyProvider for BlockingProvider {
    fn manifest(&self) -> String {
        self.inner.manifest()
    }
    fn product_scope(&self) -> &str {
        self.inner.product_scope()
    }
    fn encryption_kid(&self) -> String {
        self.inner.encryption_kid()
    }
    async fn decrypt_request(&self, envelope: &str) -> Result<String, ProviderError> {
        self.inner.decrypt_request(envelope).await
    }
    async fn sign(&self, typ: &str, claims: &Value) -> Result<String, ProviderError> {
        if self.block.swap(false, Ordering::SeqCst) {
            self.entered.notify_one();
            self.release
                .acquire()
                .await
                .map_err(|_| ProviderError)?
                .forget();
        }
        self.inner.sign(typ, claims).await
    }
    async fn seal(
        &self,
        typ: &str,
        claims: &Value,
        recipient: &Value,
        kid: &str,
    ) -> Result<String, ProviderError> {
        self.inner.seal(typ, claims, recipient, kid).await
    }
}

#[actix_web::test]
async fn promotion_waits_for_an_inflight_issuance_transaction() {
    let pool = common::fresh_pool().await;
    let material = Material::new();
    let (provider, pepper, version) = load_provider(&material.config);
    let binding = provider.runtime_binding(&pepper, &version).unwrap();
    binding.promote(&pool).await.unwrap();
    let entered = Arc::new(Notify::new());
    let release = Arc::new(Semaphore::new(0));
    let blocking = BlockingProvider {
        inner: provider,
        block: AtomicBool::new(true),
        entered: entered.clone(),
        release: release.clone(),
    };
    let service = Arc::new(
        V3Server::new(pool.clone(), Arc::new(blocking), pepper, version)
            .unwrap()
            .with_runtime_binding(binding)
            .unwrap(),
    );
    let inflight = request(service, "/v3/challenge", Some(challenge_body("activate")));
    tokio::pin!(inflight);
    tokio::select! {
        _ = entered.notified() => {},
        _ = &mut inflight => panic!("issuance must stop inside the provider"),
    }
    let (next, pepper, version) = load_provider(&material.next());
    let next = next.runtime_binding(&pepper, &version).unwrap();
    let promotion_pool = PgPoolOptions::new()
        .max_connections(1)
        .connect_with(
            (*pool.connect_options())
                .clone()
                .application_name("koentji-v3-promotion-test"),
        )
        .await
        .unwrap();
    let task_pool = promotion_pool.clone();
    let promotion = tokio::spawn(async move { next.promote(&task_pool).await });
    tokio::time::timeout(Duration::from_secs(1), async {
        loop {
            let waiting: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM pg_stat_activity WHERE application_name='koentji-v3-promotion-test' AND wait_event_type='Lock')")
                .fetch_one(&pool).await.unwrap();
            if waiting { break; }
            tokio::task::yield_now().await;
        }
    }).await.expect("promotion must wait for the registry share lock");
    assert!(!promotion.is_finished());
    release.add_permits(1);
    assert_eq!(inflight.await.0, 200);
    promotion.await.unwrap().unwrap();
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT epoch FROM auth_v3_manifest_epoch")
            .fetch_one(&pool)
            .await
            .unwrap(),
        2
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM auth_v3_challenges")
            .fetch_one(&pool)
            .await
            .unwrap(),
        1
    );
    promotion_pool.close().await;
}

#[actix_web::test]
async fn pepper_replacement_and_version_rotation_are_rejected_without_stranding_enrollment() {
    let pool = common::fresh_pool().await;
    let material = Material::new();
    let service = configured(&pool, &material.config).await;
    enroll(&pool, service.clone(), &material.config).await;
    let before = domain_snapshot(&pool).await;
    let registry: Value = sqlx::query_scalar("SELECT to_jsonb(r) FROM auth_v3_manifest_epoch r")
        .fetch_one(&pool)
        .await
        .unwrap();
    for change_version in [false, true] {
        let mut config = copy_config(&material.config);
        if change_version {
            config.pepper_version = "unsupported-next-version".into();
        } else {
            config.credential_pepper = URL_SAFE_NO_PAD.encode([45u8; 32]);
        }
        let (provider, pepper, version) = load_provider(&config);
        assert!(provider
            .runtime_binding(&pepper, &version)
            .unwrap()
            .promote(&pool)
            .await
            .is_err());
        assert_eq!(domain_snapshot(&pool).await, before);
        assert_eq!(
            sqlx::query_scalar::<_, Value>("SELECT to_jsonb(r) FROM auth_v3_manifest_epoch r")
                .fetch_one(&pool)
                .await
                .unwrap(),
            registry
        );
    }
    assert!(sqlx::query(
        "UPDATE auth_v3_manifest_epoch SET pepper_version='unsupported-next-version'"
    )
    .execute(&pool)
    .await
    .is_err());
    assert_eq!(request(service, "/v3/keys", None).await.0, 200);
}

#[actix_web::test]
async fn pre_binding_enrollment_is_not_silently_adopted_and_operator_fences_survive_restart() {
    let pool = common::fresh_pool().await;
    let material = Material::new();
    let (provider, pepper, version) = load_provider(&material.config);
    let binding = provider.runtime_binding(&pepper, &version).unwrap();
    // Represent an actual pre-011 manifest registry: the manifest is known,
    // but no durable pepper identity exists to authenticate old enrollment.
    sqlx::query("INSERT INTO auth_v3_manifest_epoch(singleton,epoch,manifest_hash,root_thumbprint) VALUES(true,1,$1,$2)")
        .bind(Sha256::digest(material.config.manifest.as_bytes()).to_vec())
        .bind(crypto::thumbprint(&material.config.root_public_jwk).unwrap())
        .execute(&pool).await.unwrap();
    let registry: Value = sqlx::query_scalar("SELECT to_jsonb(r) FROM auth_v3_manifest_epoch r")
        .fetch_one(&pool)
        .await
        .unwrap();
    let injected =
        Arc::new(V3Server::new(pool.clone(), Arc::new(provider), pepper, version).unwrap());
    enroll(&pool, injected, &material.config).await;
    let before = domain_snapshot(&pool).await;
    assert!(binding.promote(&pool).await.is_err());
    assert_eq!(domain_snapshot(&pool).await, before);
    assert_eq!(
        sqlx::query_scalar::<_, Value>("SELECT to_jsonb(r) FROM auth_v3_manifest_epoch r")
            .fetch_one(&pool)
            .await
            .unwrap(),
        registry
    );

    common::reset(&pool).await;
    let service = configured(&pool, &material.config).await;
    sqlx::query("UPDATE auth_v3_manifest_epoch SET issuance_enabled=false")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(request(service, "/v3/keys", None).await.0, 503);
    assert!(binding.promote(&pool).await.is_err());
    assert!(
        !sqlx::query_scalar::<_, bool>("SELECT issuance_enabled FROM auth_v3_manifest_epoch")
            .fetch_one(&pool)
            .await
            .unwrap()
    );
}

#[actix_web::test]
async fn exact_manifest_hash_and_root_are_required_even_when_epoch_is_unchanged() {
    let pool = common::fresh_pool().await;
    let material = Material::new();
    let service = configured(&pool, &material.config).await;
    let original_hash = Sha256::digest(material.config.manifest.as_bytes()).to_vec();
    let original_root = crypto::thumbprint(&material.config.root_public_jwk).unwrap();
    sqlx::query("UPDATE auth_v3_manifest_epoch SET manifest_hash=$1")
        .bind(vec![7u8; 32])
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(request(service.clone(), "/v3/keys", None).await.0, 503);
    assert_eq!(
        request(
            service.clone(),
            "/v3/challenge",
            Some(challenge_body("activate"))
        )
        .await
        .0,
        503
    );
    sqlx::query("UPDATE auth_v3_manifest_epoch SET manifest_hash=$1,root_thumbprint=$2")
        .bind(&original_hash)
        .bind("different-trusted-root")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(request(service.clone(), "/v3/keys", None).await.0, 503);
    sqlx::query("UPDATE auth_v3_manifest_epoch SET root_thumbprint=$1")
        .bind(original_root)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(request(service, "/v3/keys", None).await.0, 200);
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM auth_v3_challenges")
            .fetch_one(&pool)
            .await
            .unwrap(),
        0
    );
}
