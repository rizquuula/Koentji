//! Postgres implementation of
//! [`crate::domain::authentication::IssuedKeyRepository`].
//!
//! Snapshot reads support admin views. Authorization uses a locked read,
//! the domain decision, and a quota update in one primary-DB transaction.
//! Lifecycle UPDATEs take the same row lock, ordering revocation and
//! policy changes with authorization across independent service instances.

use chrono::{DateTime, Utc};
use sqlx::PgPool;

use crate::domain::authentication::{
    AuthDecision, AuthKey, AuthVersion, ConsumeOutcome, DenialReason, DeviceId, DeviceReassignment,
    IssueKeyCommand, IssuedKey, IssuedKeyId, IssuedKeyRepository, RateLimitAmount, RateLimitLedger,
    RateLimitUsage, RateLimitWindow, RepositoryError, SubscriptionName,
};
use crate::domain::errors::DomainError;

#[derive(Clone)]
pub struct PostgresIssuedKeyRepository {
    pool: PgPool,
}

impl PostgresIssuedKeyRepository {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

#[async_trait::async_trait]
impl IssuedKeyRepository for PostgresIssuedKeyRepository {
    async fn find(
        &self,
        key: &AuthKey,
        device: &DeviceId,
    ) -> Result<Option<IssuedKey>, RepositoryError> {
        let row: Option<IssuedKeyRow> = sqlx::query_as::<_, IssuedKeyRow>(
            r#"
            SELECT
                ak.id,
                ak.key,
                ak.device_id,
                ak.subscription,
                ak.rate_limit_daily,
                ak.rate_limit_remaining,
                ak.rate_limit_updated_at,
                ak.expired_at,
                ak.deleted_at,
                ak.username,
                ak.email,
                COALESCE(
                    (SELECT duration_seconds FROM rate_limit_intervals
                     WHERE id = ak.rate_limit_interval_id),
                    86400
                ) AS window_seconds
            FROM authentication_keys ak
            WHERE ak.key = $1 AND ak.device_id = $2
            "#,
        )
        .bind(key.as_str())
        .bind(device.as_str())
        .fetch_optional(&self.pool)
        .await
        .map_err(|e| RepositoryError::Backend(e.to_string()))?;

        Ok(row.and_then(|r| r.into_aggregate().ok()))
    }

    async fn consume_quota_for_version(
        &self,
        key: &AuthKey,
        device: &DeviceId,
        usage: RateLimitUsage,
        now: DateTime<Utc>,
        version: Option<AuthVersion>,
    ) -> Result<ConsumeOutcome, RepositoryError> {
        let backend = |e: sqlx::Error| RepositoryError::Backend(e.to_string());
        let mut tx = self.pool.begin().await.map_err(backend)?;
        let row = sqlx::query_as::<_, IssuedKeyRow>(
            r#"
            SELECT ak.id, ak.key, ak.device_id, ak.subscription,
                   ak.rate_limit_daily, ak.rate_limit_remaining,
                   ak.rate_limit_updated_at, ak.expired_at, ak.deleted_at,
                   ak.username, ak.email,
                   COALESCE((SELECT duration_seconds FROM rate_limit_intervals
                             WHERE id = ak.rate_limit_interval_id), 86400) AS window_seconds
            FROM authentication_keys ak
            WHERE ak.key = $1 AND ak.device_id = $2
            FOR UPDATE OF ak
            "#,
        )
        .bind(key.as_str())
        .bind(device.as_str())
        .fetch_optional(&mut *tx)
        .await
        .map_err(backend)?;

        let Some(row) = row else {
            tx.commit().await.map_err(backend)?;
            return Ok(ConsumeOutcome::Denied {
                reason: DenialReason::UnknownKey,
            });
        };
        let mut current = row.into_aggregate().map_err(domain_to_backend)?;

        // Read the clock after acquiring the lock: time spent waiting for
        // another writer must not let a now-expired key authorize. The
        // supplied time may advance tests/callers, but never move DB time back.
        let database_now: DateTime<Utc> = sqlx::query_scalar("SELECT clock_timestamp()")
            .fetch_one(&mut *tx)
            .await
            .map_err(backend)?;
        let decision = current.authorize(usage, now.max(database_now));
        match decision {
            AuthDecision::Denied { reason } => {
                tx.commit().await.map_err(backend)?;
                Ok(ConsumeOutcome::Denied { reason })
            }
            AuthDecision::Allowed {
                remaining,
                updated_at,
            } => {
                save_quota(&mut tx, current.id.value(), remaining, updated_at, version)
                    .await
                    .map_err(backend)?;
                current.rate_limit.remaining = remaining;
                current.rate_limit.last_updated_at = Some(updated_at);
                tx.commit().await.map_err(backend)?;
                Ok(ConsumeOutcome::Allowed {
                    key: Box::new(current),
                    remaining,
                    updated_at,
                })
            }
        }
    }

    async fn claim_unclaimed_key(
        &self,
        key: &AuthKey,
        device: &DeviceId,
    ) -> Result<Option<IssuedKey>, RepositoryError> {
        let backend = |e: sqlx::Error| RepositoryError::Backend(e.to_string());

        // Serialize first binding with v3 enrollment and admin lifecycle
        // writes. Initial legacy adoption preserves the installation keys;
        // a later device reassignment still retires the v3 installation.
        let mut tx = self.pool.begin().await.map_err(backend)?;
        let unclaimed: Option<i32> = sqlx::query_scalar(
            "SELECT id FROM authentication_keys WHERE key = $1 AND device_id = '-' FOR UPDATE",
        )
        .bind(key.as_str())
        .fetch_optional(&mut *tx)
        .await
        .map_err(backend)?;
        if let Some(id) = unclaimed {
            sqlx::query(
                "SELECT set_config('koentji.security_operation', 'legacy_initial_claim', true)",
            )
            .execute(&mut *tx)
            .await
            .map_err(backend)?;
            sqlx::query(
                "UPDATE authentication_keys
                 SET device_id = $2, updated_by = 'license-claim', updated_at = NOW()
                 WHERE id = $1",
            )
            .bind(id)
            .bind(device.as_str())
            .execute(&mut *tx)
            .await
            .map_err(backend)?;
        }
        tx.commit().await.map_err(backend)?;
        // A losing same-device retry resolves the winner's binding.
        // The use case always authorizes again before returning success.
        self.find(key, device).await
    }

    async fn issue_key(&self, command: IssueKeyCommand) -> Result<IssuedKey, RepositoryError> {
        let backend = |e: sqlx::Error| RepositoryError::Backend(e.to_string());

        let subscription_name = command
            .subscription
            .as_ref()
            .map(|s| s.as_str().to_string());
        let daily = command.rate_limit_daily.value();

        let (id,): (i32,) = sqlx::query_as(
            r#"INSERT INTO authentication_keys
                (key, device_id, subscription, subscription_type_id, rate_limit_daily,
                 rate_limit_remaining, rate_limit_interval_id, username, email,
                 expired_at, created_by)
               VALUES ($1, $2, $3, $4, $5, $5, $6, $7, $8, $9, $10)
               RETURNING id"#,
        )
        .bind(command.key.as_str())
        .bind(command.device.as_str())
        .bind(&subscription_name)
        .bind(command.subscription_type_id)
        .bind(daily)
        .bind(command.rate_limit_interval_id)
        .bind(&command.username)
        .bind(&command.email)
        .bind(command.expired_at)
        .bind(&command.issued_by)
        .fetch_one(&self.pool)
        .await
        .map_err(backend)?;

        log::info!("Key issued: id={}, issued_by={}", id, command.issued_by);

        self.find(&command.key, &command.device)
            .await
            .and_then(|o| {
                o.ok_or_else(|| {
                    RepositoryError::Backend(format!("inserted key id={} vanished", id))
                })
            })
    }

    async fn reassign_device(
        &self,
        id: IssuedKeyId,
        new_device: &DeviceId,
        updated_by: &str,
    ) -> Result<Option<DeviceReassignment>, RepositoryError> {
        let backend = |e: sqlx::Error| RepositoryError::Backend(e.to_string());

        // CTE snapshots the previous `device_id` in the same statement
        // so the UPDATE and the cache-eviction path see a consistent
        // pair — no second round-trip, no race.
        let row: Option<(String, String, String)> = sqlx::query_as(
            r#"WITH previous AS (
                   SELECT id, device_id AS previous_device
                   FROM authentication_keys
                   WHERE id = $1
               )
               UPDATE authentication_keys ak
               SET device_id = $2,
                   updated_by = $3,
                   updated_at = NOW()
               FROM previous p
               WHERE ak.id = p.id
               RETURNING ak.key, p.previous_device, ak.device_id"#,
        )
        .bind(id.value())
        .bind(new_device.as_str())
        .bind(updated_by)
        .fetch_optional(&self.pool)
        .await
        .map_err(backend)?;

        match row {
            Some((raw_key, raw_prev, raw_curr)) => {
                let key = AuthKey::parse(raw_key).map_err(domain_to_backend)?;
                let previous_device = DeviceId::parse(raw_prev).map_err(domain_to_backend)?;
                let current_device = DeviceId::parse(raw_curr).map_err(domain_to_backend)?;
                log::info!(
                    "DeviceReassigned: id={}, updated_by={}",
                    id.value(),
                    updated_by
                );
                Ok(Some(DeviceReassignment {
                    key,
                    previous_device,
                    current_device,
                }))
            }
            None => Ok(None),
        }
    }

    async fn reset_rate_limit(
        &self,
        id: IssuedKeyId,
        now: DateTime<Utc>,
        updated_by: &str,
    ) -> Result<Option<(AuthKey, DeviceId)>, RepositoryError> {
        let backend = |e: sqlx::Error| RepositoryError::Backend(e.to_string());

        let mut tx = self.pool.begin().await.map_err(backend)?;
        sqlx::query("SELECT set_config('koentji.security_operation', 'rate_limit_reset', true)")
            .execute(&mut *tx)
            .await
            .map_err(backend)?;

        let row: Option<(String, String)> = sqlx::query_as(
            r#"UPDATE authentication_keys
               SET rate_limit_remaining = rate_limit_daily,
                   rate_limit_updated_at = $2,
                   updated_by = $3,
                   updated_at = NOW()
               WHERE id = $1
               RETURNING key, device_id"#,
        )
        .bind(id.value())
        .bind(now)
        .bind(updated_by)
        .fetch_optional(&mut *tx)
        .await
        .map_err(backend)?;

        tx.commit().await.map_err(backend)?;
        match row {
            Some((raw_key, raw_device)) => {
                let key = AuthKey::parse(raw_key).map_err(domain_to_backend)?;
                let device = DeviceId::parse(raw_device).map_err(domain_to_backend)?;
                log::info!(
                    "RateLimitReset: id={}, updated_by={}",
                    id.value(),
                    updated_by
                );
                Ok(Some((key, device)))
            }
            None => Ok(None),
        }
    }

    async fn extend_expiration(
        &self,
        id: IssuedKeyId,
        new_expiry: Option<DateTime<Utc>>,
        updated_by: &str,
    ) -> Result<Option<(AuthKey, DeviceId)>, RepositoryError> {
        let backend = |e: sqlx::Error| RepositoryError::Backend(e.to_string());

        let row: Option<(String, String)> = sqlx::query_as(
            r#"UPDATE authentication_keys
               SET expired_at = $2,
                   updated_by = $3,
                   updated_at = NOW()
               WHERE id = $1
               RETURNING key, device_id"#,
        )
        .bind(id.value())
        .bind(new_expiry)
        .bind(updated_by)
        .fetch_optional(&self.pool)
        .await
        .map_err(backend)?;

        match row {
            Some((raw_key, raw_device)) => {
                let key = AuthKey::parse(raw_key).map_err(domain_to_backend)?;
                let device = DeviceId::parse(raw_device).map_err(domain_to_backend)?;
                log::info!(
                    "KeyExpirationExtended: id={}, new_expiry={:?}, updated_by={}",
                    id.value(),
                    new_expiry,
                    updated_by
                );
                Ok(Some((key, device)))
            }
            None => Ok(None),
        }
    }

    async fn revoke_key(
        &self,
        id: IssuedKeyId,
        revoked_by: &str,
    ) -> Result<Option<(AuthKey, DeviceId)>, RepositoryError> {
        let backend = |e: sqlx::Error| RepositoryError::Backend(e.to_string());

        // Soft-delete — idempotent: if deleted_at is already set we
        // still return the row so the caller can re-invalidate its
        // cache entry. COALESCE keeps the original revocation time.
        let row: Option<(String, String)> = sqlx::query_as(
            r#"UPDATE authentication_keys
               SET deleted_at = COALESCE(deleted_at, NOW()),
                   deleted_by = COALESCE(deleted_by, $2),
                   updated_at = NOW()
               WHERE id = $1
               RETURNING key, device_id"#,
        )
        .bind(id.value())
        .bind(revoked_by)
        .fetch_optional(&self.pool)
        .await
        .map_err(backend)?;

        match row {
            Some((raw_key, raw_device)) => {
                let key = AuthKey::parse(raw_key).map_err(domain_to_backend)?;
                let device = DeviceId::parse(raw_device).map_err(domain_to_backend)?;
                log::info!("KeyRevoked: id={}, revoked_by={}", id.value(), revoked_by);
                Ok(Some((key, device)))
            }
            None => Ok(None),
        }
    }

    async fn unrevoke_key(
        &self,
        id: IssuedKeyId,
        unrevoked_by: &str,
    ) -> Result<Option<(AuthKey, DeviceId)>, RepositoryError> {
        let backend = |e: sqlx::Error| RepositoryError::Backend(e.to_string());

        // Clear the soft-delete — idempotent: an already-active row
        // still returns so the caller can re-invalidate its cache.
        // `deleted_by` is nulled too; the revoke provenance lives on in
        // `audit_log`. `updated_by` records who lifted the revocation.
        let row: Option<(String, String)> = sqlx::query_as(
            r#"UPDATE authentication_keys
               SET deleted_at = NULL,
                   deleted_by = NULL,
                   updated_by = $2,
                   updated_at = NOW()
               WHERE id = $1
               RETURNING key, device_id"#,
        )
        .bind(id.value())
        .bind(unrevoked_by)
        .fetch_optional(&self.pool)
        .await
        .map_err(backend)?;

        match row {
            Some((raw_key, raw_device)) => {
                let key = AuthKey::parse(raw_key).map_err(domain_to_backend)?;
                let device = DeviceId::parse(raw_device).map_err(domain_to_backend)?;
                log::info!(
                    "KeyUnrevoked: id={}, unrevoked_by={}",
                    id.value(),
                    unrevoked_by
                );
                Ok(Some((key, device)))
            }
            None => Ok(None),
        }
    }
}

fn domain_to_backend(e: DomainError) -> RepositoryError {
    RepositoryError::Backend(format!("stored row failed value-object parse: {:?}", e))
}

/// Persist the decision in the caller's transaction under the existing key lock.
pub(crate) async fn save_quota(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    id: i32,
    remaining: RateLimitAmount,
    updated_at: DateTime<Utc>,
    version: Option<AuthVersion>,
) -> Result<(), sqlx::Error> {
    // Route-less quota consumers also run during migration rehearsals on old schemas.
    let query = match version {
        Some(version) => sqlx::query(
            "UPDATE authentication_keys
             SET last_auth_version = $1, rate_limit_remaining = $3, rate_limit_updated_at = $4
             WHERE id = $2",
        )
        .bind(version as i16),
        None => sqlx::query(
            "UPDATE authentication_keys
             SET rate_limit_remaining = $2, rate_limit_updated_at = $3
             WHERE id = $1",
        ),
    };
    query
        .bind(id)
        .bind(remaining.value())
        .bind(updated_at)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

/// Wire row — the raw columns we pull back before re-assembling the
/// domain aggregate. Keeping this private so the `#[derive(FromRow)]`
/// never leaks onto an `IssuedKey`.
#[derive(sqlx::FromRow)]
struct IssuedKeyRow {
    id: i32,
    key: String,
    device_id: String,
    subscription: Option<String>,
    #[sqlx(flatten)]
    quota: QuotaRow,
    expired_at: Option<DateTime<Utc>>,
    deleted_at: Option<DateTime<Utc>>,
    username: Option<String>,
    email: Option<String>,
}

#[derive(sqlx::FromRow)]
pub(crate) struct QuotaRow {
    rate_limit_daily: f64,
    rate_limit_remaining: f64,
    rate_limit_updated_at: Option<DateTime<Utc>>,
    window_seconds: i64,
}

impl QuotaRow {
    pub(crate) fn into_ledger(self) -> Result<RateLimitLedger, DomainError> {
        Ok(RateLimitLedger {
            daily: RateLimitAmount::new(self.rate_limit_daily)?,
            remaining: RateLimitAmount::new(self.rate_limit_remaining)?,
            window: RateLimitWindow::from_seconds(self.window_seconds)?,
            last_updated_at: self.rate_limit_updated_at,
        })
    }
}

impl IssuedKeyRow {
    fn into_aggregate(self) -> Result<IssuedKey, crate::domain::errors::DomainError> {
        let key = AuthKey::parse(self.key)?;
        let device_id = DeviceId::parse(self.device_id)?;
        let subscription = match self.subscription {
            Some(s) => Some(SubscriptionName::parse(s)?),
            None => None,
        };
        let is_free_trial = subscription
            .as_ref()
            .is_some_and(|s| s.as_str().eq_ignore_ascii_case("free"));

        Ok(IssuedKey {
            id: IssuedKeyId::new(self.id),
            key,
            device_id,
            subscription,
            rate_limit: self.quota.into_ledger()?,
            expired_at: self.expired_at,
            revoked_at: self.deleted_at,
            is_free_trial,
            username: self.username,
            email: self.email,
        })
    }
}
