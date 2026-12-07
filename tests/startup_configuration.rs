//! Invalid production credentials must fail before startup changes the schema.
#![cfg(feature = "ssr")]

use std::{str::FromStr, time::Duration};

use argon2::{
    password_hash::{rand_core::OsRng, SaltString},
    Argon2, PasswordHasher,
};
use sqlx::{
    postgres::{PgConnectOptions, PgPoolOptions},
    ConnectOptions,
};

#[tokio::test]
async fn invalid_secure_startup_configuration_leaves_an_empty_database_untouched() {
    let maintenance = std::env::var("KOENTJI_TEST_MAINTENANCE_URL")
        .unwrap_or_else(|_| "postgres://koentji:koentji@127.0.0.1:5432/postgres".into());
    let options = PgConnectOptions::from_str(&maintenance).unwrap();
    let admin = PgPoolOptions::new()
        .max_connections(1)
        .connect_with(options.clone())
        .await
        .unwrap();
    let database = format!("koentji_startup_{}", uuid::Uuid::now_v7().simple());
    sqlx::query(&format!("CREATE DATABASE {database}"))
        .execute(&admin)
        .await
        .unwrap();
    let target = options.database(&database);
    let pool = PgPoolOptions::new()
        .max_connections(1)
        .connect_with(target.clone())
        .await
        .unwrap();
    let directory = std::env::temp_dir().join(&database);
    std::fs::create_dir(&directory).unwrap();
    let valid_hash = Argon2::default()
        .hash_password(
            b"synthetic administrator",
            &SaltString::generate(&mut OsRng),
        )
        .unwrap()
        .to_string();

    let cases = [
        (Some("x".repeat(64)), None),
        (Some("x".repeat(64)), Some("not-a-phc-string".to_string())),
        (
            Some("x".repeat(64)),
            Some(valid_hash.replacen("argon2id", "argon2i", 1)),
        ),
        (
            Some("x".repeat(64)),
            Some(valid_hash.replacen(valid_hash.split('$').nth(4).unwrap(), "c2FsdA", 1)),
        ),
        (
            Some("x".repeat(64)),
            Some(valid_hash.replacen(valid_hash.split('$').nth(4).unwrap(), "abcde", 1)),
        ),
        (Some("too-short".to_string()), Some(valid_hash.clone())),
        (None, Some(valid_hash)),
    ];
    for (session_key, hash) in cases {
        let mut command = tokio::process::Command::new(env!("CARGO_BIN_EXE_koentji"));
        command
            .env_clear()
            .current_dir(&directory)
            .env("COOKIE_SECURE", "true")
            .env("DATABASE_URL", target.to_url_lossy().as_str())
            .env("ADMIN_PASSWORD", "synthetic plaintext fallback")
            .env("AUTH_V3_PROVIDER", "disabled")
            .env("LEPTOS_SITE_ADDR", "127.0.0.1:0")
            .kill_on_drop(true);
        if let Some(key) = &session_key {
            command.env("SECRET_KEY", key);
        }
        if let Some(hash) = &hash {
            command.env("ADMIN_PASSWORD_HASH", hash);
        }
        let output = tokio::time::timeout(Duration::from_secs(5), command.output())
            .await
            .expect("invalid startup must fail promptly")
            .expect("start the real server binary");
        assert!(!output.status.success());
        let public_tables: i64 =
            sqlx::query_scalar("SELECT count(*) FROM pg_tables WHERE schemaname='public'")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(public_tables, 0, "startup must not commit migrations");
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        for secret in ["synthetic plaintext fallback", "synthetic administrator"]
            .into_iter()
            .chain(session_key.as_deref())
            .chain(hash.as_deref())
        {
            assert!(!stdout.contains(secret) && !stderr.contains(secret));
        }
    }

    pool.close().await;
    sqlx::query(&format!("DROP DATABASE {database}"))
        .execute(&admin)
        .await
        .unwrap();
    admin.close().await;
    std::fs::remove_dir_all(directory).unwrap();
}
