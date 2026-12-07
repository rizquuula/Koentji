use std::time::Duration;

use sqlx::postgres::PgPoolOptions;
use sqlx::{PgPool, Postgres, Transaction};

/// Defaults tuned for the dashboard + `/v1/auth` mix:
/// - `acquire_timeout(5s)`: a request waiting longer than this for a
///   connection is stuck behind a saturated pool, not just slow —
///   fail loud so the client retries and the incident is visible.
/// - `idle_timeout(10m)`: reclaim cold connections so Postgres isn't
///   carrying ~20 idle backends forever, but keep enough warmth that
///   a burst of traffic doesn't pay reconnect latency.
/// - `test_before_acquire(true)`: a Postgres restart or network blip
///   silently invalidates pooled sockets; a cheap `SELECT 1` before
///   handing a connection out prevents the first-request-after-blip
///   from 500-ing on every pooled socket in turn.
pub async fn create_pool() -> PgPool {
    let database_url = std::env::var("DATABASE_URL").expect("DATABASE_URL must be set");

    let redacted = redact_password(&database_url);

    match PgPoolOptions::new()
        .max_connections(20)
        .acquire_timeout(Duration::from_secs(5))
        .idle_timeout(Duration::from_secs(600))
        .test_before_acquire(true)
        .connect(&database_url)
        .await
    {
        Ok(pool) => {
            log::info!("Connected to Postgres at {}", redacted);
            pool
        }
        Err(sqlx::Error::PoolTimedOut) => {
            log::error!(
                "Could not reach Postgres at {} within 5s. Is the database running? \
                 Try `make docker-up-db`, or check DATABASE_URL (host/port/credentials) and firewall.",
                redacted
            );
            panic!(
                "Database unreachable: PoolTimedOut connecting to {}",
                redacted
            );
        }
        Err(e) => {
            log::error!(
                "Failed to create database pool for {}: {} ({:?})",
                redacted,
                e,
                e
            );
            panic!("Failed to create database pool for {}: {}", redacted, e);
        }
    }
}

/// Strip the password out of a Postgres URL so it's safe to log.
/// `postgres://user:secret@host/db` → `postgres://user:***@host/db`.
fn redact_password(url: &str) -> String {
    match (url.find("://"), url.find('@')) {
        (Some(scheme_end), Some(at)) if scheme_end + 3 < at => {
            let creds = &url[scheme_end + 3..at];
            if let Some(colon) = creds.find(':') {
                let user = &creds[..colon];
                return format!("{}://{}:***{}", &url[..scheme_end], user, &url[at..]);
            }
            url.to_string()
        }
        _ => url.to_string(),
    }
}

include!(concat!(env!("OUT_DIR"), "/migrations.rs"));

const MIGRATION_LOCK_TIMEOUT_MS: i64 = 5_000;
const MIGRATION_STATEMENT_TIMEOUT_MS: i64 = 60_000;

/// Apply embedded migrations or fail startup. Callers that need a typed
/// database error can use [`try_run_migrations`].
pub async fn run_migrations(pool: &PgPool) {
    try_run_migrations(pool)
        .await
        .expect("Failed to run Postgres migrations");
}

/// Apply all pending schema changes and ledger entries atomically.
///
/// Migration lock waits (including advisory admission) are capped at five
/// seconds and statements at sixty seconds, preserving stricter nonzero
/// session or role limits. These are per-lock/per-statement limits, not a
/// deadline for the whole batch. Transaction-local settings cannot change
/// the limits of subsequent authentication requests on the pooled connection.
pub async fn try_run_migrations(pool: &PgPool) -> Result<(), sqlx::Error> {
    // Every replica may boot at once. Serialize schema changes and their
    // ledger records, and roll back the complete batch on a failed migration.
    let mut tx = pool.begin().await?;
    let (applied, skipped) = match apply_migrations(&mut tx).await {
        Ok(counts) => counts,
        Err(error) => {
            // Await rollback before reporting failure: timed-out DDL must not
            // leave its earlier schema changes, ledger entries, or locks behind.
            tx.rollback().await?;
            return Err(error);
        }
    };
    tx.commit().await?;
    let total = MIGRATIONS.len();
    log::info!(
        "Postgres migrations done: {applied} newly applied, {skipped} already present ({total} total)"
    );
    Ok(())
}

async fn apply_migrations(
    tx: &mut Transaction<'_, Postgres>,
) -> Result<(usize, usize), sqlx::Error> {
    // pg_settings exposes these USERSET parameters numerically in milliseconds.
    // A zero value disables a timeout; clamp it to our cap rather than keeping
    // an unbounded wait. Never increase an existing stricter positive limit.
    let _: (String, String) = sqlx::query_as(
        "SELECT
            set_config('lock_timeout',
                (CASE WHEN lock_setting.setting::bigint > 0
                    THEN LEAST(lock_setting.setting::bigint, $1)
                    ELSE $1 END)::text || 'ms', true),
            set_config('statement_timeout',
                (CASE WHEN statement_setting.setting::bigint > 0
                    THEN LEAST(statement_setting.setting::bigint, $2)
                    ELSE $2 END)::text || 'ms', true)
         FROM pg_settings lock_setting CROSS JOIN pg_settings statement_setting
         WHERE lock_setting.name = 'lock_timeout'
           AND statement_setting.name = 'statement_timeout'",
    )
    .bind(MIGRATION_LOCK_TIMEOUT_MS)
    .bind(MIGRATION_STATEMENT_TIMEOUT_MS)
    .fetch_one(&mut **tx)
    .await?;
    sqlx::query("SELECT pg_advisory_xact_lock(5089138071630705251)")
        .execute(&mut **tx)
        .await?;
    sqlx::raw_sql(
        "CREATE TABLE IF NOT EXISTS schema_migrations (
            filename    VARCHAR(255) PRIMARY KEY,
            applied_at  TIMESTAMPTZ NOT NULL DEFAULT NOW()
        )",
    )
    .execute(&mut **tx)
    .await?;

    let total = MIGRATIONS.len();

    log::info!("Postgres: checking {total} embedded migration(s)");

    let mut applied = 0usize;
    let mut skipped = 0usize;

    for (idx, (filename, sql)) in MIGRATIONS.iter().enumerate() {
        let already_applied: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM schema_migrations WHERE filename = $1)",
        )
        .bind(*filename)
        .fetch_one(&mut **tx)
        .await?;

        if already_applied {
            log::info!(
                "Postgres migration [{}/{total}] already applied: {filename}",
                idx + 1
            );
            skipped += 1;
            continue;
        }

        log::info!(
            "Postgres migration [{}/{total}] applying: {filename}",
            idx + 1
        );
        if let Err(error) = sqlx::raw_sql(sql).execute(&mut **tx).await {
            log::error!("Postgres migration {filename} failed; rolling back the batch");
            return Err(error);
        }

        sqlx::query("INSERT INTO schema_migrations (filename) VALUES ($1)")
            .bind(*filename)
            .execute(&mut **tx)
            .await?;

        log::info!(
            "Postgres migration [{}/{total}] applied: {filename}",
            idx + 1
        );
        applied += 1;
    }

    Ok((applied, skipped))
}
