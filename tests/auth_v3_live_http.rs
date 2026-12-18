//! Boot the actual server binary, generate offline trial configuration, and
//! activate/renew/revoke through real HTTP sockets against disposable data.
#![cfg(feature = "ssr")]

mod common;

const PRODUCT: &str = "another-addon";

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use josekit::jwk::{alg::ec::EcCurve, Jwk};
use koentji::{auth_v3::*, infrastructure::crypto};
use serde_json::{json, Value};
use std::{
    path::PathBuf,
    process::{Child, Command, Stdio},
    time::Duration,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

struct Trial {
    child: Child,
    directory: PathBuf,
}
impl Drop for Trial {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.directory);
    }
}
fn nonce() -> String {
    use rand::RngCore;
    let mut bytes = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    URL_SAFE_NO_PAD.encode(bytes)
}
async fn http(port: u16, path: &str, body: Option<&str>) -> std::io::Result<(u16, String)> {
    tokio::time::timeout(Duration::from_secs(10),async {
        let mut stream=tokio::net::TcpStream::connect(("127.0.0.1",port)).await?;
        let method=if body.is_some(){"POST"}else{"GET"};
        let body=body.unwrap_or("");
        let content_type=if path=="/v3/challenge" || path=="/v1/auth" || path=="/v2/auth" {"application/json"} else {"application/jose"};
        let wire=format!("{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\n\r\n{body}",body.len());
        stream.write_all(wire.as_bytes()).await?;
        let mut bytes=Vec::new();stream.read_to_end(&mut bytes).await?;
        let response=String::from_utf8(bytes).map_err(std::io::Error::other)?;
        let (headers,body)=response.split_once("\r\n\r\n").ok_or_else(||std::io::Error::other("Malformed HTTP response"))?;
        let status=headers.split_whitespace().nth(1).and_then(|s|s.parse().ok()).ok_or_else(||std::io::Error::other("Missing HTTP status"))?;
        // All exercised response bodies have a known length; an unexpected
        // transport format fails the test instead of being partially parsed.
        let length=headers.lines().find_map(|line|line.to_ascii_lowercase().strip_prefix("content-length: ").and_then(|s|s.parse::<usize>().ok()));
        if length!=Some(body.len()){return Err(std::io::Error::other("Unexpected HTTP body length"));}
        Ok((status,body.to_string()))
    }).await.map_err(|_|std::io::Error::other("HTTP deadline exceeded"))?
}
async fn challenge(port: u16, manifest: &Value, operation: &str) -> Value {
    let client_nonce = nonce();
    let body = json!({"v":3,"product":PRODUCT,"operation":operation,"client_nonce":client_nonce})
        .to_string();
    let (status, token) = http(port, "/v3/challenge", Some(&body)).await.unwrap();
    assert_eq!(status, 200, "{token}");
    let claims = crypto::verify_jws(
        &token,
        &manifest["signing_keys"][0]["jwk"],
        CHALLENGE_TYPE,
        "trial-sign",
    )
    .unwrap();
    assert_eq!(claims["product"], PRODUCT);
    assert_eq!(claims["aud"], PRODUCT);
    assert_eq!(claims["client_nonce"], client_nonce);
    claims
}
fn envelope(manifest: &Value, signing: &Jwk, claims: &Value, typ: &str) -> String {
    let thumb = crypto::thumbprint(&crypto::public_jwk(signing).unwrap()).unwrap();
    let signed = crypto::sign_jws(claims, signing, typ, &thumb).unwrap();
    crypto::encrypt_jwe(
        &signed,
        &manifest["encryption_keys"][0]["jwk"],
        REQUEST_ENVELOPE_TYPE,
        "trial-enc",
    )
    .unwrap()
}
fn open(manifest: &Value, encryption: &Jwk, token: &str, typ: &str) -> Value {
    let thumb = crypto::thumbprint(&crypto::public_jwk(encryption).unwrap()).unwrap();
    let inner = crypto::decrypt_jwe(token, encryption, RESPONSE_ENVELOPE_TYPE, &thumb).unwrap();
    crypto::verify_jws(
        &inner,
        &manifest["signing_keys"][0]["jwk"],
        typ,
        "trial-sign",
    )
    .unwrap()
}

async fn ready(child: &mut Child, port: u16) {
    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            assert!(
                child.try_wait().unwrap().is_none(),
                "server exited before readiness"
            );
            if http(port, "/readyz", None)
                .await
                .is_ok_and(|(status, _)| status == 200)
            {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("server must become ready");
}

#[tokio::test]
async fn actual_server_process_preserves_legacy_and_serves_configured_v3() {
    let pool = common::fresh_pool().await;
    let enrolled = common::a_key()
        .with_subscription("basic")
        .with_device("-")
        .insert(&pool)
        .await;
    let legacy = common::a_key()
        .with_subscription("basic")
        .insert(&pool)
        .await;
    let directory = std::env::temp_dir().join(format!(
        "koentji-auth-v3-live-{}-{}",
        std::process::id(),
        nonce()
    ));
    std::fs::create_dir(&directory).unwrap();
    let config = directory.join("trial.json");
    let generated = Command::new(env!("CARGO_BIN_EXE_auth-v3-trial-config"))
        .arg(&config)
        .output()
        .unwrap();
    assert!(generated.status.success(), "trial generator failed");
    assert!(!String::from_utf8_lossy(&generated.stdout).contains("\"d\""));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&config).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    let mut trust_path = config.as_os_str().to_os_string();
    trust_path.push(".trust.json");
    let trust: Value = serde_json::from_slice(&std::fs::read(trust_path).unwrap()).unwrap();
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let maintenance = std::env::var("KOENTJI_TEST_MAINTENANCE_URL")
        .unwrap_or_else(|_| "postgres://koentji:koentji@127.0.0.1:5432/postgres".into());
    let mut database = maintenance[..maintenance.rfind('/').unwrap()].to_string();
    database.push_str("/koentji_rs_test");
    let mut command = Command::new(env!("CARGO_BIN_EXE_koentji"));
    command
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("DATABASE_URL", database)
        .env("CLICKHOUSE_URL", "http://127.0.0.1:1/default")
        .env("ADMIN_USERNAME", "trial-admin")
        .env("ADMIN_PASSWORD", "trial-password")
        .env(
            "SECRET_KEY",
            "trial-cookie-key-only-for-isolated-server-e2e-0000000000000000000000",
        )
        .env("COOKIE_SECURE", "false")
        .env("WORKERS", "1")
        .env("LEPTOS_SITE_ADDR", format!("127.0.0.1:{port}"))
        .env("LEPTOS_HASH_FILES", "false")
        .env("AUTH_V3_PROVIDER", "experimental-file")
        .env("AUTH_V3_ISSUANCE_ENABLED", "true")
        .env("AUTH_V3_CONFIG_FILE", &config)
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let child = command.spawn().unwrap();
    let mut trial = Trial { child, directory };
    ready(&mut trial.child, port).await;
    let (status, token) = http(port, "/v3/keys", None).await.unwrap();
    assert_eq!(status, 200);
    let manifest = crypto::verify_jws(
        &token,
        &trust["root_public_jwk"],
        MANIFEST_TYPE,
        "trial-root",
    )
    .unwrap();
    assert_eq!(manifest["product"], "*");
    let signing = Jwk::generate_ec_key(EcCurve::P256).unwrap();
    let encryption = Jwk::generate_ec_key(EcCurve::P256).unwrap();
    let proof = challenge(port, &manifest, "activate").await;
    let claims = json!({"v":3,"product":PRODUCT,"aud":"koentji","operation":"activate","method":"POST","path":"/v3/activate",
        "request_id":nonce(),"client_nonce":proof["client_nonce"],"challenge_id":proof["challenge_id"],"license_key":enrolled.key,
        "signing_jwk":crypto::public_jwk(&signing).unwrap(),"encryption_jwk":crypto::public_jwk(&encryption).unwrap()});
    let activation = envelope(&manifest, &signing, &claims, ACTIVATION_TYPE);
    let (status, token) = http(port, "/v3/activate", Some(&activation)).await.unwrap();
    assert_eq!(status, 200, "{token}");
    let receipt = open(&manifest, &encryption, &token, ENROLLMENT_TYPE);
    assert_eq!(receipt["request_id"], claims["request_id"]);
    let installation = receipt["installation_id"].as_str().unwrap();
    for path in ["/v1/auth", "/v2/auth"] {
        let body =
            json!({"auth_key":legacy.key,"auth_device":legacy.device_id,"rate_limit_usage":0.5})
                .to_string();
        let (status, body) = http(port, path, Some(&body)).await.unwrap();
        assert_eq!(status, 200);
        let body: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(body["data"]["key"], legacy.key);
        // The first legacy call adopts the enrolled sentinel. The second
        // alias uses that same row without replacing its v3 identity.
        let body=json!({"auth_key":enrolled.key,"auth_device":"live-adopted-device","rate_limit_usage":0.5}).to_string();
        let (status, body) = http(port, path, Some(&body)).await.unwrap();
        assert_eq!(status, 200, "{path}: {body}");
        let body: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(body["data"]["key"], enrolled.key);
        assert_eq!(body["data"]["device"], "live-adopted-device");
    }
    let legacy_state: (String, f64) = sqlx::query_as(
        "SELECT device_id,rate_limit_remaining FROM authentication_keys WHERE id=$1",
    )
    .bind(enrolled.id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(legacy_state, ("live-adopted-device".to_string(), 5999.0));
    let retired: Option<chrono::DateTime<chrono::Utc>> =
        sqlx::query_scalar("SELECT revoked_at FROM auth_v3_installations WHERE id=$1")
            .bind(installation)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(
        retired.is_none(),
        "initial legacy adoption must preserve active v3 enrollment"
    );
    let proof = challenge(port, &manifest, "auth").await;
    let claims = json!({"v":3,"product":PRODUCT,"aud":"koentji","operation":"auth","method":"POST","path":"/v3/auth",
        "request_id":nonce(),"client_nonce":proof["client_nonce"],"challenge_id":proof["challenge_id"],"installation_id":installation});
    let auth = envelope(&manifest, &signing, &claims, AUTH_TYPE);
    let (status, token) = http(port, "/v3/auth", Some(&auth)).await.unwrap();
    assert_eq!(status, 200, "{token}");
    let lease = open(&manifest, &encryption, &token, LEASE_TYPE);
    assert_eq!(lease["installation_id"], installation);
    assert!(lease["exp"].as_i64().unwrap() - lease["iat"].as_i64().unwrap() <= 300);
    let retry = http(port, "/v3/auth", Some(&auth)).await.unwrap();
    assert_eq!(retry, (200, token));
    let remaining: f64 =
        sqlx::query_scalar("SELECT rate_limit_remaining FROM authentication_keys WHERE id=$1")
            .bind(enrolled.id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(
        remaining, 5998.0,
        "one v3 renewal and its exact retry consume one unit of shared quota"
    );
    sqlx::query("UPDATE authentication_keys SET deleted_at=clock_timestamp(),deleted_by='live-test' WHERE id=$1")
        .bind(enrolled.id).execute(&pool).await.unwrap();
    let proof = challenge(port, &manifest, "auth").await;
    let mut revoked = claims;
    revoked["request_id"] = json!(nonce());
    revoked["client_nonce"] = proof["client_nonce"].clone();
    revoked["challenge_id"] = proof["challenge_id"].clone();
    let request = envelope(&manifest, &signing, &revoked, AUTH_TYPE);
    let (status, token) = http(port, "/v3/auth", Some(&request)).await.unwrap();
    assert_eq!(status, 401);
    assert_eq!(
        open(&manifest, &encryption, &token, DENIAL_TYPE)["reason"],
        "revoked"
    );
    for path in ["/v1/auth", "/v2/auth"] {
        let body = json!({"auth_key":enrolled.key,"auth_device":"live-adopted-device"}).to_string();
        assert_eq!(
            http(port, path, Some(&body)).await.unwrap().0,
            401,
            "revocation applies to all protocols"
        );
    }
    // Restore eligibility before checking the disabled-v3 startup fence.
    sqlx::query("UPDATE authentication_keys SET deleted_at=NULL,deleted_by=NULL WHERE id=$1")
        .bind(enrolled.id)
        .execute(&pool)
        .await
        .unwrap();
    trial.child.kill().unwrap();
    trial.child.wait().unwrap();
    // A new trial root must not replace the database's pinned identity,
    // even when the replacement configuration is otherwise well formed.
    let other = trial.directory.join("different-root.json");
    assert!(Command::new(env!("CARGO_BIN_EXE_auth-v3-trial-config"))
        .arg(&other)
        .output()
        .unwrap()
        .status
        .success());
    command.env("AUTH_V3_CONFIG_FILE", &other);
    trial.child = command.spawn().unwrap();
    let status = tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            if let Some(status) = trial.child.try_wait().unwrap() {
                break status;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("mismatched trust must fail startup promptly");
    assert!(!status.success());
    // The startup fence leaves v3 unavailable while legacy routes work.
    command.env("AUTH_V3_ISSUANCE_ENABLED", "false");
    trial.child = command.spawn().unwrap();
    ready(&mut trial.child, port).await;
    assert_eq!(http(port, "/v3/keys", None).await.unwrap().0, 503);
    for path in ["/v1/auth", "/v2/auth"] {
        for (key, device) in [
            (&legacy.key, legacy.device_id.as_str()),
            (&enrolled.key, "live-adopted-device"),
        ] {
            let body = json!({"auth_key":key,"auth_device":device}).to_string();
            let (status, body) = http(port, path, Some(&body)).await.unwrap();
            assert_eq!(
                status, 200,
                "disabled v3 must leave every eligible legacy row usable: {body}"
            );
            let body: Value = serde_json::from_str(&body).unwrap();
            assert_eq!(body["data"]["key"], *key);
            assert_eq!(body["data"]["device"], device);
        }
    }
}
