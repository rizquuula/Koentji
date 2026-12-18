//! Authoritative `/v1/auth` authorization.
//!
//! Every decision comes from the primary database transaction, including
//! denials and the success envelope. Process-local caches cannot authorize,
//! deny, or overwrite current policy. An unknown pair may claim an
//! admin-issued unclaimed key; authorization is repeated after binding.

use std::sync::Arc;

use chrono::{DateTime, Utc};

use crate::domain::authentication::{
    AuthCachePort, AuthKey, AuthVersion, ConsumeOutcome, DenialReason, DeviceId, IssuedKey,
    IssuedKeyRepository, RateLimitAmount, RateLimitUsage,
};

/// The terminal outcome translated into the legacy HTTP envelope.
#[derive(Debug, Clone)]
pub enum AuthOutcome {
    Success {
        key: IssuedKey,
        remaining: RateLimitAmount,
    },
    Denied {
        reason: DenialReason,
    },
    BackendError,
}

pub struct AuthenticateApiKey {
    repo: Arc<dyn IssuedKeyRepository>,
    cache: Arc<dyn AuthCachePort>,
}

impl AuthenticateApiKey {
    pub fn new(repo: Arc<dyn IssuedKeyRepository>, cache: Arc<dyn AuthCachePort>) -> Self {
        Self { repo, cache }
    }

    pub async fn execute(
        &self,
        key: AuthKey,
        device: DeviceId,
        usage: RateLimitUsage,
        now: DateTime<Utc>,
    ) -> AuthOutcome {
        self.execute_for_version(key, device, usage, now, None)
            .await
    }

    pub async fn execute_for_version(
        &self,
        key: AuthKey,
        device: DeviceId,
        usage: RateLimitUsage,
        now: DateTime<Utc>,
        version: Option<AuthVersion>,
    ) -> AuthOutcome {
        let consume = || {
            self.repo
                .consume_quota_for_version(&key, &device, usage, now, version)
        };
        let mut outcome = consume().await;
        if matches!(
            outcome,
            Ok(ConsumeOutcome::Denied {
                reason: DenialReason::UnknownKey
            })
        ) {
            match self.repo.claim_unclaimed_key(&key, &device).await {
                Ok(Some(_)) => {
                    // Binding is not authorization: revocation, expiry or
                    // reassignment may have committed since the claim.
                    outcome = consume().await;
                }
                Ok(None) => {}
                Err(error) => {
                    tracing::error!(error = %error, "claim_unclaimed_key failed");
                    return AuthOutcome::BackendError;
                }
            }
        }

        match outcome {
            Ok(ConsumeOutcome::Allowed { key, remaining, .. }) => {
                // Do not repopulate a snapshot after a concurrent admin
                // invalidation. The response carries the locked DB state.
                AuthOutcome::Success {
                    key: *key,
                    remaining,
                }
            }
            Ok(ConsumeOutcome::Denied { reason }) => {
                self.cache.invalidate(&key, &device).await;
                AuthOutcome::Denied { reason }
            }
            Err(error) => {
                tracing::error!(error = %error, "consume_quota failed");
                AuthOutcome::BackendError
            }
        }
    }
}
