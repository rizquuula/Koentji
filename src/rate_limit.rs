//! Compatibility wrapper for callers using the original two-outcome quota
//! API. All authorization and consumption use the authoritative repository
//! transaction; HTTP handlers use its richer typed denials directly.

use chrono::{DateTime, Utc};
use sqlx::PgPool;

use crate::domain::authentication::{
    AuthKey, ConsumeOutcome, DeviceId, IssuedKeyRepository, RateLimitUsage,
};
use crate::infrastructure::postgres::PostgresIssuedKeyRepository;

#[derive(Debug, Clone)]
pub enum ConsumeResult {
    Allowed {
        remaining: f64,
        updated_at: DateTime<Utc>,
    },
    /// Kept for compatibility: this helper maps all denials to one outcome.
    /// It never consumes quota for unknown, migrated, revoked or expired keys.
    RateLimitExceeded,
}

pub async fn consume_rate_limit(
    pool: &PgPool,
    key: &str,
    device_id: &str,
    usage: f64,
    now: DateTime<Utc>,
) -> Result<ConsumeResult, sqlx::Error> {
    let (Ok(key), Ok(device), Ok(usage)) = (
        AuthKey::parse(key),
        DeviceId::parse(device_id),
        RateLimitUsage::new(usage),
    ) else {
        return Ok(ConsumeResult::RateLimitExceeded);
    };
    match PostgresIssuedKeyRepository::new(pool.clone())
        .consume_quota(&key, &device, usage, now)
        .await
        .map_err(|error| sqlx::Error::Protocol(error.to_string()))?
    {
        ConsumeOutcome::Allowed {
            remaining,
            updated_at,
            ..
        } => Ok(ConsumeResult::Allowed {
            remaining: remaining.value(),
            updated_at,
        }),
        ConsumeOutcome::Denied { .. } => Ok(ConsumeResult::RateLimitExceeded),
    }
}
