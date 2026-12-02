//! Multiple server replicas can initialize a fresh disposable database.
#![cfg(feature = "ssr")]

#[tokio::test]
async fn concurrent_replica_boots_apply_each_migration_once() {
    use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
    use std::str::FromStr;

    let url = std::env::var("KOENTJI_TEST_MAINTENANCE_URL")
        .unwrap_or_else(|_| "postgres://koentji:koentji@127.0.0.1:5432/postgres".into());
    let options = PgConnectOptions::from_str(&url).unwrap();
    let admin = PgPoolOptions::new()
        .max_connections(1)
        .connect_with(options.clone())
        .await
        .unwrap();
    let database = format!("koentji_migrations_{}", uuid::Uuid::now_v7().simple());
    // Name consists only of a fixed prefix and a generated hexadecimal UUID.
    sqlx::query(&format!("CREATE DATABASE {database}"))
        .execute(&admin)
        .await
        .unwrap();
    let pool = PgPoolOptions::new()
        .max_connections(3)
        .connect_with(options.database(&database))
        .await
        .unwrap();
    let first = koentji::db::run_migrations(&pool);
    let second = koentji::db::run_migrations(&pool);
    let third = koentji::db::run_migrations(&pool);
    tokio::join!(first, second, third);
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM schema_migrations")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(count as usize, koentji::db::MIGRATIONS.len());
    let v3: Option<String> =
        sqlx::query_scalar("SELECT to_regclass('public.auth_v3_installations')::text")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(v3.is_some());
    pool.close().await;
    sqlx::query(&format!("DROP DATABASE {database} WITH (FORCE)"))
        .execute(&admin)
        .await
        .unwrap();
    admin.close().await;
}
