#![recursion_limit = "512"]

#[cfg(feature = "ssr")]
use utoipa::OpenApi;

#[cfg(feature = "ssr")]
use koentji::auth_contracts::AuthModels;
#[cfg(feature = "ssr")]
use koentji::interface::http::auth_endpoint::{
    auth_endpoint, auth_endpoint_v2, AuthError, AuthRequest, AuthResponse, AuthResponseData,
};
#[cfg(feature = "ssr")]
use koentji::interface::http::health::{healthz, readyz, version};

#[cfg(feature = "ssr")]
#[derive(OpenApi)]
#[openapi(
    info(
        title = "Koentji API",
        version = "1.0.0",
        description = "## Authentication versions

- **v1** authenticates an API key and device ID in one JSON request and consumes business quota. The JSON response includes the remaining quota.
- **v2** is a compatibility alias for v1 with the same request, response, validation, and quota behavior.
- **v3** uses the root-signed manifest to authorize one add-on ID or all valid IDs. Each license row supports one active installation bound to its add-on. It uses signed challenges and signed, encrypted enrollment and authorization responses. Each new successful /v3/auth renewal costs one unit of the same quota used by v1 and v2. Challenges, enrollment, recovery and exact retries are free. Eligible licenses can still use v1 and v2 after v3 enrollment. On self-hosted instances, v3 requires a configured provider and enabled issuance.

V3 JOSE responses include `Cache-Control: no-store`. Send v3 requests without a `Content-Encoding` header.

See the [Quickstart](/quickstart) or copy the complete DTOs for [v1](/quickstart?version=v1&view=dto), [v2](/quickstart?version=v2&view=dto), or [v3](/quickstart?version=v3&view=dto). Decoded v3 schemas describe the contents of JOSE messages. The HTTP body remains a compact string for JOSE media types."
    ),
    paths(
        koentji::interface::http::auth_endpoint::auth_endpoint,
        koentji::interface::http::auth_endpoint::auth_endpoint_v2,
        koentji::auth_v3::keys,
        koentji::auth_v3::challenge,
        koentji::auth_v3::activate,
        koentji::auth_v3::auth,
    ),
    components(schemas(AuthRequest, AuthResponse, AuthResponseData, AuthError)),
    modifiers(&AuthModels),
    tags(
        (name = "Authentication", description = "API key and device ID authentication for v1 and v2"),
        (name = "Auth v3 trial", description = "Challenge, enrollment, recovery, and lease renewal for the opt-in v3 pilot"),
    )
)]
struct ApiDoc;

#[cfg(all(test, feature = "ssr"))]
mod tests {
    use super::*;

    #[test]
    fn openapi_preserves_reference_fields_and_nested_models() {
        let spec = serde_json::to_value(ApiDoc::openapi()).unwrap();
        let schemas = &spec["components"]["schemas"];
        for v3 in [false, true] {
            let models = koentji::auth_contracts::schemas(v3);
            for (name, model) in models.as_object().unwrap() {
                let actual = &schemas[name];
                assert_eq!(actual["required"], model["required"], "{name}");
                for (key, field) in model["properties"].as_object().unwrap() {
                    let published = &actual["properties"][key];
                    for (attr, value) in field.as_object().unwrap() {
                        assert_eq!(&published[attr], value, "{name}.{key}.{attr}");
                    }
                }
            }
        }
        let errors = &spec["paths"]["/v1/auth"]["post"]["responses"];
        assert_eq!(
            errors["500"]["content"]["application/json"]["schema"]["$ref"],
            "#/components/schemas/AuthServerError"
        );
        assert_eq!(
            errors["401"]["content"]["application/json"]["schema"]["$ref"],
            "#/components/schemas/AuthError"
        );
    }

    #[test]
    fn openapi_preserves_the_legacy_auth_alias() {
        let spec = serde_json::to_value(ApiDoc::openapi()).unwrap();
        let v1 = &spec["paths"]["/v1/auth"]["post"];
        let v2 = &spec["paths"]["/v2/auth"]["post"];

        assert_eq!(
            v1["requestBody"]["content"]["application/json"]["schema"]["$ref"],
            "#/components/schemas/AuthRequest"
        );
        assert_eq!(v1["requestBody"], v2["requestBody"]);
        assert_eq!(v1["responses"], v2["responses"]);
    }

    #[test]
    fn openapi_documents_v3_media_types_and_unavailability() {
        let spec = serde_json::to_value(ApiDoc::openapi()).unwrap();
        let paths = &spec["paths"];
        let keys = &paths["/v3/keys"]["get"];
        let challenge = &paths["/v3/challenge"]["post"];
        let activate = &paths["/v3/activate"]["post"];
        let auth = &paths["/v3/auth"]["post"];

        assert!(keys.get("requestBody").is_none());
        assert_eq!(
            challenge["requestBody"]["content"]["application/json"]["schema"]["$ref"],
            "#/components/schemas/ChallengeInput"
        );
        assert_eq!(
            spec["components"]["schemas"]["ChallengeInput"]["properties"]["client_nonce"]["type"],
            "string"
        );
        for operation in [keys, challenge, activate, auth] {
            let responses = &operation["responses"];
            assert_eq!(
                responses["200"]["content"]["application/jose"]["schema"]["type"],
                "string"
            );
            for status in ["415", "503"] {
                assert_eq!(
                    responses[status]["content"]["application/json"]["schema"]["$ref"],
                    "#/components/schemas/V3ErrorResponse"
                );
            }
        }
        for operation in [activate, auth] {
            assert_eq!(
                operation["requestBody"]["content"]["application/jose"]["schema"]["type"],
                "string"
            );
            let denial = &operation["responses"]["401"]["content"];
            assert_eq!(
                denial["application/json"]["schema"]["$ref"],
                "#/components/schemas/V3ErrorResponse"
            );
            assert_eq!(denial["application/jose"]["schema"]["type"], "string");
        }
    }
}

#[cfg(feature = "ssr")]
#[actix_web::main]
async fn main() -> std::io::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(|s| s.as_str()) == Some("run-migrations") {
        dotenvy::dotenv().ok();
        let memberships = koentji::interface::http::memberships::MembershipApi::from_environment()?;
        let pool = koentji::db::create_pool().await;
        if let Some(api) = memberships {
            api.verify_database(&pool).await?;
        }
        koentji::db::run_migrations(&pool).await;
        println!("All migrations done.");
        return Ok(());
    }

    use actix_files::Files;
    use actix_web::*;
    use cookie::Key;
    use koentji::admin_session::AdminSessionMiddleware;
    use koentji::app::*;
    use leptos::config::get_configuration;
    use leptos::prelude::*;
    use leptos_actix::{generate_route_list, LeptosRoutes};
    use leptos_meta::{HashedStylesheet, MetaTags};
    use utoipa_swagger_ui::SwaggerUi;

    use koentji::application::{
        AuthenticateApiKey, ExtendExpiration, IssueKey, ReassignDevice, ResetRateLimit, RevokeKey,
        UnrevokeKey,
    };
    use koentji::domain::admin_access::{LockoutPolicy, LoginAttemptLedger};
    use koentji::infrastructure::cache::MokaAuthCache;
    use koentji::infrastructure::postgres::{
        PostgresAuditEventRepository, PostgresIssuedKeyRepository,
    };
    use koentji::infrastructure::telemetry::{AccessLog, RequestIdMiddleware};

    dotenvy::dotenv().ok();
    // JSON structured logging. `.init()` also installs the `tracing-log`
    // bridge (default feature), so every existing `log::` call site is
    // captured into the same JSON sink — no per-call-site migration
    // needed. `RUST_LOG` overrides the default filter.
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info,sqlx=warn,hyper=warn"));
    tracing_subscriber::fmt()
        .json()
        .with_env_filter(filter)
        .init();

    // Server-side panic hook. The default hook only prints to stderr and
    // is replaced here so a panicked worker thread emits a structured
    // `error` line into the same sink as everything else. `capture()`
    // honours `RUST_BACKTRACE` — no cost unless an operator turns it on.
    std::panic::set_hook(Box::new(|info| {
        let backtrace = std::backtrace::Backtrace::capture();
        tracing::error!(panic = %info, backtrace = %backtrace, "server thread panicked");
    }));

    // Reject invalid administrator/session configuration before startup can
    // commit database migrations. Never log the supplied credential material.
    // Session cookie `Secure` flag. Defaults to `true` — shipping an
    // admin session cookie over plain HTTP in production is a
    // credential-theft vector. Dev and e2e run on `http://localhost`
    // and must opt out with `COOKIE_SECURE=false`. Misconfiguration is
    // visible at boot via the warn line.
    //
    // `cookie_secure` doubles as this binary's production-posture signal:
    // a deployment that has *not* opted out of secure cookies is treated
    // as production, and the credential fail-closed checks below refuse
    // to boot on insecure defaults.
    let cookie_secure = match std::env::var("COOKIE_SECURE").as_deref() {
        Ok("false") | Ok("0") | Ok("no") => false,
        Ok(_) => true,
        Err(_) => {
            log::warn!(
                "COOKIE_SECURE not set, defaulting to true — set COOKIE_SECURE=false for local dev"
            );
            true
        }
    };

    // Session signing/encryption key. A fixed fallback would let anyone
    // who reads the source forge an admin session cookie, so we only
    // permit the insecure dev default when the deployment has declared a
    // dev posture (`COOKIE_SECURE=false`). In production posture a
    // missing/empty/too-short `SECRET_KEY` fails closed rather than
    // silently signing sessions with a known key.
    let secret_key = match std::env::var("SECRET_KEY") {
        Ok(k) if !k.trim().is_empty() => {
            if k.len() < 64 {
                log::error!(
                    "SECRET_KEY must be at least 64 bytes (got {}). Refusing to start.",
                    k.len()
                );
                std::process::exit(1);
            }
            k
        }
        _ => {
            if cookie_secure {
                log::error!(
                    "SECRET_KEY is not set. Refusing to start in production posture with a \
                     known, source-visible default key (admin sessions would be forgeable). \
                     Set SECRET_KEY to a random value of at least 64 bytes, or set \
                     COOKIE_SECURE=false for local dev."
                );
                std::process::exit(1);
            }
            log::warn!(
                "SECRET_KEY not set — using the insecure dev default \
                 (permitted only because COOKIE_SECURE=false)"
            );
            "a-very-secret-key-that-should-be-at-least-64-bytes-long-for-security-purposes-change-me"
                .to_string()
        }
    };
    let cookie_key = Key::from(secret_key.as_bytes());

    // Admin password posture. The plaintext `ADMIN_PASSWORD` fallback
    // exists only for local dev/e2e. In production posture
    // (`COOKIE_SECURE=true`) require the argon2id `ADMIN_PASSWORD_HASH`
    // and refuse to start on a plaintext-only configuration — otherwise a
    // default such as `ADMIN_PASSWORD=admin` silently becomes the live
    // admin credential.
    if cookie_secure {
        let password_hash = std::env::var("ADMIN_PASSWORD_HASH").unwrap_or_default();
        if password_hash.trim().is_empty() {
            log::error!(
                "ADMIN_PASSWORD_HASH is not set. Refusing to start in production posture with \
                 the plaintext ADMIN_PASSWORD fallback. Set ADMIN_PASSWORD_HASH to an argon2id \
                 PHC hash (see `make hash-admin-password`), or set COOKIE_SECURE=false for local \
                 dev."
            );
            std::process::exit(1);
        }
        koentji::domain::admin_access::AdminCredentials::from_hash(password_hash.trim()).map_err(
            |_| {
                std::io::Error::other(
                    "ADMIN_PASSWORD_HASH must be a complete Argon2id v19 PHC string.",
                )
            },
        )?;
    }

    let memberships = koentji::interface::http::memberships::MembershipApi::from_environment()?;
    if !cookie_secure && memberships.as_ref().is_some_and(|api| api.is_production()) {
        return Err(std::io::Error::other(
            "Production memberships require COOKIE_SECURE=true",
        ));
    }
    tracing::info!("Starting Koentji server...");

    let pool = koentji::db::create_pool().await;
    if let Some(api) = &memberships {
        api.verify_database(&pool).await?;
    }
    koentji::db::run_migrations(&pool).await;

    let ch_client = koentji::clickhouse_db::create_client().await;
    koentji::clickhouse_db::run_migrations(&ch_client).await;

    let auth_event_sink: std::sync::Arc<dyn koentji::domain::authentication::AuthEventSink> =
        std::sync::Arc::new(
            koentji::infrastructure::clickhouse::auth_event_sink::ClickHouseAuthEventSink::spawn(
                ch_client.clone(),
            ),
        );

    let cache_ttl: u64 = std::env::var("AUTH_CACHE_TTL_SECONDS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(900);
    log::info!("Auth cache TTL: {}s", cache_ttl);

    let issued_key_repo: std::sync::Arc<dyn koentji::domain::authentication::IssuedKeyRepository> =
        std::sync::Arc::new(PostgresIssuedKeyRepository::new(pool.clone()));
    let auth_cache_port: std::sync::Arc<dyn koentji::domain::authentication::AuthCachePort> =
        std::sync::Arc::new(MokaAuthCache::new(cache_ttl));
    let audit_port: std::sync::Arc<dyn koentji::domain::authentication::AuditEventPort> =
        std::sync::Arc::new(PostgresAuditEventRepository::new(pool.clone()));
    let auth_handler = std::sync::Arc::new(AuthenticateApiKey::new(
        issued_key_repo.clone(),
        auth_cache_port.clone(),
    ));
    let issue_key = std::sync::Arc::new(IssueKey::new(issued_key_repo.clone(), audit_port.clone()));
    let revoke_key = std::sync::Arc::new(RevokeKey::new(
        issued_key_repo.clone(),
        auth_cache_port.clone(),
        audit_port.clone(),
    ));
    let unrevoke_key = std::sync::Arc::new(UnrevokeKey::new(
        issued_key_repo.clone(),
        auth_cache_port.clone(),
        audit_port.clone(),
    ));
    let reassign_device = std::sync::Arc::new(ReassignDevice::new(
        issued_key_repo.clone(),
        auth_cache_port.clone(),
        audit_port.clone(),
    ));
    let reset_rate_limit = std::sync::Arc::new(ResetRateLimit::new(
        issued_key_repo.clone(),
        auth_cache_port.clone(),
        audit_port.clone(),
    ));
    let extend_expiration = std::sync::Arc::new(ExtendExpiration::new(
        issued_key_repo.clone(),
        auth_cache_port.clone(),
        audit_port.clone(),
    ));

    let auth_event_sink_data = auth_event_sink.clone();
    let ch_client_data = ch_client.clone();
    let login_ledger = std::sync::Arc::new(LoginAttemptLedger::new(LockoutPolicy::default_admin()));

    let conf = get_configuration(None).unwrap();
    let addr = conf.leptos_options.site_addr;

    log::info!("Listening on http://{}", &addr);

    let workers: usize = std::env::var("WORKERS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(4);

    // Graceful shutdown: `HttpServer::shutdown_timeout(30)` gives
    // in-flight requests up to 30s to drain after SIGTERM before
    // connections are force-closed. Configurable via
    // `SHUTDOWN_TIMEOUT_SECONDS` for operators whose longest request
    // (e.g. a slow report) exceeds 30s. `run()` already traps
    // SIGTERM/SIGINT on unix; we keep a clone of the pool outside the
    // factory closure so it can be closed cleanly after drain.
    let shutdown_timeout_secs: u64 = std::env::var("SHUTDOWN_TIMEOUT_SECONDS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(30);
    let shutdown_pool = pool.clone();

    let auth_v3 =
        koentji::infrastructure::crypto::local_provider::from_environment(&pool, cookie_secure)
            .await?;

    let private_server = match memberships {
        Some(api) => Some(api.start(pool.clone(), auth_cache_port.clone()).await?),
        None => None,
    };
    let server = HttpServer::new(move || {
        let routes = generate_route_list(App);
        let leptos_options = &conf.leptos_options;
        let site_root = leptos_options.site_root.clone().to_string();
        let pool = pool.clone();
        let auth_handler = auth_handler.clone();
        let issue_key = issue_key.clone();
        let revoke_key = revoke_key.clone();
        let unrevoke_key = unrevoke_key.clone();
        let reassign_device = reassign_device.clone();
        let reset_rate_limit = reset_rate_limit.clone();
        let extend_expiration = extend_expiration.clone();
        let cache_port_data = auth_cache_port.clone();
        let login_ledger = login_ledger.clone();
        let auth_event_sink = auth_event_sink_data.clone();
        let ch_client = ch_client_data.clone();

        actix_web::App::new()
            .app_data(web::Data::new(auth_handler))
            .app_data(web::Data::from(auth_event_sink))
            .app_data(web::Data::new(issue_key))
            .app_data(web::Data::new(revoke_key))
            .app_data(web::Data::new(unrevoke_key))
            .app_data(web::Data::new(reassign_device))
            .app_data(web::Data::new(reset_rate_limit))
            .app_data(web::Data::new(extend_expiration))
            .app_data(web::Data::new(cache_port_data))
            .app_data(web::Data::new(login_ledger))
            .app_data(web::Data::new(ch_client))
            .service(auth_endpoint)
            .service(auth_endpoint_v2)
            .configure(koentji::auth_v3::configure)
            .configure(|cfg| {
                if let Some(service) = &auth_v3 { cfg.app_data(web::Data::new(service.clone())); }
            })
            .service(healthz)
            .service(readyz)
            .service(version)
            .service(
                web::resource("/docs").route(web::get().to(|| async {
                    actix_web::HttpResponse::PermanentRedirect()
                        .append_header(("Location", "/docs/"))
                        .finish()
                })),
            )
            .service(
                SwaggerUi::new("/docs/{_:.*}")
                    .url("/api-docs/openapi.json", ApiDoc::openapi()),
            )
            .wrap(AdminSessionMiddleware::new(cookie_key.clone(), cookie_secure))
            // AccessLog sits above Session so every request — including
            // auth-failed ones — produces a line. Actix runs wraps in
            // reverse order (last `.wrap` runs first on request), so
            // RequestIdMiddleware must be added *after* AccessLog to
            // set the extension before AccessLog reads it.
            .wrap(AccessLog)
            .wrap(RequestIdMiddleware)
            .app_data(web::Data::new(pool))
            .service(Files::new("/pkg", format!("{site_root}/pkg")))
            .service(Files::new("/assets", &site_root))
            .service(favicon)
            .leptos_routes(routes, {
                let leptos_options = leptos_options.clone();
                move || {
                    view! {
                        <!DOCTYPE html>
                        <html lang="en">
                            <head>
                                <meta charset="utf-8"/>
                                <meta name="viewport" content="width=device-width, initial-scale=1"/>
                                <link rel="icon" type="image/svg+xml" href="/assets/koentji.svg"/>
                                <script src=env!("APPEARANCE_JS")></script>
                                <AutoReload options=leptos_options.clone() />
                                <HydrationScripts options=leptos_options.clone()/>
                                // Emits <link rel="stylesheet" href="/pkg/koentji.<hash>.css">
                                // by reading hash.txt next to the binary. Replaces the
                                // former hard-coded <Stylesheet> in app.rs.
                                <HashedStylesheet options=leptos_options.clone() id="leptos"/>
                                <MetaTags/>
                            </head>
                            <body>
                                <App/>
                            </body>
                        </html>
                    }
                }
            })
            .app_data(web::Data::new(leptos_options.to_owned()))
    })
    .workers(workers)
    .shutdown_timeout(shutdown_timeout_secs)
    .bind(&addr)?
    .run();

    let outcome = match private_server {
        Some(private) => tokio::try_join!(server, private).map(|_| ()),
        None => server.await,
    };
    log::info!("HTTP server stopped; closing Postgres pool…");
    shutdown_pool.close().await;
    log::info!("Postgres pool closed; shutdown complete.");
    outcome
}

#[cfg(feature = "ssr")]
#[actix_web::get("favicon.ico")]
async fn favicon(
    leptos_options: actix_web::web::Data<leptos::config::LeptosOptions>,
) -> actix_web::Result<actix_files::NamedFile> {
    let leptos_options = leptos_options.into_inner();
    let site_root = &leptos_options.site_root;
    Ok(actix_files::NamedFile::open(format!(
        "{site_root}/favicon.ico"
    ))?)
}

#[cfg(not(any(feature = "ssr", feature = "csr")))]
pub fn main() {}

#[cfg(all(not(feature = "ssr"), feature = "csr"))]
pub fn main() {
    use koentji::app::*;
    console_error_panic_hook::set_once();
    leptos::mount_to_body(App);
}
