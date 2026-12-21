use std::collections::HashMap;

use chrono::{DateTime, Utc};
use sha2::{Digest, Sha256};
use sqlx::PgPool;

use crate::application::issue_key::generate_api_key;
use crate::application::memberships::Error;
use crate::domain::authentication::{AuthKey, DeviceId, RateLimitAmount};
use crate::domain::membership::{expiry, grant_target, License};

pub struct MembershipStore(pub PgPool);

impl From<sqlx::Error> for Error {
    fn from(_: sqlx::Error) -> Self {
        Self::Unavailable
    }
}

impl MembershipStore {
    pub async fn lookup(
        &self,
        email: &str,
        names: &[String],
    ) -> Result<HashMap<String, Vec<License>>, Error> {
        // Prefer a live license with the longest access when displaying a
        // duplicated subscription. A grant still requires an unambiguous row.
        let rows = sqlx::query_as::<_, (String, Option<i32>, Option<DateTime<Utc>>, bool)>(
            "SELECT st.name, ak.id, ak.expired_at, ak.deleted_at IS NOT NULL
             FROM subscription_types st LEFT JOIN authentication_keys ak
               ON lower(btrim(ak.email)) = $1 AND (ak.subscription_type_id = st.id
                 OR (ak.subscription_type_id IS NULL AND ak.subscription = st.name))
             WHERE st.is_active AND st.name = ANY($2)
             ORDER BY ak.deleted_at IS NOT NULL, ak.expired_at DESC NULLS FIRST, ak.id",
        )
        .bind(email)
        .bind(names)
        .fetch_all(&self.0)
        .await?;
        let mut result = HashMap::new();
        for (name, id, expires_at, revoked) in rows {
            let licenses = result.entry(name).or_insert_with(Vec::new);
            if let Some(id) = id {
                licenses.push(License {
                    id,
                    expires_at,
                    revoked,
                });
            }
        }
        Ok(result)
    }

    pub async fn grant(
        &self,
        email: &str,
        app: &str,
        name: &str,
        months: u32,
        operation: &str,
    ) -> Result<(DateTime<Utc>, Option<(AuthKey, DeviceId)>), Error> {
        let mut tx = self.0.begin().await?;
        // Lock even absent operation and license rows. These two namespaces
        // serialize concurrent retries and independent first grants respectively.
        sqlx::query("SELECT pg_advisory_xact_lock(1501, hashtext($1))")
            .bind(operation)
            .execute(&mut *tx)
            .await?;
        let digest = Sha256::digest(serde_json::json!([email, app, name, months]).to_string());
        if let Some((previous, expires)) = sqlx::query_as::<_, (Vec<u8>, DateTime<Utc>)>(
            "SELECT request_digest, expires_at FROM membership_operations WHERE operation_id=$1",
        )
        .bind(operation)
        .fetch_optional(&mut *tx)
        .await?
        {
            if previous != digest[..] {
                return Err(Error::Conflict);
            }
            tx.commit().await?;
            return Ok((expires, None));
        }
        sqlx::query("SELECT pg_advisory_xact_lock(1502, hashtext($1))")
            .bind(email)
            .execute(&mut *tx)
            .await?;
        let (type_id, quota, interval) = sqlx::query_as::<_, (i32, f64, i32)>(
            "SELECT id, rate_limit_amount, rate_limit_interval_id FROM subscription_types
             WHERE name=$1 AND is_active FOR SHARE",
        )
        .bind(name)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or(Error::Unavailable)?;
        let rows = sqlx::query_as::<_, (i32, Option<DateTime<Utc>>, bool)>(
            "SELECT id, expired_at, deleted_at IS NOT NULL FROM authentication_keys
             WHERE lower(btrim(email))=$1 AND (subscription_type_id=$2
                 OR (subscription_type_id IS NULL AND subscription=$3)) ORDER BY id FOR UPDATE",
        )
        .bind(email)
        .bind(type_id)
        .bind(name)
        .fetch_all(&mut *tx)
        .await?;
        let licenses: Vec<_> = rows
            .into_iter()
            .map(|(id, expires_at, revoked)| License {
                id,
                expires_at,
                revoked,
            })
            .collect();
        let target = grant_target(&licenses).map_err(|_| Error::Conflict)?;
        // Use the database clock after lock acquisition. PostgreSQL rounds
        // timestamps to microseconds, so the replay response stays identical.
        let now = sqlx::query_scalar("SELECT clock_timestamp()")
            .fetch_one(&mut *tx)
            .await?;
        let expires = expiry(target, now, months).ok_or(Error::Conflict)?;
        let eviction = if let Some(license) = target {
            let (key, device) = sqlx::query_as::<_, (String, String)>(
                "UPDATE authentication_keys
                 SET expired_at=$2, updated_at=clock_timestamp(), updated_by='membership-service'
                 WHERE id=$1 RETURNING key, device_id",
            )
            .bind(license.id)
            .bind(expires)
            .fetch_one(&mut *tx)
            .await?;
            Some((
                AuthKey::parse(key).map_err(|_| Error::Conflict)?,
                DeviceId::parse(device).map_err(|_| Error::Conflict)?,
            ))
        } else {
            let amount = RateLimitAmount::new(quota).map_err(|_| Error::Unavailable)?;
            sqlx::query(
                "INSERT INTO authentication_keys
                  (key,device_id,subscription,subscription_type_id,rate_limit_daily,
                   rate_limit_remaining,rate_limit_interval_id,email,expired_at,created_by)
                 VALUES ($1,'-',$2,$3,$4,$4,$5,$6,$7,'membership-service')",
            )
            .bind(generate_api_key())
            .bind(name)
            .bind(type_id)
            .bind(amount.value())
            .bind(interval)
            .bind(email)
            .bind(expires)
            .execute(&mut *tx)
            .await?;
            None
        };
        sqlx::query(
            "INSERT INTO membership_operations (operation_id, request_digest, expires_at)
             VALUES ($1, $2, $3)",
        )
        .bind(operation)
        .bind(&digest[..])
        .bind(expires)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok((expires, eviction))
    }
}
