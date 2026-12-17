#[cfg(not(feature = "ssr"))]
fn main() {}

#[cfg(feature = "ssr")]
#[actix_web::main]
async fn main() -> std::io::Result<()> {
    server::run().await
}

#[cfg(feature = "ssr")]
mod server {
    use std::{
        io,
        path::{Path, PathBuf},
        rc::Rc,
        sync::{Arc, RwLock},
        time::Duration,
    };

    use actix_web::{
        dev::{Extensions, Service, ServiceRequest},
        web, App, HttpResponse, HttpServer,
    };
    use koentji::{
        auth_v3::{self, V3RuntimeBinding, V3Server},
        infrastructure::crypto::{
            self,
            openbao_provider::{read_bounded_file, OpenBaoConfig, OpenBaoProvider},
        },
        interface::http::health::healthz,
    };
    use serde::Deserialize;
    use serde_json::{json, Value};
    use sqlx::{postgres::PgPoolOptions, PgPool};

    const TRUST_FILE: &str = "/etc/koentji/trust.json";
    const BAO_CA_FILE: &str = "/var/run/koentji-kms/ca.crt";
    const BAO_JWT_FILE: &str = "/var/run/koentji-identity/token";
    const BAO_ROLE: &str = "koentji-v3";
    const RELOAD_INTERVAL: Duration = Duration::from_secs(5);
    const RELOAD_RETRY: Duration = Duration::from_secs(30);
    const VALIDATION_TIMEOUT: Duration = Duration::from_secs(15);
    const PROMOTION_TIMEOUT: Duration = Duration::from_secs(10);
    const DATABASE_TIMEOUT: Duration = Duration::from_secs(1);

    type Snapshot = Arc<RwLock<Option<web::Data<Arc<V3Server>>>>>;

    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Trust {
        v: u32,
        test_only: bool,
        root_kid: String,
        root_public_jwk: Value,
        minimum_manifest_epoch: i64,
    }

    impl Trust {
        fn read() -> io::Result<Self> {
            let raw = read_bounded_file(Path::new(TRUST_FILE), crypto::MAX_ENVELOPE_BYTES)
                .map_err(|_| io::Error::other("Cannot load Auth v3 trust."))?;
            let trust: Self = crypto::parse_strict_json(&raw)
                .ok()
                .and_then(|value| serde_json::from_value(value).ok())
                .ok_or_else(|| io::Error::other("Invalid Auth v3 trust."))?;
            if trust.v != 3
                || trust.test_only
                || trust.minimum_manifest_epoch < 1
                || crypto::validate_public_jwk(&trust.root_public_jwk).is_err()
            {
                return Err(io::Error::other("Invalid Auth v3 trust."));
            }
            Ok(trust)
        }

        fn permits(&self, config: &OpenBaoConfig, bao_url: &str) -> bool {
            config.root_kid == self.root_kid
                && config.root_public_jwk == self.root_public_jwk
                && config.minimum_manifest_epoch >= self.minimum_manifest_epoch
                && config.bao_url == bao_url
                && config.bao_ca_file == BAO_CA_FILE
                && config.service_account_jwt_file == BAO_JWT_FILE
                && config.kubernetes_auth_mount == "kubernetes"
                && config.kubernetes_role == BAO_ROLE
                && config.transit_mount == "transit"
        }
    }

    pub async fn run() -> io::Result<()> {
        tracing_subscriber::fmt()
            .json()
            .with_env_filter("info,sqlx=warn,reqwest=warn,hyper=warn")
            .init();

        if std::env::var("AUTH_V3_PROVIDER").as_deref() != Ok("openbao")
            || std::env::var("AUTH_V3_ISSUANCE_ENABLED").as_deref() != Ok("true")
        {
            return Err(io::Error::other(
                "Auth v3 OpenBao issuance must be enabled.",
            ));
        }
        let config_path = PathBuf::from(required_var("AUTH_V3_CONFIG_FILE")?);
        let bao_url = required_var("AUTH_V3_OPENBAO_URL")?;
        let trust = Trust::read()?;
        let pool = PgPoolOptions::new()
            .max_connections(3)
            .acquire_timeout(DATABASE_TIMEOUT)
            .connect_lazy(&required_var("DATABASE_URL")?)
            .map_err(|_| io::Error::other("Invalid Auth v3 database configuration."))?;

        let active = Snapshot::default();
        let reload_snapshot = active.clone();
        let reload_pool = pool.clone();
        let server = HttpServer::new(move || {
            let active = active.clone();
            App::new()
                .app_data(web::Data::new(pool.clone()))
                .configure(routes)
                .wrap_fn(move |mut req, service| {
                    add_snapshot(&active, &mut req);
                    service.call(req)
                })
        })
        .workers(2)
        .max_connections(256)
        .shutdown_timeout(20)
        .bind(("0.0.0.0", 3000))?
        .run();

        let reload = tokio::spawn(watch_config(
            config_path,
            trust,
            bao_url,
            reload_pool,
            reload_snapshot,
        ));
        let result = server.await;
        reload.abort();
        result
    }

    fn required_var(name: &'static str) -> io::Result<String> {
        std::env::var(name)
            .ok()
            .filter(|value| !value.is_empty())
            .ok_or_else(|| io::Error::other(format!("{name} is required.")))
    }

    fn routes(cfg: &mut web::ServiceConfig) {
        cfg.service(healthz)
            .service(readyz)
            .configure(auth_v3::configure);
    }

    fn add_snapshot(active: &Snapshot, req: &mut ServiceRequest) {
        let snapshot = active
            .read()
            .expect("Auth v3 snapshot lock poisoned")
            .clone();
        if let Some(snapshot) = snapshot {
            // Add the immutable snapshot before routing or any request clones
            // so the existing v3 handlers can extract it as app data.
            let mut data = Extensions::new();
            data.insert(snapshot);
            req.add_data_container(Rc::new(data));
        }
    }

    #[actix_web::get("/readyz")]
    async fn readyz(
        snapshot: Option<web::Data<Arc<V3Server>>>,
        pool: web::Data<PgPool>,
    ) -> HttpResponse {
        if snapshot.is_none() {
            return HttpResponse::ServiceUnavailable().json(json!({"status": "unavailable"}));
        }
        match tokio::time::timeout(
            Duration::from_millis(1500),
            sqlx::query_scalar::<_, i32>("SELECT 1").fetch_one(pool.get_ref()),
        )
        .await
        {
            Ok(Ok(1)) => HttpResponse::Ok().json(json!({"status": "ready"})),
            _ => HttpResponse::ServiceUnavailable().json(json!({"status": "unavailable"})),
        }
    }

    async fn watch_config(
        path: PathBuf,
        trust: Trust,
        bao_url: String,
        pool: PgPool,
        active: Snapshot,
    ) {
        let mut installed = Vec::new();
        let mut failing = false;
        loop {
            let attempt = async {
                let raw = read_bounded_file(&path, crypto::MAX_ENVELOPE_BYTES)
                    .map_err(|_| "Cannot read the projected Auth v3 configuration.")?;
                if raw != installed {
                    let (server, binding) =
                        validate_snapshot(&raw, &trust, &bao_url, &pool).await?;
                    // Validate and promote the same generation. The SQL binding
                    // serializes concurrent promotion and fences stale requests.
                    let current = read_bounded_file(&path, crypto::MAX_ENVELOPE_BYTES)
                        .map_err(|_| "Cannot confirm the projected Auth v3 configuration.")?;
                    if current != raw {
                        return Err(
                            "The projected Auth v3 configuration changed during validation.",
                        );
                    }
                    tokio::time::timeout(PROMOTION_TIMEOUT, binding.promote(&pool))
                        .await
                        .map_err(|_| "Auth v3 database promotion timed out.")?
                        .map_err(|_| "Auth v3 database promotion failed.")?;
                    *active.write().expect("Auth v3 snapshot lock poisoned") =
                        Some(web::Data::new(Arc::new(server)));
                    installed = raw;
                    tracing::info!("Installed verified Auth v3 configuration");
                }
                Ok(())
            }
            .await;
            let delay = match attempt {
                Ok(()) => {
                    failing = false;
                    RELOAD_INTERVAL
                }
                Err(reason) => {
                    if !failing {
                        tracing::warn!(reason, "Auth v3 configuration retry scheduled");
                    }
                    failing = true;
                    RELOAD_RETRY
                }
            };
            tokio::time::sleep(delay).await;
        }
    }

    async fn validate_snapshot(
        raw: &[u8],
        trust: &Trust,
        bao_url: &str,
        pool: &PgPool,
    ) -> Result<(V3Server, V3RuntimeBinding), &'static str> {
        let config: OpenBaoConfig = crypto::parse_strict_json(raw)
            .ok()
            .and_then(|value| serde_json::from_value(value).ok())
            .ok_or("Invalid projected Auth v3 configuration.")?;
        if !trust.permits(&config, bao_url) {
            return Err("Projected Auth v3 configuration does not match deployment trust.");
        }
        let (provider, pepper, version) =
            tokio::time::timeout(VALIDATION_TIMEOUT, OpenBaoProvider::from_bytes(raw))
                .await
                .map_err(|_| "OpenBao validation timed out.")?
                .map_err(|_| "OpenBao validation failed.")?;
        let binding = provider
            .runtime_binding(&pepper, &version)
            .map_err(|_| "Invalid Auth v3 runtime binding.")?;
        let service = V3Server::new(pool.clone(), Arc::new(provider), pepper, version)
            .and_then(|service| service.with_runtime_binding(binding.clone()))
            .map_err(|_| "Invalid Auth v3 runtime binding.")?;
        Ok((service, binding))
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use actix_web::{http::StatusCode, test};
        use auth_v3::{ProviderError, V3KeyProvider};

        struct ManifestProvider(&'static str);

        #[async_trait::async_trait]
        impl V3KeyProvider for ManifestProvider {
            fn manifest(&self) -> String {
                self.0.to_owned()
            }

            fn product_scope(&self) -> &str {
                unreachable!()
            }

            fn encryption_kid(&self) -> String {
                unreachable!()
            }

            async fn decrypt_request(&self, _: &str) -> Result<String, ProviderError> {
                unreachable!()
            }

            async fn sign(&self, _: &str, _: &Value) -> Result<String, ProviderError> {
                unreachable!()
            }

            async fn seal(
                &self,
                _: &str,
                _: &Value,
                _: &Value,
                _: &str,
            ) -> Result<String, ProviderError> {
                unreachable!()
            }
        }

        #[actix_web::test]
        async fn serves_only_the_isolated_routes_and_uses_the_latest_snapshot() {
            let pool = PgPoolOptions::new()
                .connect_lazy("postgres://localhost/unused")
                .unwrap();
            let active = Snapshot::default();
            let request_snapshot = active.clone();
            let app = test::init_service(
                App::new()
                    .app_data(web::Data::new(pool.clone()))
                    .configure(routes)
                    .wrap_fn(move |mut req, service| {
                        add_snapshot(&request_snapshot, &mut req);
                        service.call(req)
                    }),
            )
            .await;

            for (path, expected) in [
                ("/healthz", StatusCode::OK),
                ("/readyz", StatusCode::SERVICE_UNAVAILABLE),
                ("/v3/keys", StatusCode::SERVICE_UNAVAILABLE),
                ("/", StatusCode::NOT_FOUND),
                ("/docs", StatusCode::NOT_FOUND),
            ] {
                let request = test::TestRequest::get().uri(path).to_request();
                assert_eq!(test::call_service(&app, request).await.status(), expected);
            }
            for path in ["/v1/auth", "/v2/auth"] {
                let request = test::TestRequest::post().uri(path).to_request();
                assert_eq!(
                    test::call_service(&app, request).await.status(),
                    StatusCode::NOT_FOUND
                );
            }
            for manifest in ["first", "second"] {
                let server = V3Server::new(
                    pool.clone(),
                    Arc::new(ManifestProvider(manifest)),
                    [1; 32],
                    "test".to_owned(),
                )
                .unwrap();
                *active.write().unwrap() = Some(web::Data::new(Arc::new(server)));
                let request = test::TestRequest::get().uri("/v3/keys").to_request();
                assert_eq!(test::call_and_read_body(&app, request).await, manifest);
            }
        }
    }
}
