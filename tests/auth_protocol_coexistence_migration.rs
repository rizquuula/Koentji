//! Upgrade an enrolled floor-3 database without losing its v3 state.
#![cfg(feature = "ssr")]

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use serde_json::{json, Value};
use sqlx::{postgres::PgConnectOptions, postgres::PgPoolOptions, PgPool};
use std::str::FromStr;

async fn snapshot(pool: &PgPool, table: &str) -> Value {
    // The caller supplies only the fixed table names below.
    sqlx::query_scalar(&format!("SELECT to_jsonb(row) FROM {table} row"))
        .fetch_one(pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn upgrade_preserves_enrollment_and_replay_state_while_enabling_all_protocols() {
    let url = std::env::var("KOENTJI_TEST_MAINTENANCE_URL")
        .unwrap_or_else(|_| "postgres://koentji:koentji@127.0.0.1:5432/postgres".into());
    let options = PgConnectOptions::from_str(&url).unwrap();
    let admin = PgPoolOptions::new()
        .max_connections(1)
        .connect_with(options.clone())
        .await
        .unwrap();
    let database = format!("koentji_coexistence_{}", uuid::Uuid::now_v7().simple());
    sqlx::query(&format!("CREATE DATABASE {database}"))
        .execute(&admin)
        .await
        .unwrap();
    let pool = PgPoolOptions::new()
        .max_connections(3)
        .connect_with(options.database(&database))
        .await
        .unwrap();

    // Prepare the actual previous schema and migration ledger, not a mock
    // approximation of the old v3 tables.
    sqlx::raw_sql("CREATE TABLE schema_migrations (filename VARCHAR(255) PRIMARY KEY, applied_at TIMESTAMPTZ NOT NULL DEFAULT NOW())")
        .execute(&pool).await.unwrap();
    for (filename, sql) in koentji::db::MIGRATIONS {
        if *filename >= "010_" {
            continue;
        }
        sqlx::raw_sql(sql).execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO schema_migrations(filename) VALUES($1)")
            .bind(filename)
            .execute(&pool)
            .await
            .unwrap();
    }
    let license: i32 = sqlx::query_scalar("INSERT INTO authentication_keys(key,device_id,subscription,rate_limit_daily,rate_limit_remaining) VALUES('migration-test-credential','-','basic',100,100) RETURNING id")
        .fetch_one(&pool).await.unwrap();
    let public_id = URL_SAFE_NO_PAD.encode([1u8; 32]);
    let installation_id = URL_SAFE_NO_PAD.encode([2u8; 32]);
    let request_id = URL_SAFE_NO_PAD.encode([3u8; 32]);
    let challenge_id = URL_SAFE_NO_PAD.encode([4u8; 32]);
    let fixture: Value =
        serde_json::from_str(include_str!("fixtures/auth_v3/go-jose-v4.1.9.json")).unwrap();
    sqlx::query("INSERT INTO auth_v3_license_state(license_id,public_id,credential_verifier,verifier_version,authorization_epoch) VALUES($1,$2,$3,'test-verifier',7)")
        .bind(license).bind(&public_id).bind(vec![5u8;32]).execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO auth_v3_installations(id,license_id,signing_jwk,encryption_jwk,signing_thumbprint,encryption_thumbprint) VALUES($1,$2,$3,$4,$5,$6)")
        .bind(&installation_id).bind(license).bind(&fixture["signing_public"]).bind(&fixture["encryption_public"])
        .bind(koentji::infrastructure::crypto::thumbprint(&fixture["signing_public"]).unwrap())
        .bind(koentji::infrastructure::crypto::thumbprint(&fixture["encryption_public"]).unwrap())
        .execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO auth_v3_results(license_id,request_id,payload_hash,operation,response,http_status,issued_at,expires_at,retain_until) VALUES($1,$2,$3,'auth',$4,200,now(),now()+interval '5 minutes',now()+interval '10 minutes')")
        .bind(license).bind(&request_id).bind(vec![6u8;32]).bind(fixture["jwe"].as_str().unwrap())
        .execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO auth_v3_challenges(id,product,operation,client_nonce,encryption_kid,created_at,expires_at,consumed_request) VALUES($1,'example-addon','auth',$2,'test-enc',now(),now()+interval '60 seconds',$3)")
        .bind(&challenge_id).bind(URL_SAFE_NO_PAD.encode([7u8;32])).bind(&request_id)
        .execute(&pool).await.unwrap();
    let mut expected_state = snapshot(&pool, "auth_v3_license_state").await;
    assert_eq!(expected_state["protocol_floor"], 3);
    expected_state["protocol_floor"] = json!(1);
    let mut installation = snapshot(&pool, "auth_v3_installations").await;
    installation["product"] = json!("example-addon");
    let result = snapshot(&pool, "auth_v3_results").await;
    let challenge = snapshot(&pool, "auth_v3_challenges").await;

    // Never guess the historical product or accept a wildcard on upgrade.
    assert!(koentji::db::try_run_migrations(&pool).await.is_err());
    let options = (*pool.connect_options()).clone();
    pool.close().await;
    let invalid = PgPoolOptions::new()
        .connect_with(options.clone().options([("koentji.legacy_product", "*")]))
        .await
        .unwrap();
    assert!(koentji::db::try_run_migrations(&invalid).await.is_err());
    invalid.close().await;
    let pool = PgPoolOptions::new()
        .max_connections(3)
        .connect_with(options.options([("koentji.legacy_product", "example-addon")]))
        .await
        .unwrap();
    tokio::join!(
        koentji::db::run_migrations(&pool),
        koentji::db::run_migrations(&pool),
        koentji::db::run_migrations(&pool),
    );
    assert_eq!(
        snapshot(&pool, "auth_v3_license_state").await,
        expected_state
    );
    assert_eq!(snapshot(&pool, "auth_v3_installations").await, installation);
    assert_eq!(snapshot(&pool, "auth_v3_results").await, result);
    assert_eq!(snapshot(&pool, "auth_v3_challenges").await, challenge);
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM schema_migrations")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(count as usize, koentji::db::MIGRATIONS.len());
    let new_license: i32 = sqlx::query_scalar("INSERT INTO authentication_keys(key,device_id,subscription,rate_limit_daily,rate_limit_remaining) VALUES('new-migration-credential','device','basic',100,100) RETURNING id")
        .fetch_one(&pool).await.unwrap();
    let default_floor: i16 = sqlx::query_scalar("INSERT INTO auth_v3_license_state(license_id,public_id,credential_verifier,verifier_version) VALUES($1,$2,$3,'test-verifier') RETURNING protocol_floor")
        .bind(new_license).bind(URL_SAFE_NO_PAD.encode([8u8;32])).bind(vec![9u8;32])
        .fetch_one(&pool).await.unwrap();
    assert_eq!(default_floor, 1);
    let product: String = sqlx::query_scalar("INSERT INTO auth_v3_installations(id,license_id,signing_jwk,encryption_jwk,signing_thumbprint,encryption_thumbprint) SELECT $1,$2,signing_jwk,encryption_jwk,signing_thumbprint,encryption_thumbprint FROM auth_v3_installations WHERE id=$3 RETURNING product")
        .bind(URL_SAFE_NO_PAD.encode([10u8; 32])).bind(new_license).bind(&installation_id)
        .fetch_one(&pool).await.unwrap();
    assert_eq!(product, "example-addon");
    assert!(
        sqlx::query("UPDATE auth_v3_license_state SET protocol_floor=3 WHERE license_id=$1")
            .bind(license)
            .execute(&pool)
            .await
            .is_err()
    );
    let remaining: f64 =
        sqlx::query_scalar("SELECT rate_limit_remaining FROM authentication_keys WHERE id=$1")
            .bind(license)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(remaining, 100.0);

    pool.close().await;
    sqlx::query(&format!("DROP DATABASE {database} WITH (FORCE)"))
        .execute(&admin)
        .await
        .unwrap();
    admin.close().await;
}
