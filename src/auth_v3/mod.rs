//! Auth v3 server trial. Legacy routes remain independently available.
//! Every authorization effect, immutable response and security event commits
//! under the primary database's license-row lock before the HTTP response.

use std::{fmt, sync::Arc, time::Duration};

use actix_web::{http::StatusCode, web, HttpRequest, HttpResponse, ResponseError};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use chrono::{DateTime, Utc};
use hmac::{Hmac, Mac};
use rand::{rngs::OsRng, RngCore};
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::{PgPool, Postgres, Transaction};

use crate::domain::authentication::{AuthVersion, RateLimitUsage};
use crate::infrastructure::crypto::{self, CryptoError, MAX_ENVELOPE_BYTES};
use crate::infrastructure::postgres::issued_key_repository::{save_quota, QuotaRow};

/// Only an offline root-signed manifest may use this scope.
pub(crate) const ALL_PRODUCTS: &str = "*";

pub(crate) fn valid_product(product: &str) -> bool {
    let bytes = product.as_bytes();
    bytes.len() <= 64
        && bytes.first().is_some_and(u8::is_ascii_alphanumeric)
        && bytes
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(b))
}

fn product_allowed(scope: &str, product: &str) -> bool {
    valid_product(product) && (scope == ALL_PRODUCTS || scope == product)
}

pub const REQUEST_ENVELOPE_TYPE: &str = "koentji-v3-request+jwe";
pub const RESPONSE_ENVELOPE_TYPE: &str = "koentji-v3-response+jwe";
pub const MANIFEST_TYPE: &str = "koentji-v3-manifest+jws";
pub const CHALLENGE_TYPE: &str = "koentji-v3-challenge+jws";
pub const ACTIVATION_TYPE: &str = "koentji-v3-activate+jws";
pub const AUTH_TYPE: &str = "koentji-v3-auth+jws";
pub const LEASE_TYPE: &str = "koentji-v3-lease+jws";
pub const ENROLLMENT_TYPE: &str = "koentji-v3-enrollment+jws";
pub const RECEIPT_TYPE: &str = "koentji-v3-receipt+jws";
pub const DENIAL_TYPE: &str = "koentji-v3-denial+jws";
const PROVIDER_TIMEOUT: Duration = Duration::from_secs(2);
const MAX_RETAINED_CHALLENGES: i64 = 10_000;

#[derive(Debug, Clone, Copy)]
pub struct ProviderError;
impl fmt::Display for ProviderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Key provider unavailable.")
    }
}
impl std::error::Error for ProviderError {}

/// Providers must enforce their trusted manifest's algorithms, key IDs and
/// active periods. The offline root private key never belongs in this trait.
#[async_trait::async_trait]
pub trait V3KeyProvider: Send + Sync {
    fn manifest(&self) -> String;
    /// The exact product field from the verified manifest.
    fn product_scope(&self) -> &str;
    fn encryption_kid(&self) -> String;
    async fn decrypt_request(&self, envelope: &str) -> Result<String, ProviderError>;
    async fn sign(&self, typ: &str, claims: &Value) -> Result<String, ProviderError>;
    /// Sign with the server signing identity, then encrypt that JWS to the
    /// registered recipient using RESPONSE_ENVELOPE_TYPE and recipient_kid.
    async fn seal(
        &self,
        typ: &str,
        claims: &Value,
        recipient: &Value,
        recipient_kid: &str,
    ) -> Result<String, ProviderError>;
}

/// Immutable identity of an already verified provider configuration. This is
/// not a root verifier: a provider constructs it only after validating its
/// trusted manifest and matching online key identities. The commitment binds
/// a random 256-bit pepper without storing that pepper in PostgreSQL.
#[derive(Clone)]
pub struct V3RuntimeBinding {
    manifest_epoch: i64,
    manifest_token: String,
    manifest_hash: Vec<u8>,
    root_thumbprint: String,
    valid_from: i64,
    valid_until: i64,
    pepper_version: String,
    pepper_commitment: Vec<u8>,
}

#[derive(sqlx::FromRow)]
struct RuntimeRegistry {
    epoch: i64,
    manifest_hash: Vec<u8>,
    root_thumbprint: String,
    pepper_version: Option<String>,
    pepper_commitment: Option<Vec<u8>>,
    issuance_enabled: bool,
}

const RUNTIME_REGISTRY: &str =
    "SELECT epoch,manifest_hash,root_thumbprint,pepper_version,pepper_commitment,issuance_enabled
    FROM auth_v3_manifest_epoch WHERE singleton=true";

fn pepper_commitment(pepper: &[u8; 32], version: &str) -> Vec<u8> {
    let mut digest = Sha256::new();
    digest.update(b"koentji-auth-v3-pepper-identity\0");
    digest.update(version.as_bytes());
    digest.update([0]);
    digest.update(pepper);
    digest.finalize().to_vec()
}

impl V3RuntimeBinding {
    pub(crate) fn new(
        manifest_epoch: i64,
        manifest_token: String,
        root_thumbprint: String,
        validity: std::ops::Range<i64>,
        pepper: &[u8; 32],
        pepper_version: String,
    ) -> Result<Self, V3Error> {
        if manifest_epoch < 1
            || validity.end <= validity.start
            || pepper.iter().all(|byte| *byte == 0)
            || pepper_version.is_empty()
            || pepper_version.len() > 64
            || !pepper_version
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"_-".contains(&byte))
        {
            return Err(V3Error::Invalid);
        }
        Ok(Self {
            manifest_epoch,
            manifest_hash: Sha256::digest(manifest_token.as_bytes()).to_vec(),
            manifest_token,
            root_thumbprint,
            valid_from: validity.start,
            valid_until: validity.end,
            pepper_commitment: pepper_commitment(pepper, &pepper_version),
            pepper_version,
        })
    }

    /// Promote a validated snapshot atomically. Initial adoption is allowed
    /// only before v3 objects exist. A bound pepper cannot rotate, and a
    /// persistent operator fence is never reopened by an ordinary restart.
    pub async fn promote(&self, pool: &PgPool) -> Result<(), V3Error> {
        let mut tx = pool.begin().await?;
        transaction_limits(&mut tx).await?;
        // The dedicated v3 service does not run migrations. Never promote
        // a snapshot or advertise readiness before both required columns exist.
        sqlx::query("SELECT i.product, k.last_auth_version FROM auth_v3_installations i CROSS JOIN authentication_keys k LIMIT 0")
            .execute(&mut *tx)
            .await?;
        // Serialize the initially absent singleton as well as later updates.
        sqlx::query("SELECT pg_advisory_xact_lock(76331004)")
            .execute(&mut *tx)
            .await?;
        let current =
            sqlx::query_as::<_, RuntimeRegistry>(&format!("{RUNTIME_REGISTRY} FOR UPDATE"))
                .fetch_optional(&mut *tx)
                .await?;
        if let Some(current) = &current {
            if current.root_thumbprint != self.root_thumbprint
                || current.epoch > self.manifest_epoch
                || (current.epoch == self.manifest_epoch
                    && current.manifest_hash != self.manifest_hash)
            {
                return Err(V3Error::Unavailable);
            }
            match (&current.pepper_version, &current.pepper_commitment) {
                (Some(version), Some(commitment))
                    if version == &self.pepper_version
                        && commitment == &self.pepper_commitment
                        && current.issuance_enabled => {}
                (None, None) => self.require_empty_v3_state(&mut tx).await?,
                _ => return Err(V3Error::Unavailable),
            }
        } else {
            self.require_empty_v3_state(&mut tx).await?;
        }
        let now = database_now(&mut tx).await?.timestamp();
        if now < self.valid_from || now >= self.valid_until {
            return Err(V3Error::Unavailable);
        }
        sqlx::query("INSERT INTO auth_v3_manifest_epoch(singleton,epoch,manifest_hash,root_thumbprint,pepper_version,pepper_commitment,issuance_enabled)
            VALUES(true,$1,$2,$3,$4,$5,true)
            ON CONFLICT(singleton) DO UPDATE SET epoch=EXCLUDED.epoch,manifest_hash=EXCLUDED.manifest_hash,
                pepper_version=EXCLUDED.pepper_version,pepper_commitment=EXCLUDED.pepper_commitment,issuance_enabled=true")
            .bind(self.manifest_epoch).bind(&self.manifest_hash).bind(&self.root_thumbprint)
            .bind(&self.pepper_version).bind(&self.pepper_commitment)
            .execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(())
    }

    async fn require_empty_v3_state(
        &self,
        tx: &mut Transaction<'_, Postgres>,
    ) -> Result<(), V3Error> {
        // This is only an initial-adoption guard, not a way to retrofit the
        // runtime protocol onto old binaries. Initial rollout keeps v3 off.
        sqlx::query("LOCK TABLE auth_v3_license_state, auth_v3_installations, auth_v3_results, auth_v3_challenges IN SHARE MODE")
            .execute(&mut **tx).await?;
        let occupied: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM auth_v3_license_state)
            OR EXISTS(SELECT 1 FROM auth_v3_installations) OR EXISTS(SELECT 1 FROM auth_v3_results)
            OR EXISTS(SELECT 1 FROM auth_v3_challenges)",
        )
        .fetch_one(&mut **tx)
        .await?;
        if occupied {
            return Err(V3Error::Unavailable);
        }
        Ok(())
    }

    async fn check(&self, tx: &mut Transaction<'_, Postgres>) -> Result<(), V3Error> {
        // FOR SHARE conflicts with non-key UPDATEs. FOR KEY SHARE would allow
        // a manifest promotion to race an in-flight authorization commit.
        let current =
            sqlx::query_as::<_, RuntimeRegistry>(&format!("{RUNTIME_REGISTRY} FOR SHARE"))
                .fetch_optional(&mut **tx)
                .await?
                .ok_or(V3Error::Unavailable)?;
        if !current.issuance_enabled
            || current.epoch != self.manifest_epoch
            || current.manifest_hash != self.manifest_hash
            || current.root_thumbprint != self.root_thumbprint
            || current.pepper_version.as_deref() != Some(self.pepper_version.as_str())
            || current.pepper_commitment.as_ref() != Some(&self.pepper_commitment)
        {
            return Err(V3Error::Unavailable);
        }
        let now = database_now(tx).await?.timestamp();
        if now < self.valid_from || now >= self.valid_until {
            return Err(V3Error::Unavailable);
        }
        Ok(())
    }
}

async fn transaction_limits(tx: &mut Transaction<'_, Postgres>) -> Result<(), V3Error> {
    sqlx::query(
        "SELECT set_config('lock_timeout','2s',true), set_config('statement_timeout','5s',true)",
    )
    .execute(&mut **tx)
    .await?;
    Ok(())
}

#[derive(Debug, Clone, Copy)]
pub enum V3Error {
    Invalid,
    Unauthorized,
    Conflict,
    Limited,
    QuotaExceeded,
    Unavailable,
    Backend,
}
impl fmt::Display for V3Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Invalid => "Invalid v3 request.",
            Self::Unauthorized => "Authorization denied.",
            Self::Conflict => "Request conflicts with existing state.",
            Self::Limited => "Request limit exceeded.",
            Self::QuotaExceeded => "License quota exceeded.",
            Self::Unavailable | Self::Backend => "V3 service unavailable.",
        })
    }
}
impl std::error::Error for V3Error {}
impl ResponseError for V3Error {
    fn status_code(&self) -> StatusCode {
        match self {
            Self::Invalid => StatusCode::BAD_REQUEST,
            Self::Unauthorized => StatusCode::UNAUTHORIZED,
            Self::Conflict => StatusCode::CONFLICT,
            Self::Limited | Self::QuotaExceeded => StatusCode::TOO_MANY_REQUESTS,
            Self::Unavailable | Self::Backend => StatusCode::SERVICE_UNAVAILABLE,
        }
    }
    fn error_response(&self) -> HttpResponse {
        HttpResponse::build(self.status_code())
            .insert_header(("Cache-Control", "no-store"))
            .json(json!({"error":self.to_string()}))
    }
}
impl From<sqlx::Error> for V3Error {
    fn from(_: sqlx::Error) -> Self {
        Self::Backend
    }
}
impl From<CryptoError> for V3Error {
    fn from(_: CryptoError) -> Self {
        Self::Invalid
    }
}

pub struct V3Server {
    pool: PgPool,
    provider: Arc<dyn V3KeyProvider>,
    pepper: [u8; 32],
    pepper_version: String,
    runtime_binding: Option<V3RuntimeBinding>,
}
impl V3Server {
    pub fn new(
        pool: PgPool,
        provider: Arc<dyn V3KeyProvider>,
        pepper: [u8; 32],
        pepper_version: String,
    ) -> Result<Self, V3Error> {
        if pepper.iter().all(|b| *b == 0)
            || pepper_version.is_empty()
            || pepper_version.len() > 64
            || !pepper_version
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
        {
            return Err(V3Error::Invalid);
        }
        Ok(Self {
            pool,
            provider,
            pepper,
            pepper_version,
            runtime_binding: None,
        })
    }

    /// Bind a configured service to its immutable trusted snapshot. `new`
    /// remains available for explicit test/service injection; environment
    /// loaders must always use a runtime binding.
    pub fn with_runtime_binding(mut self, binding: V3RuntimeBinding) -> Result<Self, V3Error> {
        if binding.pepper_version != self.pepper_version
            || binding.pepper_commitment != pepper_commitment(&self.pepper, &self.pepper_version)
            || binding.manifest_hash != Sha256::digest(self.provider.manifest().as_bytes()).to_vec()
        {
            return Err(V3Error::Invalid);
        }
        self.runtime_binding = Some(binding);
        Ok(self)
    }

    async fn begin(&self) -> Result<Transaction<'_, Postgres>, V3Error> {
        let mut tx = self.pool.begin().await?;
        transaction_limits(&mut tx).await?;
        if let Some(binding) = &self.runtime_binding {
            // First lock, held through signing, durable effects and commit.
            binding.check(&mut tx).await?;
        }
        Ok(tx)
    }

    async fn manifest(&self) -> Result<String, V3Error> {
        if let Some(binding) = &self.runtime_binding {
            let tx = self.begin().await?;
            let token = binding.manifest_token.clone();
            tx.commit().await?;
            Ok(token)
        } else {
            Ok(self.provider.manifest())
        }
    }
    fn verifier(&self, credential: &str) -> Vec<u8> {
        let mut mac = Hmac::<Sha256>::new_from_slice(&self.pepper).expect("fixed HMAC key length");
        mac.update(credential.as_bytes());
        mac.finalize().into_bytes().to_vec()
    }
    async fn rate_limit(&self, source: &str, kind: &str) -> Result<(), V3Error> {
        let mut tx = self.begin().await?;
        // A constant advisory lock serializes capacity accounting, cleanup
        // and counters across pods; its cardinality is independent of inputs.
        sqlx::query("SELECT pg_advisory_xact_lock(76331001)")
            .execute(&mut *tx)
            .await?;
        let now = whole_seconds(database_now(&mut tx).await?);
        sqlx::query("DELETE FROM auth_v3_limits WHERE starts_at < $1 - interval '2 minutes'")
            .bind(now)
            .execute(&mut *tx)
            .await?;
        let minute = now.timestamp() / 60;
        let source_hash = URL_SAFE_NO_PAD.encode(Sha256::digest(source.as_bytes()));
        let (global_cap, source_cap) = if kind == "challenge" {
            (600, 120)
        } else {
            (6000, 600)
        };
        for (scope, cap) in [
            (format!("{kind}:global:{minute}"), global_cap),
            (format!("{kind}:{source_hash}:{minute}"), source_cap),
        ] {
            let count:i32=sqlx::query_scalar("INSERT INTO auth_v3_limits(scope,starts_at,attempts) VALUES($1,$2,1)
                ON CONFLICT(scope) DO UPDATE SET attempts=auth_v3_limits.attempts+1 RETURNING attempts")
                .bind(scope).bind(now).fetch_one(&mut *tx).await?;
            if count > cap {
                tx.commit().await?;
                return Err(V3Error::Limited);
            }
        }
        tx.commit().await?;
        Ok(())
    }

    /// Authenticated operator integration point. This is not a public route.
    /// Retired identities are retained for signed denials; their floor is
    /// never lowered and recovery cannot reactivate them.
    pub async fn reset_installation(&self, license_id: i32, actor: &str) -> Result<bool, V3Error> {
        if actor.is_empty() || actor.len() > 255 {
            return Err(V3Error::Invalid);
        }
        let mut tx = self.begin().await?;
        let exists: Option<i32> =
            sqlx::query_scalar("SELECT id FROM authentication_keys WHERE id=$1 FOR UPDATE")
                .bind(license_id)
                .fetch_optional(&mut *tx)
                .await?;
        if exists.is_none() {
            return Ok(false);
        }
        let state: Option<LicenseState> =
            sqlx::query_as("SELECT * FROM auth_v3_license_state WHERE license_id=$1 FOR UPDATE")
                .bind(license_id)
                .fetch_optional(&mut *tx)
                .await?;
        let Some(state) = state else {
            return Ok(false);
        };
        sqlx::query("UPDATE auth_v3_installations SET revoked_at=COALESCE(revoked_at,clock_timestamp()) WHERE license_id=$1 AND revoked_at IS NULL")
            .bind(license_id).execute(&mut *tx).await?;
        sqlx::query("UPDATE auth_v3_license_state SET authorization_epoch=authorization_epoch+1 WHERE license_id=$1")
            .bind(license_id).execute(&mut *tx).await?;
        sqlx::query("INSERT INTO security_audit_log(event_type,aggregate_id,actor,actor_source,database_role,payload) VALUES('AuthV3InstallationReset',$1,$2,'operator',current_user,$3)")
            .bind(license_id).bind(actor).bind(json!({"authorization_epoch":state.authorization_epoch+1}))
            .execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(true)
    }

    async fn challenge(&self, source: &str, raw: &[u8]) -> Result<String, V3Error> {
        self.rate_limit(source, "challenge").await?;
        let input: ChallengeInput = serde_json::from_value(crypto::parse_strict_json(raw)?)
            .map_err(|_| V3Error::Invalid)?;
        if input.v != 3
            || !product_allowed(self.provider.product_scope(), &input.product)
            || !valid_operation(&input.operation)
            || !nonce(&input.client_nonce)
        {
            return Err(V3Error::Invalid);
        }
        let mut tx = self.begin().await?;
        sqlx::query("SELECT pg_advisory_xact_lock(76331002)")
            .execute(&mut *tx)
            .await?;
        let now = whole_seconds(database_now(&mut tx).await?);
        sqlx::query("DELETE FROM auth_v3_results WHERE retain_until <= $1")
            .bind(now)
            .execute(&mut *tx)
            .await?;
        sqlx::query(
            "DELETE FROM auth_v3_challenges WHERE expires_at <= $1 - interval '10 minutes'",
        )
        .bind(now)
        .execute(&mut *tx)
        .await?;
        let count: i64 = sqlx::query_scalar("SELECT count(*) FROM auth_v3_challenges")
            .fetch_one(&mut *tx)
            .await?;
        if count >= MAX_RETAINED_CHALLENGES {
            return Err(V3Error::Limited);
        }
        let id = random_id();
        let encryption_kid = self.provider.encryption_kid();
        let expires_at = now + chrono::Duration::seconds(60);
        let claims = json!({"v":3,"iss":"koentji","aud":input.product,"product":input.product,"operation":input.operation,
            "challenge_id":id,"client_nonce":input.client_nonce,"encryption_kid":encryption_kid,"iat":now.timestamp(),"exp":expires_at.timestamp()});
        let signed = tokio::time::timeout(
            PROVIDER_TIMEOUT,
            self.provider.sign(CHALLENGE_TYPE, &claims),
        )
        .await
        .map_err(|_| V3Error::Unavailable)?
        .map_err(|_| V3Error::Unavailable)?;
        sqlx::query("INSERT INTO auth_v3_challenges(id,product,operation,client_nonce,encryption_kid,created_at,expires_at) VALUES($1,$2,$3,$4,$5,$6,$7)")
            .bind(id).bind(&input.product).bind(&input.operation).bind(&input.client_nonce).bind(encryption_kid).bind(now).bind(expires_at)
            .execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(signed)
    }

    async fn operation(
        &self,
        source: &str,
        raw: &[u8],
        path: &str,
    ) -> Result<OperationResponse, V3Error> {
        self.rate_limit(source, "operation").await?;
        if raw.is_empty() || raw.len() > MAX_ENVELOPE_BYTES {
            return Err(V3Error::Invalid);
        }
        let envelope = std::str::from_utf8(raw).map_err(|_| V3Error::Invalid)?;
        let header = crypto::protected_header(envelope, 5)?;
        let encryption_kid = header["kid"].as_str().ok_or(V3Error::Invalid)?.to_owned();
        let inner = tokio::time::timeout(PROVIDER_TIMEOUT, self.provider.decrypt_request(envelope))
            .await
            .map_err(|_| V3Error::Unavailable)?
            .map_err(|_| V3Error::Invalid)?;
        let payload = unverified_payload(&inner)?;
        let request: OperationInput =
            serde_json::from_value(payload.clone()).map_err(|_| V3Error::Invalid)?;
        request.validate(path, self.provider.product_scope())?;
        let hash = Sha256::digest(inner.as_bytes()).to_vec();

        // Only public identities used to select the verification key are read
        // before proof. All authority is reloaded under the license row lock.
        let known_installation = if request.operation == "auth" {
            let id = request.installation_id.as_deref().ok_or(V3Error::Invalid)?;
            Some(
                sqlx::query_as::<_, Installation>(
                    "SELECT * FROM auth_v3_installations WHERE id=$1",
                )
                .bind(id)
                .fetch_optional(&self.pool)
                .await?
                .ok_or(V3Error::Unauthorized)?,
            )
        } else {
            None
        };
        let signing = known_installation
            .as_ref()
            .map(|i| &i.signing_jwk)
            .or(request.signing_jwk.as_ref())
            .ok_or(V3Error::Invalid)?;
        let signing_thumbprint = crypto::thumbprint(signing)?;
        let typ = if request.operation == "auth" {
            AUTH_TYPE
        } else {
            ACTIVATION_TYPE
        };
        crypto::verify_jws(&inner, signing, typ, &signing_thumbprint)?;

        let mut tx = self.begin().await?;
        let (license, renewal_quota) = if let Some(installation) = &known_installation {
            let row = sqlx::query_as::<_, RenewalLicense>(LICENSE_BY_ID)
                .bind(installation.license_id)
                .fetch_optional(&mut *tx)
                .await?
                .ok_or(V3Error::Unauthorized)?;
            (row.license, Some(row.quota))
        } else {
            let credential = request.license_key.as_deref().ok_or(V3Error::Invalid)?;
            let verifier = self.verifier(credential);
            // Raw-key lookup exists solely as a controlled legacy bridge.
            // Recovery can locate the durable verifier after a retry cleanup.
            // A legacy first claim may replace the old '-' mapping after
            // enrollment. The original registered key pair can locate that
            // same row for a pending activation retry or same-key recovery.
            // Other explicit device mappings retain their exact semantics.
            let registered = if request.legacy_device.as_deref() == Some("-") {
                let encryption_thumbprint =
                    crypto::thumbprint(request.encryption_jwk.as_ref().ok_or(V3Error::Invalid)?)?;
                sqlx::query_as::<_, License>(LICENSE_BY_REGISTERED_KEYS)
                    .bind(credential)
                    .bind(&verifier)
                    .bind(&self.pepper_version)
                    .bind(&signing_thumbprint)
                    .bind(encryption_thumbprint)
                    .bind(&request.product)
                    .fetch_all(&mut *tx)
                    .await?
            } else {
                Vec::new()
            };
            let rows = if registered.is_empty() {
                sqlx::query_as::<_, License>(LICENSE_BY_CREDENTIAL)
                    .bind(credential)
                    .bind(&verifier)
                    .bind(&self.pepper_version)
                    .bind(&request.legacy_device)
                    .fetch_all(&mut *tx)
                    .await?
            } else {
                registered
            };
            if rows.len() != 1 {
                return Err(if rows.is_empty() {
                    V3Error::Unauthorized
                } else {
                    V3Error::Conflict
                });
            }
            (rows.into_iter().next().ok_or(V3Error::Unauthorized)?, None)
        };
        let state = sqlx::query_as::<_, LicenseState>(
            "SELECT * FROM auth_v3_license_state WHERE license_id=$1 FOR UPDATE",
        )
        .bind(license.id)
        .fetch_optional(&mut *tx)
        .await?;
        let installation = if let Some(known) = &known_installation {
            sqlx::query_as::<_, Installation>(
                "SELECT * FROM auth_v3_installations WHERE id=$1 FOR UPDATE",
            )
            .bind(&known.id)
            .fetch_optional(&mut *tx)
            .await?
        } else {
            sqlx::query_as::<_, Installation>("SELECT * FROM auth_v3_installations WHERE license_id=$1 AND revoked_at IS NULL FOR UPDATE")
                .bind(license.id).fetch_optional(&mut *tx).await?
        };
        let checked_at = database_now(&mut tx).await?;
        let now = whole_seconds(checked_at);

        // Exact retries preserve the originally signed deadline/ciphertext.
        // Their payload hash covers exact signed bytes, including operation,
        // recipient and request context; a conflict never consumes challenge.
        let previous=sqlx::query_as::<_,StoredResult>("SELECT payload_hash,operation,response,http_status FROM auth_v3_results WHERE license_id=$1 AND request_id=$2 AND retain_until>$3")
            .bind(license.id).bind(&request.request_id).bind(now).fetch_optional(&mut *tx).await?;
        if let Some(previous) = previous {
            if previous.payload_hash != hash || previous.operation != request.operation {
                return Err(V3Error::Conflict);
            }
            if let Some(existing) = &installation {
                if existing.signing_thumbprint != signing_thumbprint {
                    return Err(V3Error::Unauthorized);
                }
            }
            tx.commit().await?;
            return Ok(OperationResponse {
                status: previous.http_status as u16,
                envelope: previous.response,
            });
        }

        let challenge = sqlx::query_as::<_, Challenge>(
            "SELECT * FROM auth_v3_challenges WHERE id=$1 FOR UPDATE",
        )
        .bind(&request.challenge_id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or(V3Error::Invalid)?;
        if challenge.operation != request.operation
            || challenge.client_nonce != request.client_nonce
            || challenge.product != request.product
            || challenge.encryption_kid != encryption_kid
            || challenge.expires_at <= now
            || challenge.consumed_request.is_some()
        {
            return Err(V3Error::Conflict);
        }
        let recipient = if request.operation == "auth" {
            installation
                .as_ref()
                .ok_or(V3Error::Unauthorized)?
                .encryption_jwk
                .clone()
        } else {
            request.encryption_jwk.clone().ok_or(V3Error::Invalid)?
        };
        let encryption_thumbprint = crypto::thumbprint(&recipient)?;
        if encryption_thumbprint == signing_thumbprint {
            return Err(V3Error::Invalid);
        }
        let installation_id = installation
            .as_ref()
            .map(|i| i.id.clone())
            .unwrap_or_else(random_id);
        let epoch = state.as_ref().map_or(1, |s| s.authorization_epoch);
        let public_id = state
            .as_ref()
            .map(|s| s.public_id.clone())
            .unwrap_or_else(random_id);
        let mut denial = None;
        if license.deleted_at.is_some() {
            denial = Some("revoked");
        } else if license.expired_at.is_some_and(|exp| exp <= now) {
            denial = Some("expired");
        }
        if let Some(existing) = &installation {
            if existing.revoked_at.is_some() {
                denial = Some("installation_revoked");
            }
            if existing.product != request.product
                || existing.signing_thumbprint != signing_thumbprint
                || existing.encryption_thumbprint != encryption_thumbprint
            {
                denial = Some("binding_mismatch");
            }
        } else if request.operation != "activate" {
            return Err(V3Error::Unauthorized);
        } else {
            // Reset retires key material, not merely the old opaque ID. The
            // license lock serializes this lookup with resets/enrollment.
            // Reject reuse across roles as both are P-256 public keys.
            let retired_key: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM auth_v3_installations
                 WHERE license_id=$1 AND revoked_at IS NOT NULL
                   AND (signing_thumbprint IN ($2,$3) OR encryption_thumbprint IN ($2,$3)))",
            )
            .bind(license.id)
            .bind(&signing_thumbprint)
            .bind(&encryption_thumbprint)
            .fetch_one(&mut *tx)
            .await?;
            if retired_key && denial.is_none() {
                denial = Some("retired_key");
            }
        }
        if let Some(state) = &state {
            if state.verifier_version != self.pepper_version {
                return Err(V3Error::Unavailable);
            }
            if request.operation != "auth"
                && state.credential_verifier
                    != self.verifier(request.license_key.as_deref().ok_or(V3Error::Invalid)?)
            {
                return Err(V3Error::Unauthorized);
            }
        }
        if request.operation == "auth"
            && known_installation.as_ref().map(|i| &i.id) != Some(&installation_id)
        {
            return Err(V3Error::Unauthorized);
        }

        let (typ, claims, status, outcome, expires_at) = if let Some(reason) = denial {
            let expires_at = now + chrono::Duration::seconds(60);
            (
                DENIAL_TYPE,
                json!({"v":3,"iss":"koentji","aud":request.product,"product":request.product,"operation":request.operation,
                "request_id":request.request_id,"client_nonce":request.client_nonce,"challenge_id":request.challenge_id,
                "installation_id":installation_id,"authorization_epoch":epoch,"reason":reason,"iat":now.timestamp(),"exp":expires_at.timestamp()}),
                401,
                "denied",
                expires_at,
            )
        } else {
            if request.operation == "auth" {
                // Share the locked ledger with v1/v2. Keep full database precision
                // for refill timing and roll back the debit on seal or audit failure.
                let balance = renewal_quota
                    .ok_or(V3Error::Backend)?
                    .into_ledger()
                    .map_err(|_| V3Error::Backend)?
                    .remaining_after(RateLimitUsage::default_one(), checked_at)
                    .ok_or(V3Error::QuotaExceeded)?;
                save_quota(
                    &mut tx,
                    license.id,
                    balance,
                    checked_at,
                    Some(AuthVersion::V3),
                )
                .await?;
            } else if request.operation == "activate" && installation.is_some() {
                // Only the initial enrollment may issue a free lease. Exact retries
                // already replayed above. A lost installation ID can use recovery.
                return Err(V3Error::Conflict);
            }
            if installation.is_none() {
                // Enrollment grants the first lease without consuming quota.
                sqlx::query("UPDATE authentication_keys SET last_auth_version = $2 WHERE id = $1")
                    .bind(license.id)
                    .bind(AuthVersion::V3 as i16)
                    .execute(&mut *tx)
                    .await?;
                sqlx::query("INSERT INTO auth_v3_license_state(license_id,public_id,credential_verifier,verifier_version,protocol_floor) VALUES($1,$2,$3,$4,1) ON CONFLICT(license_id) DO NOTHING")
                    .bind(license.id).bind(&public_id).bind(self.verifier(request.license_key.as_deref().ok_or(V3Error::Invalid)?)).bind(&self.pepper_version).execute(&mut *tx).await?;
                sqlx::query("INSERT INTO auth_v3_installations(id,license_id,signing_jwk,encryption_jwk,signing_thumbprint,encryption_thumbprint,product) VALUES($1,$2,$3,$4,$5,$6,$7)")
                    .bind(&installation_id).bind(license.id).bind(signing).bind(&recipient).bind(&signing_thumbprint).bind(&encryption_thumbprint).bind(&request.product).execute(&mut *tx).await?;
            }
            let receipt = json!({"v":3,"iss":"koentji","aud":request.product,"product":request.product,"operation":request.operation,
                "request_id":request.request_id,"client_nonce":request.client_nonce,"challenge_id":request.challenge_id,
                "license_id":public_id,"installation_id":installation_id,
                "signing_key_thumbprint":signing_thumbprint,"encryption_key_thumbprint":encryption_thumbprint,
                "authorization_epoch":epoch,"iat":now.timestamp()});
            if request.operation == "recover" {
                let expires_at = now + chrono::Duration::seconds(60);
                let mut claims = receipt;
                claims["exp"] = json!(expires_at.timestamp());
                claims["requires_auth"] = json!(true);
                (RECEIPT_TYPE, claims, 200, "recovered", expires_at)
            } else {
                let expires_at = std::cmp::min(
                    now + chrono::Duration::seconds(300),
                    license
                        .expired_at
                        .map(whole_seconds)
                        .unwrap_or(now + chrono::Duration::seconds(300)),
                );
                let mut lease = receipt.clone();
                lease["lease_id"] = json!(random_id());
                lease["exp"] = json!(expires_at.timestamp());
                lease["subscription"] = json!(license.subscription);
                lease["features"] = json!(license
                    .subscription
                    .as_ref()
                    .map(|s| vec![s])
                    .unwrap_or_default());
                if request.operation == "activate" {
                    let mut claims = receipt;
                    claims["exp"] = json!(expires_at.timestamp());
                    claims["lease"] = lease;
                    (ENROLLMENT_TYPE, claims, 200, "enrolled", expires_at)
                } else {
                    (LEASE_TYPE, lease, 200, "authorized", expires_at)
                }
            }
        };
        let envelope = tokio::time::timeout(
            PROVIDER_TIMEOUT,
            self.provider
                .seal(typ, &claims, &recipient, &encryption_thumbprint),
        )
        .await
        .map_err(|_| V3Error::Unavailable)?
        .map_err(|_| V3Error::Unavailable)?;
        if envelope.len() > MAX_ENVELOPE_BYTES || database_now(&mut tx).await? >= expires_at {
            return Err(V3Error::Unavailable);
        }
        sqlx::query("INSERT INTO auth_v3_results(license_id,request_id,payload_hash,operation,response,http_status,issued_at,expires_at,retain_until) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9)")
            .bind(license.id).bind(&request.request_id).bind(hash).bind(&request.operation).bind(&envelope).bind(status as i16)
            .bind(now).bind(expires_at).bind(now+chrono::Duration::minutes(10)).execute(&mut *tx).await?;
        sqlx::query("UPDATE auth_v3_challenges SET consumed_request=$2 WHERE id=$1")
            .bind(&request.challenge_id)
            .bind(&request.request_id)
            .execute(&mut *tx)
            .await?;
        sqlx::query("INSERT INTO security_audit_log(event_type,aggregate_id,actor,actor_source,database_role,payload) VALUES('AuthV3Operation',$1,'installation','v3_proof',current_user,$2)")
            .bind(license.id).bind(json!({"installation_id":installation_id,"request_id":request.request_id,"product":request.product,"operation":request.operation,"outcome":outcome,"authorization_epoch":epoch}))
            .execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(OperationResponse { status, envelope })
    }
}

const LICENSE_BY_ID: &str = "SELECT ak.id, ak.subscription, ak.expired_at, ak.deleted_at,
            ak.rate_limit_daily, ak.rate_limit_remaining, ak.rate_limit_updated_at,
            COALESCE(i.duration_seconds, 86400) AS window_seconds
     FROM authentication_keys ak
     LEFT JOIN rate_limit_intervals i ON i.id = ak.rate_limit_interval_id
     WHERE ak.id = $1 FOR UPDATE OF ak";
const LICENSE_BY_CREDENTIAL:&str="SELECT ak.id,ak.subscription,ak.expired_at,ak.deleted_at FROM authentication_keys ak
    WHERE (ak.key=$1 OR EXISTS(SELECT 1 FROM auth_v3_license_state s WHERE s.license_id=ak.id AND s.credential_verifier=$2 AND s.verifier_version=$3))
      AND ($4::text IS NULL OR ak.device_id=$4) ORDER BY ak.id LIMIT 2 FOR UPDATE OF ak";
const LICENSE_BY_REGISTERED_KEYS:&str="SELECT ak.id,ak.subscription,ak.expired_at,ak.deleted_at FROM authentication_keys ak
    WHERE (ak.key=$1 OR EXISTS(SELECT 1 FROM auth_v3_license_state s WHERE s.license_id=ak.id AND s.credential_verifier=$2 AND s.verifier_version=$3))
      AND EXISTS(SELECT 1 FROM auth_v3_installations i WHERE i.license_id=ak.id AND i.revoked_at IS NULL
                 AND i.signing_thumbprint=$4 AND i.encryption_thumbprint=$5 AND i.product=$6)
    ORDER BY ak.id LIMIT 2 FOR UPDATE OF ak";

#[derive(Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
struct ChallengeInput {
    #[schema(example = 3, minimum = 3, maximum = 3)]
    v: u8,
    /// Concrete add-on ID authorized by the signed manifest.
    #[schema(
        example = "store-addon",
        min_length = 1,
        max_length = 64,
        pattern = "^[A-Za-z0-9][A-Za-z0-9._-]{0,63}$"
    )]
    product: String,
    /// One of `activate`, `recover`, or `auth`.
    #[schema(example = "activate")]
    operation: String,
    /// 32 random bytes encoded as unpadded base64url.
    client_nonce: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OperationInput {
    v: u8,
    product: String,
    aud: String,
    operation: String,
    method: String,
    path: String,
    request_id: String,
    client_nonce: String,
    challenge_id: String,
    #[serde(default)]
    license_key: Option<String>,
    #[serde(default)]
    legacy_device: Option<String>,
    #[serde(default)]
    installation_id: Option<String>,
    #[serde(default)]
    signing_jwk: Option<Value>,
    #[serde(default)]
    encryption_jwk: Option<Value>,
}
impl OperationInput {
    fn validate(&self, path: &str, product_scope: &str) -> Result<(), V3Error> {
        if self.v != 3
            || !product_allowed(product_scope, &self.product)
            || self.aud != "koentji"
            || self.method != "POST"
            || self.path != path
            || !nonce(&self.request_id)
            || !nonce(&self.client_nonce)
            || !nonce(&self.challenge_id)
        {
            return Err(V3Error::Invalid);
        }
        if path == "/v3/auth" {
            if self.operation != "auth"
                || !self.installation_id.as_deref().is_some_and(nonce)
                || self.license_key.is_some()
                || self.legacy_device.is_some()
                || self.signing_jwk.is_some()
                || self.encryption_jwk.is_some()
            {
                return Err(V3Error::Invalid);
            }
        } else if !matches!(self.operation.as_str(), "activate" | "recover")
            || self.installation_id.is_some()
            || !self
                .license_key
                .as_deref()
                .is_some_and(|s| !s.is_empty() && s.len() <= 255)
            || self
                .legacy_device
                .as_deref()
                .is_some_and(|s| s.is_empty() || s.len() > 255)
            || self.signing_jwk.is_none()
            || self.encryption_jwk.is_none()
        {
            return Err(V3Error::Invalid);
        }
        Ok(())
    }
}
#[derive(sqlx::FromRow)]
struct RenewalLicense {
    #[sqlx(flatten)]
    license: License,
    #[sqlx(flatten)]
    quota: QuotaRow,
}
#[derive(sqlx::FromRow)]
struct License {
    id: i32,
    subscription: Option<String>,
    expired_at: Option<DateTime<Utc>>,
    deleted_at: Option<DateTime<Utc>>,
}
#[derive(sqlx::FromRow)]
struct LicenseState {
    public_id: String,
    credential_verifier: Vec<u8>,
    verifier_version: String,
    authorization_epoch: i64,
}
#[derive(sqlx::FromRow)]
struct Installation {
    id: String,
    product: String,
    license_id: i32,
    signing_jwk: Value,
    encryption_jwk: Value,
    signing_thumbprint: String,
    encryption_thumbprint: String,
    revoked_at: Option<DateTime<Utc>>,
}
#[derive(sqlx::FromRow)]
struct Challenge {
    product: String,
    operation: String,
    client_nonce: String,
    encryption_kid: String,
    expires_at: DateTime<Utc>,
    consumed_request: Option<String>,
}
#[derive(sqlx::FromRow)]
struct StoredResult {
    payload_hash: Vec<u8>,
    operation: String,
    response: String,
    http_status: i16,
}
struct OperationResponse {
    status: u16,
    envelope: String,
}

fn valid_operation(op: &str) -> bool {
    matches!(op, "activate" | "recover" | "auth")
}
fn nonce(s: &str) -> bool {
    URL_SAFE_NO_PAD
        .decode(s)
        .is_ok_and(|bytes| bytes.len() == 32 && URL_SAFE_NO_PAD.encode(bytes) == s)
}
fn random_id() -> String {
    let mut bytes = [0; 32];
    OsRng.fill_bytes(&mut bytes);
    URL_SAFE_NO_PAD.encode(bytes)
}
fn whole_seconds(time: DateTime<Utc>) -> DateTime<Utc> {
    DateTime::from_timestamp(time.timestamp(), 0).expect("database timestamp is representable")
}
async fn database_now(tx: &mut Transaction<'_, Postgres>) -> Result<DateTime<Utc>, V3Error> {
    Ok(sqlx::query_scalar("SELECT clock_timestamp()")
        .fetch_one(&mut **tx)
        .await?)
}
fn unverified_payload(token: &str) -> Result<Value, V3Error> {
    crypto::protected_header(token, 3)?;
    let payload = URL_SAFE_NO_PAD
        .decode(token.split('.').nth(1).ok_or(V3Error::Invalid)?)
        .map_err(|_| V3Error::Invalid)?;
    Ok(crypto::parse_strict_json(&payload)?)
}
fn source(req: &HttpRequest) -> String {
    req.peer_addr()
        .map(|a| a.ip().to_string())
        .unwrap_or_else(|| "local".into())
}
fn jose_response(status: u16, token: String) -> HttpResponse {
    HttpResponse::build(StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR))
        .insert_header(("Cache-Control", "no-store"))
        .content_type("application/jose")
        .body(token)
}
fn server(data: Option<web::Data<Arc<V3Server>>>) -> Result<web::Data<Arc<V3Server>>, V3Error> {
    data.ok_or(V3Error::Unavailable)
}

#[derive(utoipa::ToSchema)]
#[allow(dead_code)]
struct V3ErrorResponse {
    error: String,
}

#[utoipa::path(
    get,
    path = "/v3/keys",
    tag = "Auth v3 trial",
    summary = "Get the root-signed key manifest",
    responses(
        (status = 200, description = "Compact JWS with V3Manifest claims and V3ManifestKey entries", body = String, content_type = "application/jose"),
        (status = 415, description = "Content-Encoding header is unsupported", body = V3ErrorResponse),
        (status = 503, description = "V3 is disabled or unavailable", body = V3ErrorResponse),
    )
)]
async fn keys(data: Option<web::Data<Arc<V3Server>>>) -> Result<HttpResponse, V3Error> {
    Ok(jose_response(200, server(data)?.manifest().await?))
}

#[utoipa::path(
    post,
    path = "/v3/challenge",
    tag = "Auth v3 trial",
    summary = "Request a signed challenge",
    request_body = ChallengeInput,
    responses(
        (status = 200, description = "Compact JWS containing V3Challenge claims, valid for up to 60 seconds", body = String, content_type = "application/jose"),
        (status = 400, description = "Invalid challenge JSON or fields", body = V3ErrorResponse),
        (status = 413, description = "Request body exceeds 32 KiB", body = String, content_type = "text/plain"),
        (status = 415, description = "Content-Encoding header is unsupported", body = V3ErrorResponse),
        (status = 429, description = "Challenge request or capacity limit reached", body = V3ErrorResponse),
        (status = 503, description = "V3 is disabled or unavailable", body = V3ErrorResponse),
    )
)]
async fn challenge(
    req: HttpRequest,
    body: web::Bytes,
    data: Option<web::Data<Arc<V3Server>>>,
) -> Result<HttpResponse, V3Error> {
    Ok(jose_response(
        200,
        server(data)?.challenge(&source(&req), &body).await?,
    ))
}

#[utoipa::path(
    post,
    path = "/v3/activate",
    tag = "Auth v3 trial",
    summary = "Enroll or recover an installation",
    request_body(content = String, content_type = "application/jose", description = "Compact JWE around a JWS with V3Activate or V3Recover claims. Use the matching challenge."),
    responses(
        (status = 200, description = "Compact JWE around a signed V3Enrollment with a nested V3Lease or a signed V3Recovery without a lease", body = String, content_type = "application/jose"),
        (status = 400, description = "Invalid envelope, proof, or request context", body = V3ErrorResponse),
        (status = 401, description = "V3ErrorResponse JSON or signed V3Denial claims inside a compact JWE", content((V3ErrorResponse = "application/json"), (String = "application/jose"))),
        (status = 409, description = "Already enrolled or conflicting license mapping, challenge, or stored request", body = V3ErrorResponse),
        (status = 413, description = "Request body exceeds 32 KiB", body = String, content_type = "text/plain"),
        (status = 415, description = "Content-Encoding header is unsupported", body = V3ErrorResponse),
        (status = 429, description = "Operation request limit reached", body = V3ErrorResponse),
        (status = 503, description = "V3 is disabled or unavailable", body = V3ErrorResponse),
    )
)]
async fn activate(
    req: HttpRequest,
    body: web::Bytes,
    data: Option<web::Data<Arc<V3Server>>>,
) -> Result<HttpResponse, V3Error> {
    let result = server(data)?
        .operation(&source(&req), &body, "/v3/activate")
        .await?;
    Ok(jose_response(result.status, result.envelope))
}

#[utoipa::path(
    post,
    path = "/v3/auth",
    tag = "Auth v3 trial",
    summary = "Renew an installation lease",
    request_body(content = String, content_type = "application/jose", description = "Compact JWE around V3Auth claims signed with the enrolled installation key. Use an `auth` challenge. Each new successful renewal costs one shared quota unit. Exact retries are free."),
    responses(
        (status = 200, description = "Compact JWE containing signed V3Lease claims", body = String, content_type = "application/jose"),
        (status = 400, description = "Invalid envelope, proof, or request context", body = V3ErrorResponse),
        (status = 401, description = "V3ErrorResponse JSON or signed V3Denial claims inside a compact JWE", content((V3ErrorResponse = "application/json"), (String = "application/jose"))),
        (status = 409, description = "Request conflicts with the challenge or stored request", body = V3ErrorResponse),
        (status = 413, description = "Request body exceeds 32 KiB", body = String, content_type = "text/plain"),
        (status = 415, description = "Content-Encoding header is unsupported", body = V3ErrorResponse),
        (status = 429, description = "Insufficient license quota or operation request limit reached", body = V3ErrorResponse),
        (status = 503, description = "V3 is disabled or unavailable", body = V3ErrorResponse),
    )
)]
async fn auth(
    req: HttpRequest,
    body: web::Bytes,
    data: Option<web::Data<Arc<V3Server>>>,
) -> Result<HttpResponse, V3Error> {
    let result = server(data)?
        .operation(&source(&req), &body, "/v3/auth")
        .await?;
    Ok(jose_response(result.status, result.envelope))
}
/// Install even without configuration: v3 fails closed with 503, while legacy
/// routes continue. Payload extraction rejects oversized bodies before crypto.
pub fn configure(cfg: &mut web::ServiceConfig) {
    // Compact JOSE is already encrypted and never needs HTTP compression.
    // Match this guard before a body extractor can invoke decompression in
    // the legacy HTTP stack; its payload limit alone is insufficient there.
    cfg.service(
        web::resource("/v3/{tail:.*}")
            .guard(actix_web::guard::fn_guard(|ctx| {
                ctx.head()
                    .headers
                    .contains_key(actix_web::http::header::CONTENT_ENCODING)
            }))
            .to(|| async {
                HttpResponse::UnsupportedMediaType()
                    .insert_header(("Cache-Control", "no-store"))
                    .json(json!({"error":"HTTP content encoding is not supported."}))
            }),
    );
    cfg.service(
        web::scope("/v3")
            .app_data(web::PayloadConfig::new(MAX_ENVELOPE_BYTES))
            .route("/keys", web::get().to(keys))
            .route("/challenge", web::post().to(challenge))
            .route("/activate", web::post().to(activate))
            .route("/auth", web::post().to(auth)),
    );
}

#[cfg(test)]
mod contract_tests {
    use super::*;

    #[test]
    fn documented_operations_pass_the_server_input_validator() {
        let schemas = crate::auth_contracts::schemas(true);
        for (name, path) in [
            ("V3Activate", "/v3/activate"),
            ("V3Recover", "/v3/activate"),
            ("V3Auth", "/v3/auth"),
        ] {
            let model = &schemas[name];
            let mut payload = json!({});
            for field in model["required"].as_array().unwrap() {
                let key = field.as_str().unwrap();
                let property = &model["properties"][key];
                payload[key] = match property["enum"].get(0) {
                    Some(value) => value.clone(),
                    None if key == "product" => property["example"].clone(),
                    None if property["$ref"].is_string() => json!({}),
                    None => json!(random_id()),
                };
            }
            // This checks the DTO and operation rules before cryptographic verification.
            let request: OperationInput = serde_json::from_value(payload).unwrap();
            request.validate(path, ALL_PRODUCTS).unwrap();
        }
        let challenge = &schemas["ChallengeInput"]["properties"];
        let input: ChallengeInput = serde_json::from_value(json!({
            "v": challenge["v"]["enum"][0], "product": challenge["product"]["example"],
            "operation": challenge["operation"]["enum"][0], "client_nonce": random_id(),
        }))
        .unwrap();
        assert_eq!(input.v, 3);
        assert!(valid_product(&input.product));
        assert!(valid_operation(&input.operation));
        assert!(nonce(&input.client_nonce));
    }
}
