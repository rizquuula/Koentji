//! Migration deadlines and rollback using real embedded SQL and independent
//! PostgreSQL sessions. Run only against a disposable maintenance instance.
#![cfg(feature = "ssr")]

use std::{str::FromStr, sync::Arc, time::Duration};

use chrono::Utc;
use koentji::{
    application::{AuthOutcome, AuthenticateApiKey},
    db::{try_run_migrations, MIGRATIONS},
    domain::authentication::{AuthKey, DeviceId, RateLimitUsage},
    infrastructure::{cache::MokaAuthCache, postgres::PostgresIssuedKeyRepository},
};
use sqlx::{
    postgres::{PgConnectOptions, PgPoolOptions},
    PgPool, Postgres, Transaction,
};
use tokio::{task::JoinHandle, time::Instant};

const MIGRATION_LOCK: i64 = 5_089_138_071_630_705_251;

struct Database {
    admin: PgPool,
    pool: PgPool,
    options: PgConnectOptions,
    name: String,
}

impl Database {
    async fn create() -> Self {
        let url = std::env::var("KOENTJI_TEST_MAINTENANCE_URL")
            .unwrap_or_else(|_| "postgres://koentji:koentji@127.0.0.1:5432/postgres".into());
        let options = PgConnectOptions::from_str(&url).unwrap();
        let admin = PgPoolOptions::new()
            .max_connections(1)
            .connect_with(options.clone())
            .await
            .unwrap();
        let name = format!("koentji_migration_bounds_{}", uuid::Uuid::now_v7().simple());
        // Only the fixed prefix and generated hexadecimal UUID form this name.
        sqlx::query(&format!("CREATE DATABASE {name}"))
            .execute(&admin)
            .await
            .unwrap();
        let options = options.database(&name);
        let pool = PgPoolOptions::new()
            .max_connections(6)
            .connect_with(options.clone())
            .await
            .unwrap();
        Self {
            admin,
            pool,
            options,
            name,
        }
    }

    async fn runner(&self, lock: &str, statement: &str) -> PgPool {
        PgPoolOptions::new()
            .max_connections(1)
            .connect_with(
                self.options
                    .clone()
                    .options([("lock_timeout", lock), ("statement_timeout", statement)]),
            )
            .await
            .unwrap()
    }

    async fn remove(self) {
        self.pool.close().await;
        sqlx::query(&format!("DROP DATABASE {} WITH (FORCE)", self.name))
            .execute(&self.admin)
            .await
            .unwrap();
        self.admin.close().await;
    }
}

async fn limits(pool: &PgPool) -> (i64, i64) {
    sqlx::query_as(
        "SELECT
            (SELECT setting::bigint FROM pg_settings WHERE name='lock_timeout'),
            (SELECT setting::bigint FROM pg_settings WHERE name='statement_timeout')",
    )
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn backend(pool: &PgPool) -> i32 {
    sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn wait_for_lock(pool: &PgPool, pid: i32, relation: Option<&str>) {
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            let waiting: bool = sqlx::query_scalar(
                "SELECT EXISTS(
                    SELECT 1 FROM pg_stat_activity a
                    WHERE a.pid=$1 AND a.wait_event_type='Lock'
                      AND ($2::text IS NULL OR EXISTS(
                          SELECT 1 FROM pg_locks l WHERE l.pid=a.pid
                            AND l.relation=to_regclass($2) AND NOT l.granted
                            AND l.mode='AccessExclusiveLock')))",
            )
            .bind(pid)
            .bind(relation)
            .fetch_one(pool)
            .await
            .unwrap();
            if waiting {
                return;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("the migration must actually contend for the held database lock");
}

async fn finish_and_release(
    task: &mut JoinHandle<Result<(), sqlx::Error>>,
    blocker: Transaction<'_, Postgres>,
    budget: Duration,
) -> (Result<(), sqlx::Error>, bool) {
    let first = tokio::time::timeout(budget, &mut *task).await;
    let exceeded_budget = first.is_err();
    // Release the external lock even when the tested deadline is broken. A
    // failing test must not leave its migration task waiting indefinitely.
    blocker.rollback().await.unwrap();
    let completed = match first {
        Ok(result) => result,
        Err(_) => tokio::time::timeout(Duration::from_secs(10), task)
            .await
            .expect("migration must finish once its external blocker is released"),
    };
    (
        completed.expect("typed migration failures must not panic"),
        exceeded_budget,
    )
}

fn assert_code(error: &sqlx::Error, expected: &str) {
    assert_eq!(
        error
            .as_database_error()
            .and_then(|error| error.code())
            .as_deref(),
        Some(expected),
        "unexpected database failure: {error}"
    );
}

#[actix_web::test]
async fn advisory_admission_uses_the_five_second_cap_and_leaves_no_schema() {
    let database = Database::create().await;
    let runner = database.runner("0", "0").await;
    let pid = backend(&runner).await;
    let mut blocker = database.pool.begin().await.unwrap();
    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(MIGRATION_LOCK)
        .execute(&mut *blocker)
        .await
        .unwrap();
    let candidate = runner.clone();
    let started = Instant::now();
    let mut task = actix_web::rt::spawn(async move { try_run_migrations(&candidate).await });
    wait_for_lock(&database.pool, pid, None).await;
    let (result, exceeded) = finish_and_release(&mut task, blocker, Duration::from_secs(8)).await;
    let elapsed = started.elapsed();
    assert!(!exceeded, "advisory admission exceeded its bounded wait");
    assert!(elapsed >= Duration::from_secs(4));
    assert_code(&result.unwrap_err(), "55P03");
    let ledger: Option<String> =
        sqlx::query_scalar("SELECT to_regclass('public.schema_migrations')::text")
            .fetch_one(&database.pool)
            .await
            .unwrap();
    assert!(ledger.is_none(), "failed admission cannot create schema");
    let (state, outside_transaction): (String, bool) =
        sqlx::query_as("SELECT state,xact_start IS NULL FROM pg_stat_activity WHERE pid=$1")
            .bind(pid)
            .fetch_one(&database.pool)
            .await
            .unwrap();
    assert_eq!(state, "idle");
    assert!(outside_transaction, "rollback must finish before returning");
    assert_eq!(backend(&runner).await, pid);
    assert_eq!(limits(&runner).await, (0, 0));
    runner.close().await;
    database.remove().await;
}

#[actix_web::test]
async fn a_stricter_statement_limit_cancels_admission_and_resets_on_rollback() {
    let database = Database::create().await;
    let existing = prepare_through_008(&database.pool).await;
    seed_legacy(&database.pool).await;
    let runner = database.runner("2s", "1500ms").await;
    let pid = backend(&runner).await;
    let mut blocker = database.pool.begin().await.unwrap();
    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(MIGRATION_LOCK)
        .execute(&mut *blocker)
        .await
        .unwrap();
    let candidate = runner.clone();
    let mut task = actix_web::rt::spawn(async move { try_run_migrations(&candidate).await });
    wait_for_lock(&database.pool, pid, None).await;
    legacy_auth(&database.pool, 9.5).await;
    let still_waiting = !task.is_finished();
    let (result, exceeded) = finish_and_release(&mut task, blocker, Duration::from_secs(3)).await;
    assert!(
        still_waiting,
        "legacy auth must finish during admission wait"
    );
    assert!(!exceeded, "the stricter statement limit was widened");
    assert_code(&result.unwrap_err(), "57014");
    assert_eq!(backend(&runner).await, pid);
    assert_eq!(limits(&runner).await, (2_000, 1_500));
    let manifest: Option<String> =
        sqlx::query_scalar("SELECT to_regclass('public.auth_v3_manifest_epoch')::text")
            .fetch_one(&database.pool)
            .await
            .unwrap();
    assert!(manifest.is_none());
    let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM schema_migrations")
        .fetch_one(&database.pool)
        .await
        .unwrap();
    assert_eq!(rows as usize, existing);
    legacy_auth(&runner, 9.0).await;
    runner.close().await;
    database.remove().await;
}

async fn prepare_through_008(pool: &PgPool) -> usize {
    sqlx::raw_sql(
        "CREATE TABLE schema_migrations(
            filename VARCHAR(255) PRIMARY KEY,
            applied_at TIMESTAMPTZ NOT NULL DEFAULT NOW())",
    )
    .execute(pool)
    .await
    .unwrap();
    let mut count = 0;
    for (filename, sql) in MIGRATIONS {
        if *filename >= "009_" {
            continue;
        }
        sqlx::raw_sql(sql).execute(pool).await.unwrap();
        sqlx::query("INSERT INTO schema_migrations(filename) VALUES($1)")
            .bind(filename)
            .execute(pool)
            .await
            .unwrap();
        count += 1;
    }
    count
}

async fn legacy_auth(pool: &PgPool, expected_remaining: f64) {
    let handler = AuthenticateApiKey::new(
        Arc::new(PostgresIssuedKeyRepository::new(pool.clone())),
        Arc::new(MokaAuthCache::new(900)),
    );
    let outcome = handler
        .execute(
            AuthKey::parse("migration-legacy-fixture").unwrap(),
            DeviceId::parse("migration-device").unwrap(),
            RateLimitUsage::literal(0.5),
            Utc::now(),
        )
        .await;
    match outcome {
        AuthOutcome::Success { remaining, .. } => {
            assert_eq!(remaining.value(), expected_remaining)
        }
        other => panic!("migration settings affected legacy authorization: {other:?}"),
    }
}

async fn seed_legacy(pool: &PgPool) {
    sqlx::query(
        "INSERT INTO authentication_keys
            (key,device_id,subscription,rate_limit_daily,rate_limit_remaining,rate_limit_updated_at)
         VALUES('migration-legacy-fixture','migration-device','basic',10,10,clock_timestamp())",
    )
    .execute(pool)
    .await
    .unwrap();
}

#[actix_web::test]
async fn ddl_wait_rolls_back_earlier_schema_and_ledger_then_runners_converge() {
    let database = Database::create().await;
    let existing = prepare_through_008(&database.pool).await;
    seed_legacy(&database.pool).await;
    let runner = database.runner("2500ms", "5s").await;
    let pid = backend(&runner).await;
    let mut blocker = database.pool.begin().await.unwrap();
    sqlx::query("LOCK TABLE public.auth_v3_license_state IN ACCESS SHARE MODE")
        .execute(&mut *blocker)
        .await
        .unwrap();
    let candidate = runner.clone();
    let mut task = actix_web::rt::spawn(async move { try_run_migrations(&candidate).await });
    // 009 creates its table and ledger entry before 010 attempts this lock.
    wait_for_lock(&database.pool, pid, Some("public.auth_v3_license_state")).await;
    let (result, exceeded) = finish_and_release(&mut task, blocker, Duration::from_secs(4)).await;
    assert!(!exceeded, "the stricter DDL lock limit was widened");
    assert_code(&result.unwrap_err(), "55P03");

    let rolled_back: Option<String> =
        sqlx::query_scalar("SELECT to_regclass('public.auth_v3_manifest_epoch')::text")
            .fetch_one(&database.pool)
            .await
            .unwrap();
    assert!(rolled_back.is_none(), "earlier pending DDL must roll back");
    let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM schema_migrations")
        .fetch_one(&database.pool)
        .await
        .unwrap();
    assert_eq!(
        rows as usize, existing,
        "earlier pending ledger rows rolled back"
    );
    assert_eq!(backend(&runner).await, pid);
    assert_eq!(limits(&runner).await, (2_500, 5_000));
    legacy_auth(&runner, 9.5).await;

    let (a, b, c) = tokio::join!(
        try_run_migrations(&database.pool),
        try_run_migrations(&database.pool),
        try_run_migrations(&database.pool),
    );
    a.unwrap();
    b.unwrap();
    c.unwrap();
    let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM schema_migrations")
        .fetch_one(&database.pool)
        .await
        .unwrap();
    assert_eq!(rows as usize, MIGRATIONS.len());
    let created: Option<String> =
        sqlx::query_scalar("SELECT to_regclass('public.auth_v3_manifest_epoch')::text")
            .fetch_one(&database.pool)
            .await
            .unwrap();
    assert!(created.is_some());
    // Success also restores limits before returning the same pooled backend.
    try_run_migrations(&runner).await.unwrap();
    assert_eq!(backend(&runner).await, pid);
    assert_eq!(limits(&runner).await, (2_500, 5_000));
    legacy_auth(&runner, 9.0).await;
    runner.close().await;
    database.remove().await;
}
