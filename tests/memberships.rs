#![cfg(feature = "ssr")]

mod common;
#[path = "common/tls.rs"]
mod tls;

use std::{net::TcpListener, sync::Arc};

use chrono::{DateTime, Months, Utc};
use koentji::infrastructure::cache::MokaAuthCache;
use koentji::interface::http::memberships::MembershipApi;
use serde_json::{json, Value};

const TOKEN: &str = "test-token-012345678901234567890123";
const APPS: &str = r#"{"reader":"pro","editor":"basic","missing":"not-configured"}"#;
const EMAIL: &str = "member@example.org";

#[test]
fn private_listener_requires_explicit_complete_configuration() {
    assert!(MembershipApi::parse("", "", "", "", "", "", "")
        .unwrap()
        .is_none());
    assert!(MembershipApi::parse("false", "", "127.0.0.1:3010", TOKEN, APPS, "", "").is_err());
    for (addr, token, apps) in [
        ("", TOKEN, APPS),
        ("127.0.0.1:3010", "", APPS),
        ("127.0.0.1:3010", "short", APPS),
        ("127.0.0.1:3010", TOKEN, "{}"),
        ("127.0.0.1:3010", TOKEN, r#"{"a":"pro","b":"pro"}"#),
    ] {
        assert!(MembershipApi::parse("true", "", addr, token, apps, "", "").is_err());
    }
}

struct Service {
    base: String,
    client: reqwest::Client,
    pool: sqlx::PgPool,
    server: actix_web::dev::ServerHandle,
}

impl Service {
    async fn start() -> Self {
        let pool = common::fresh_pool().await;
        sqlx::query("TRUNCATE membership_operations")
            .execute(&pool)
            .await
            .unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let api = MembershipApi::parse("true", "", &addr, TOKEN, APPS, "", "")
            .unwrap()
            .unwrap();
        let server = api
            .serve(listener, pool.clone(), Arc::new(MokaAuthCache::new(60)))
            .await
            .unwrap();
        let handle = server.handle();
        actix_web::rt::spawn(server);
        Self {
            client: reqwest::Client::builder()
                .no_proxy()
                .pool_max_idle_per_host(0)
                .build()
                .unwrap(),
            base: format!("http://{addr}/internal/v1/memberships"),
            pool,
            server: handle,
        }
    }

    async fn post(&self, route: &str, token: &str, body: Value, expected: u16) -> Value {
        self.post_modes(route, token, body, expected, &["sandbox"])
            .await
    }

    async fn post_modes(
        &self,
        route: &str,
        token: &str,
        body: Value,
        expected: u16,
        modes: &[&str],
    ) -> Value {
        let mut request = self
            .client
            .post(format!("{}/{route}", self.base))
            .bearer_auth(token);
        for mode in modes {
            request = request.header("X-Koentji-Membership-Mode", *mode);
        }
        let response = request
            .header("Content-Type", "application/json")
            .body(body.to_string())
            .send()
            .await
            .unwrap();
        assert_eq!(response.status().as_u16(), expected);
        let body = response.text().await.unwrap();
        if expected != 200 {
            assert!(body.is_empty());
            return Value::Null;
        }
        serde_json::from_str(&body).unwrap()
    }
    async fn list(&self) -> Value {
        self.post("list", TOKEN, json!({"email":EMAIL}), 200).await
    }
}

fn grant(operation: &str, months: u32) -> Value {
    json!({"app":"reader","email":" Member@Example.org ","operation_id":operation,"months":months})
}

#[actix_web::test]
async fn grants_are_private_atomic_and_idempotent() {
    let service = Service::start().await;
    for route in ["list", "grant"] {
        service
            .post(route, "bad", json!({"email":EMAIL}), 401)
            .await;
    }
    for bad in [
        grant("", 1),
        grant("bad", 2),
        json!({"app":"other","email":EMAIL,"operation_id":"bad","months":1}),
    ] {
        service.post("grant", TOKEN, bad, 400).await;
    }
    assert_eq!(
        service.list().await,
        json!({"apps":["editor","reader"],"memberships":[]})
    );
    let (first, retry) = tokio::join!(
        service.post("grant", TOKEN, grant("one", 1), 200),
        service.post("grant", TOKEN, grant("one", 1), 200)
    );
    assert_eq!(first, retry);
    let expiry: DateTime<Utc> = serde_json::from_value(first["expires_at"].clone()).unwrap();
    assert!(expiry > Utc::now());
    assert_eq!(
        first,
        json!({"app":"reader","status":"active","expires_at":expiry})
    );
    assert_eq!(
        service.list().await,
        json!({"apps":["editor","reader"],"memberships":[first]})
    );
    service.post("grant", TOKEN, grant("one", 3), 409).await;
    let (count,unclaimed):(i64,bool) = sqlx::query_as("SELECT COUNT(*),bool_and(ak.device_id='-' AND ak.rate_limit_remaining=st.rate_limit_amount AND ak.email=$1) FROM authentication_keys ak JOIN subscription_types st ON st.id=ak.subscription_type_id")
        .bind(EMAIL).fetch_one(&service.pool).await.unwrap();
    assert_eq!((count, unclaimed), (1, true));
    sqlx::query("UPDATE authentication_keys SET device_id='bound', rate_limit_remaining=5.5")
        .execute(&service.pool)
        .await
        .unwrap();
    tokio::join!(
        service.post("grant", TOKEN, grant("two", 3), 200),
        service.post("grant", TOKEN, grant("three", 3), 200)
    );
    let (updated, device, remaining): (DateTime<Utc>, String, f64) =
        sqlx::query_as("SELECT expired_at,device_id,rate_limit_remaining FROM authentication_keys")
            .fetch_one(&service.pool)
            .await
            .unwrap();
    assert_eq!(updated, expiry + Months::new(3) + Months::new(3));
    assert_eq!((device.as_str(), remaining), ("bound", 5.5));
    assert_eq!(
        first,
        service.post("grant", TOKEN, grant("one", 1), 200).await
    );
    service.server.stop(true).await;
}

#[actix_web::test]
async fn existing_licenses_are_scoped_and_never_reassigned_or_unrevoked() {
    let service = Service::start().await;
    sqlx::query(
        "INSERT INTO authentication_keys(key,device_id,email,subscription,expired_at) VALUES
        ('old','bound','MEMBER@example.org','pro',now()-interval '3 years'),
        ('ignored','other','else@example.org','pro',NULL),
        ('ignored-2','other','member@example.org','enterprise',NULL)",
    )
    .execute(&service.pool)
    .await
    .unwrap();
    let list = service.list().await;
    assert_eq!(list["memberships"].as_array().unwrap().len(), 1);
    assert_eq!(list["memberships"][0]["status"], "expired");
    let granted = service.post("grant", TOKEN, grant("renew", 12), 200).await;
    let expiry: DateTime<Utc> = serde_json::from_value(granted["expires_at"].clone()).unwrap();
    assert!(expiry > Utc::now() + Months::new(11));
    for sql in ["UPDATE authentication_keys SET expired_at=NULL WHERE key='old'",
        "UPDATE authentication_keys SET deleted_at=now() WHERE key='old'",
        "UPDATE authentication_keys SET deleted_at=NULL, expired_at=now() WHERE key='old'; INSERT INTO authentication_keys(key,device_id,email,subscription) VALUES('duplicate','other','member@example.org','pro')"] {
        sqlx::raw_sql(sql).execute(&service.pool).await.unwrap();
        service.post("grant",TOKEN,grant("blocked",1),409).await;
        assert_eq!(service.list().await["apps"],json!(["editor"]));
    }
    service.server.stop(true).await;
}

#[actix_web::test]
async fn listener_rejects_an_unsuffixed_database() {
    let test_pool = common::test_pool().await;
    let pool = sqlx::postgres::PgPoolOptions::new()
        .connect_with((*test_pool.connect_options()).clone().database("postgres"))
        .await
        .unwrap();
    let api = MembershipApi::parse("true", "", "127.0.0.1:0", TOKEN, APPS, "", "")
        .unwrap()
        .unwrap();
    let result = api.start(pool, Arc::new(MokaAuthCache::new(60))).await;
    assert!(matches!(result,Err(error) if error.to_string().contains("_sandbox")));
}

#[actix_web::test]
async fn unsuccessful_operation_record_rolls_back_the_license() {
    let service = Service::start().await;
    sqlx::query("ALTER TABLE membership_operations ADD CONSTRAINT reject_test_operation CHECK (operation_id <> 'rollback-test')")
        .execute(&service.pool).await.unwrap();
    service
        .post("grant", TOKEN, grant("rollback-test", 6), 503)
        .await;
    sqlx::query("ALTER TABLE membership_operations DROP CONSTRAINT reject_test_operation")
        .execute(&service.pool)
        .await
        .unwrap();
    assert_eq!(service.list().await["memberships"], json!([]));
    service
        .post("grant", TOKEN, grant("rollback-test", 6), 200)
        .await;
    assert_eq!(
        service.list().await["memberships"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    service.server.stop(true).await;
}

#[actix_web::test]
async fn sandbox_rejects_missing_wrong_and_duplicate_modes() {
    let service = Service::start().await;
    for modes in [&[][..], &["production"], &["sandbox", "production"]] {
        service
            .post_modes("list", TOKEN, json!({"email":EMAIL}), 403, modes)
            .await;
        service
            .post_modes("grant", TOKEN, grant("blocked", 1), 403, modes)
            .await;
    }
    assert_eq!(service.list().await["memberships"], json!([]));
    service.server.stop(true).await;
}

#[actix_web::test]
async fn production_requires_tls_exact_database_and_matching_requests() {
    let (key, certificate) = tls::tls_identity(true);
    let database = format!("memberships_{}", uuid::Uuid::now_v7().simple());
    let dir = std::env::temp_dir().join(&database);
    std::fs::create_dir(&dir).unwrap();
    let cert = dir.join("cert.pem");
    let private_key = dir.join("key.pem");
    let cert_pem = certificate.to_pem().unwrap();
    std::fs::write(&cert, &cert_pem).unwrap();
    std::fs::write(&private_key, key.private_key_to_pem_pkcs8().unwrap()).unwrap();
    let cert = cert.to_str().unwrap();
    let private_key = private_key.to_str().unwrap();
    let parse = |sandbox, database, apps, cert, key| {
        MembershipApi::parse(sandbox, database, "127.0.0.1:0", TOKEN, apps, cert, key)
    };
    for (sandbox, db, apps, crt, key) in [
        ("true", database.as_str(), APPS, cert, private_key),
        ("true", "", APPS, cert, private_key),
        ("false", "koentji_test", APPS, cert, private_key),
        ("false", "koentji_sandbox", APPS, cert, private_key),
        ("false", "", APPS, cert, private_key),
        ("false", &database, "", cert, private_key),
        ("false", &database, APPS, "", private_key),
        ("false", &database, APPS, cert, ""),
        ("false", &database, APPS, cert, cert),
    ] {
        assert!(parse(sandbox, db, apps, crt, key).is_err());
    }

    let output = std::process::Command::new(env!("CARGO_BIN_EXE_koentji"))
        .env_clear()
        .env("COOKIE_SECURE", "false")
        .env("KOENTJI_MEMBERSHIP_ADDR", "127.0.0.1:0")
        .env("KOENTJI_MEMBERSHIP_PRODUCTION_DATABASE", &database)
        .env("KOENTJI_MEMBERSHIP_APPS", "{}")
        .env("KOENTJI_MEMBERSHIP_TOKEN", TOKEN)
        .env("KOENTJI_MEMBERSHIP_TLS_CERT", cert)
        .env("KOENTJI_MEMBERSHIP_TLS_KEY", private_key)
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr)
        .contains("Production memberships require COOKIE_SECURE=true"));

    let admin = common::test_pool().await;
    let production = |apps| {
        parse("false", &database, apps, cert, private_key)
            .unwrap()
            .unwrap()
    };
    assert!(production(APPS).verify_database(&admin).await.is_err());
    sqlx::query(&format!("CREATE DATABASE {database}"))
        .execute(&admin)
        .await
        .unwrap();
    let pool = sqlx::postgres::PgPoolOptions::new()
        .connect_with((*admin.connect_options()).clone().database(&database))
        .await
        .unwrap();
    let wrong_db = parse("false", "wrong_database", APPS, cert, private_key)
        .unwrap()
        .unwrap();
    assert!(wrong_db.verify_database(&pool).await.is_err());
    koentji::db::run_migrations(&pool).await;

    for apps in ["{}", APPS] {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = production(apps)
            .serve(listener, pool.clone(), Arc::new(MokaAuthCache::new(60)))
            .await
            .unwrap();
        let handle = server.handle();
        actix_web::rt::spawn(server);
        let client = reqwest::Client::builder()
            .no_proxy()
            .tls_certs_only([reqwest::Certificate::from_pem(&cert_pem).unwrap()])
            .build()
            .unwrap();
        let service = Service {
            base: format!("https://{addr}/internal/v1/memberships"),
            client,
            pool: pool.clone(),
            server: handle,
        };
        let body = json!({"email":EMAIL});
        assert!(service
            .client
            .post(format!("http://{addr}/internal/v1/memberships/list"))
            .send()
            .await
            .is_err());
        for modes in [&[][..], &["sandbox"], &["production", "sandbox"]] {
            service
                .post_modes("list", TOKEN, body.clone(), 403, modes)
                .await;
            service
                .post_modes("grant", TOKEN, grant("wrong-mode", 1), 403, modes)
                .await;
        }
        let mode = &["production"];
        service
            .post_modes("list", "bad", body.clone(), 401, mode)
            .await;
        let list = service.post_modes("list", TOKEN, body, 200, mode).await;
        assert_eq!(list["memberships"], json!([]));
        if apps == "{}" {
            assert_eq!(list["apps"], json!([]));
            service
                .post_modes("grant", TOKEN, grant("off", 1), 400, mode)
                .await;
        } else {
            assert_eq!(list["apps"], json!(["editor", "reader"]));
            let mut invalid = grant("extra-field", 1);
            invalid["device_id"] = json!("attacker");
            service.post_modes("grant", TOKEN, invalid, 400, mode).await;
            let first = service
                .post_modes("grant", TOKEN, grant("new", 1), 200, mode)
                .await;
            assert_eq!(
                first,
                json!({"app":"reader","status":"active","expires_at":first["expires_at"]})
            );
            assert_eq!(
                first,
                service
                    .post_modes("grant", TOKEN, grant("new", 1), 200, mode)
                    .await
            );
        }
        service.server.stop(false).await;
    }
    pool.close().await;
    sqlx::query(&format!("DROP DATABASE {database} WITH (FORCE)"))
        .execute(&admin)
        .await
        .unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}
