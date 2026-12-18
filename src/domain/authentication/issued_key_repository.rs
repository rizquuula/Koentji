//! The persistence port for the `IssuedKey` aggregate.
//!
//! The trait lives in the domain because the domain owns the contract
//! ("this is what the application expects a store to provide"). The
//! Postgres implementation lives under `infrastructure::postgres` and
//! is wired at startup.
//!
//! Keeping the port async-first lets us hand the adapter to spawned
//! workers without runtime gymnastics. `async-trait` is behind the
//! `ssr` feature flag so the WASM build does not pull it in.
//!
//! What the port exposes, deliberately narrow:
//!
//! - [`IssuedKeyRepository::find`] — snapshot read of
//!   `(AuthKey, DeviceId)`; returns `None` when nothing exists so the
//!   use case can route into the unclaimed-key branch or return
//!   `DenialReason::UnknownKey`.
//! - [`IssuedKeyRepository::consume_quota`] — authoritative authorization
//!   and quota consumption in one transaction. The store must lock and
//!   validate current revocation, expiry, binding, and quota state before
//!   returning a success. Cached snapshots cannot make this decision.

use chrono::{DateTime, Utc};

use super::auth_decision::DenialReason;
use super::auth_key::AuthKey;
use super::device_id::DeviceId;
use super::issued_key::IssuedKey;
use super::rate_limit::RateLimitAmount;
#[cfg(feature = "ssr")]
use super::rate_limit::RateLimitUsage;
use super::subscription_name::SubscriptionName;

/// The endpoint that granted access, recorded with the successful decision.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i16)]
pub enum AuthVersion {
    V1 = 1,
    V2 = 2,
    V3 = 3,
}

/// Command describing an admin-initiated `IssueKey`. The use case
/// constructs this from the HTTP request, the repository materialises
/// it as a persisted aggregate.
#[derive(Debug, Clone)]
pub struct IssueKeyCommand {
    pub key: AuthKey,
    pub device: DeviceId,
    pub subscription: Option<SubscriptionName>,
    pub subscription_type_id: Option<i32>,
    pub rate_limit_daily: RateLimitAmount,
    pub rate_limit_interval_id: Option<i32>,
    pub username: Option<String>,
    pub email: Option<String>,
    pub expired_at: Option<DateTime<Utc>>,
    pub issued_by: String,
}

/// Authoritative result of a locked authorization and quota consume.
/// The returned aggregate is read and updated within the same transaction;
/// callers must not combine it with an earlier cached snapshot.
#[derive(Debug, Clone, PartialEq)]
pub enum ConsumeOutcome {
    Allowed {
        key: Box<IssuedKey>,
        remaining: RateLimitAmount,
        updated_at: DateTime<Utc>,
    },
    Denied {
        reason: DenialReason,
    },
}

/// Repository errors the domain cares about. We do not leak SQLx
/// directly; the Postgres adapter collapses its errors into this
/// small enum so the application layer can pattern-match without
/// depending on `sqlx`.
#[derive(Debug)]
pub enum RepositoryError {
    /// Any transport / driver / constraint failure. The display string
    /// is the diagnostic; it never ends up in a client response.
    Backend(String),
}

impl std::fmt::Display for RepositoryError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RepositoryError::Backend(msg) => write!(f, "repository backend error: {}", msg),
        }
    }
}

impl std::error::Error for RepositoryError {}

#[cfg(feature = "ssr")]
#[async_trait::async_trait]
pub trait IssuedKeyRepository: Send + Sync {
    async fn find(
        &self,
        key: &AuthKey,
        device: &DeviceId,
    ) -> Result<Option<IssuedKey>, RepositoryError>;

    async fn consume_quota(
        &self,
        key: &AuthKey,
        device: &DeviceId,
        usage: RateLimitUsage,
        now: DateTime<Utc>,
    ) -> Result<ConsumeOutcome, RepositoryError> {
        self.consume_quota_for_version(key, device, usage, now, None)
            .await
    }

    async fn consume_quota_for_version(
        &self,
        key: &AuthKey,
        device: &DeviceId,
        usage: RateLimitUsage,
        now: DateTime<Utc>,
        version: Option<AuthVersion>,
    ) -> Result<ConsumeOutcome, RepositoryError>;

    /// First-call binding for an admin-issued key that is still
    /// waiting for its device: if a row exists with this `key` and the
    /// unclaimed-device sentinel (`"-"`), rebind its `device_id` to
    /// `device` and return the resulting aggregate.
    ///
    /// This never creates a key. Keys are admin-issued only; an
    /// unknown `(key, device)` pair with no unclaimed row behind it
    /// returns `Ok(None)`, which the use case treats as
    /// `DenialReason::UnknownKey`.
    async fn claim_unclaimed_key(
        &self,
        key: &AuthKey,
        device: &DeviceId,
    ) -> Result<Option<IssuedKey>, RepositoryError>;

    /// Admin command — persist a brand-new issued key and return the
    /// resulting aggregate. `(key, device)` must be unique; a unique-
    /// constraint violation surfaces as [`RepositoryError::Backend`].
    async fn issue_key(&self, command: IssueKeyCommand) -> Result<IssuedKey, RepositoryError>;

    /// Admin command — mark the row at `id` as revoked (soft-delete).
    ///
    /// Idempotent: a second call with the same id is a no-op and still
    /// returns `Ok(Some(_))` so the use case can repeat the cache
    /// invalidation. Returns `Ok(None)` when no row with `id` exists.
    /// The `(AuthKey, DeviceId)` in the return tuple lets the use case
    /// evict the cache entry without a second DB round-trip.
    async fn revoke_key(
        &self,
        id: super::issued_key::IssuedKeyId,
        revoked_by: &str,
    ) -> Result<Option<(AuthKey, DeviceId)>, RepositoryError>;

    /// Admin command — clear the revocation on the row at `id`,
    /// restoring the key to authorizable state.
    ///
    /// Idempotent: a second call (or a call on an already-active key)
    /// is a no-op and still returns `Ok(Some(_))` so the use case can
    /// re-invalidate its cache entry. Returns `Ok(None)` when no row
    /// with `id` exists. The `(AuthKey, DeviceId)` in the return tuple
    /// lets the use case evict the cache entry without a second DB
    /// round-trip.
    async fn unrevoke_key(
        &self,
        id: super::issued_key::IssuedKeyId,
        unrevoked_by: &str,
    ) -> Result<Option<(AuthKey, DeviceId)>, RepositoryError>;

    /// Admin command — move `id`'s device from its current value to
    /// `new_device`. Returns both the previous and the current device
    /// so the use case can evict the *old* `(key, previous_device)`
    /// cache entry (the new one isn't populated until the next auth).
    async fn reassign_device(
        &self,
        id: super::issued_key::IssuedKeyId,
        new_device: &DeviceId,
        updated_by: &str,
    ) -> Result<Option<DeviceReassignment>, RepositoryError>;

    /// Admin command — restore the full daily quota and stamp the
    /// window's `rate_limit_updated_at`.
    async fn reset_rate_limit(
        &self,
        id: super::issued_key::IssuedKeyId,
        now: DateTime<Utc>,
        updated_by: &str,
    ) -> Result<Option<(AuthKey, DeviceId)>, RepositoryError>;

    /// Admin command — set `expired_at` to `new_expiry` (or clear it
    /// with `None`). `updated_by` is stamped for the audit trail.
    async fn extend_expiration(
        &self,
        id: super::issued_key::IssuedKeyId,
        new_expiry: Option<DateTime<Utc>>,
        updated_by: &str,
    ) -> Result<Option<(AuthKey, DeviceId)>, RepositoryError>;
}

/// Outcome of a successful `reassign_device`. The previous device is
/// what the cache is keyed on *before* the move; the current device is
/// what the aggregate now holds. The use case invalidates both, because
/// concurrent reads might still be racing with either key.
#[derive(Debug, Clone)]
pub struct DeviceReassignment {
    pub key: AuthKey,
    pub previous_device: DeviceId,
    pub current_device: DeviceId,
}
