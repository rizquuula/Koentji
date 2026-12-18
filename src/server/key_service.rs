use crate::models::*;
use leptos::prelude::*;

#[server]
pub async fn list_keys(
    page: i32,
    search: String,
    subscription: String,
    status: String,
) -> Result<KeyListResponse, ServerFnError> {
    let admin_username = super::require_admin().await?;

    use leptos_actix::extract;
    use sqlx::PgPool;

    let pool = extract::<actix_web::web::Data<PgPool>>().await?;
    let hide_revoked = sqlx::query_scalar::<_, bool>(
        "SELECT hide_revoked FROM admin_key_preferences WHERE admin_username = $1",
    )
    .bind(&admin_username)
    .fetch_optional(pool.get_ref())
    .await
    .map_err(|e| {
        log::error!("Failed to load API key preferences: {e}");
        ServerFnError::new("Could not load API key preferences.")
    })?
    .unwrap_or_default();

    let page = page.max(1);
    let per_page = 20;
    let offset = i64::from(page - 1) * i64::from(per_page);

    let mut conditions = vec!["1=1".to_string()];
    let mut params: Vec<String> = vec![];

    if !search.is_empty() {
        params.push(format!("%{}%", search));
        let idx = params.len();
        conditions.push(format!(
            "(device_id ILIKE ${idx} OR username ILIKE ${idx} OR email ILIKE ${idx})"
        ));
    }

    if !subscription.is_empty() {
        params.push(subscription);
        let idx = params.len();
        conditions.push(format!(
            "(subscription = ${idx} OR subscription_type_id = (SELECT id FROM subscription_types WHERE name = ${idx}))"
        ));
    }

    match status.as_str() {
        "active" => conditions
            .push("deleted_at IS NULL AND (expired_at IS NULL OR expired_at > NOW())".to_string()),
        "expiring" => conditions.push(
            "deleted_at IS NULL AND expired_at > NOW() AND expired_at <= NOW() + INTERVAL '90 days'"
                .to_string(),
        ),
        "expired" => conditions.push(
            "expired_at IS NOT NULL AND expired_at <= NOW() AND deleted_at IS NULL".to_string(),
        ),
        "revoked" => conditions.push("deleted_at IS NOT NULL".to_string()),
        _ if hide_revoked => conditions.push("deleted_at IS NULL".to_string()),
        _ => {}
    }

    let where_clause = conditions.join(" AND ");
    let order = if status == "expiring" {
        "expired_at ASC, id ASC"
    } else {
        "created_at DESC, id DESC"
    };

    // Build count query
    let count_sql = format!(
        "SELECT COUNT(*) as count FROM authentication_keys WHERE {}",
        where_clause
    );
    // Enrollment creates the license state and installation together. The
    // state survives resets, and only the active installation ID is exposed.
    let list_sql = format!(
        "SELECT ak.*,
            (SELECT i.id FROM auth_v3_installations i
             WHERE i.license_id = ak.id AND i.revoked_at IS NULL) AS v3_installation_id,
            EXISTS (SELECT 1 FROM auth_v3_license_state s
                    WHERE s.license_id = ak.id) AS v3_previously_enrolled
         FROM authentication_keys ak WHERE {where_clause}
         ORDER BY {order} LIMIT {per_page} OFFSET {offset}"
    );

    // We need to use raw queries with dynamic params
    // For simplicity, build the query with sqlx::query_as
    let total: i64 = {
        let mut q = sqlx::query_scalar::<_, i64>(&count_sql);
        for p in &params {
            q = q.bind(p);
        }
        q.fetch_one(pool.get_ref()).await.map_err(|e| {
            log::error!("Failed to count keys: {}", e);
            ServerFnError::new(e.to_string())
        })?
    };

    let keys: Vec<AuthenticationKey> = {
        let mut q = sqlx::query_as::<_, AuthenticationKey>(&list_sql);
        for p in &params {
            q = q.bind(p);
        }
        q.fetch_all(pool.get_ref()).await.map_err(|e| {
            log::error!("Failed to list keys: {}", e);
            ServerFnError::new(e.to_string())
        })?
    };

    log::debug!("list_keys: page={}, total={}", page, total);
    Ok(KeyListResponse {
        keys,
        total,
        page,
        per_page,
        hide_revoked,
    })
}

#[server]
pub async fn set_hide_revoked(hide_revoked: bool) -> Result<(), ServerFnError> {
    let admin_username = super::require_admin().await?;

    use leptos_actix::extract;
    use sqlx::PgPool;

    let pool = extract::<actix_web::web::Data<PgPool>>().await?;
    sqlx::query(
        "INSERT INTO admin_key_preferences (admin_username, hide_revoked)
         VALUES ($1, $2)
         ON CONFLICT (admin_username) DO UPDATE SET hide_revoked = EXCLUDED.hide_revoked",
    )
    .bind(&admin_username)
    .bind(hide_revoked)
    .execute(pool.get_ref())
    .await
    .map_err(|e| {
        log::error!("Failed to save API key preferences: {e}");
        ServerFnError::new("Could not save API key preferences.")
    })?;

    Ok(())
}

#[server]
pub async fn list_key_subscriptions() -> Result<Vec<(String, String)>, ServerFnError> {
    super::require_admin().await?;

    use leptos_actix::extract;
    use sqlx::PgPool;

    let pool = extract::<actix_web::web::Data<PgPool>>().await?;
    // A legacy key can carry a subscription name that has no registry entry.
    sqlx::query_as::<_, (String, String)>(
        r#"SELECT name, display_name FROM subscription_types
           UNION ALL
           SELECT DISTINCT subscription, subscription FROM authentication_keys
           WHERE subscription IS NOT NULL AND subscription <> ''
             AND NOT EXISTS (SELECT 1 FROM subscription_types WHERE name = subscription)
           ORDER BY 2, 1"#,
    )
    .fetch_all(pool.get_ref())
    .await
    .map_err(|e| {
        log::error!("Failed to list key subscription filters: {e}");
        ServerFnError::new("Failed to load subscription filters")
    })
}

#[server]
pub async fn create_key(req: CreateKeyRequest) -> Result<AuthenticationKey, ServerFnError> {
    super::require_admin().await?;

    use leptos_actix::extract;
    use sqlx::PgPool;
    use std::sync::Arc;

    use crate::application::IssueKey;
    use crate::domain::authentication::{
        AuthKey, DeviceId, IssueKeyCommand, RateLimitAmount, SubscriptionName,
    };

    let pool = extract::<actix_web::web::Data<PgPool>>().await?;
    let issue_key = extract::<actix_web::web::Data<Arc<IssueKey>>>().await?;

    let key_string = generate_api_key();

    // Look up subscription type to get defaults
    let (rate_limit, subscription_name, rate_limit_interval_id) =
        if let Some(st_id) = req.subscription_type_id {
            let st = sqlx::query_as::<_, crate::models::SubscriptionType>(
                "SELECT * FROM subscription_types WHERE id = $1",
            )
            .bind(st_id)
            .fetch_optional(pool.get_ref())
            .await
            .map_err(|e| ServerFnError::new(e.to_string()))?;

            match st {
                Some(st) => (
                    req.rate_limit_daily.unwrap_or(st.rate_limit_amount),
                    Some(st.name),
                    Some(st.rate_limit_interval_id),
                ),
                None => (
                    req.rate_limit_daily.unwrap_or(6000.0),
                    req.subscription.clone(),
                    None,
                ),
            }
        } else {
            (
                req.rate_limit_daily.unwrap_or(6000.0),
                req.subscription.clone(),
                None,
            )
        };

    let expired_at = req.expired_at.as_deref().and_then(parse_expired_at);

    let key = AuthKey::parse(&key_string).map_err(|e| ServerFnError::new(e.to_string()))?;
    let device = DeviceId::parse(&req.device_id).map_err(|e| ServerFnError::new(e.to_string()))?;
    let subscription = match subscription_name.as_deref() {
        Some(s) if !s.is_empty() => {
            Some(SubscriptionName::parse(s).map_err(|e| ServerFnError::new(e.to_string()))?)
        }
        _ => None,
    };
    let rate_limit_daily =
        RateLimitAmount::new(rate_limit).map_err(|e| ServerFnError::new(e.to_string()))?;

    let command = IssueKeyCommand {
        key,
        device,
        subscription,
        subscription_type_id: req.subscription_type_id,
        rate_limit_daily,
        rate_limit_interval_id,
        username: req.username.clone(),
        email: req.email.clone(),
        expired_at,
        issued_by: "admin".to_string(),
    };

    let issued = issue_key.execute(command).await.map_err(|e| {
        log::error!("Failed to issue key: {}", e);
        ServerFnError::new(e.to_string())
    })?;

    // The server-fn contract still returns the full DB row (the frontend
    // expects timestamps / audit fields). Re-fetch by id — the domain
    // aggregate deliberately doesn't carry them.
    let created =
        sqlx::query_as::<_, AuthenticationKey>("SELECT * FROM authentication_keys WHERE id = $1")
            .bind(issued.id.value())
            .fetch_one(pool.get_ref())
            .await
            .map_err(|e| ServerFnError::new(e.to_string()))?;

    Ok(created)
}

#[server]
pub async fn update_key(
    id: i32,
    req: UpdateKeyRequest,
) -> Result<AuthenticationKey, ServerFnError> {
    super::require_admin().await?;

    use leptos_actix::extract;
    use sqlx::PgPool;
    use std::sync::Arc;

    use crate::domain::authentication::{AuthCachePort, AuthKey, DeviceId};

    let pool = extract::<actix_web::web::Data<PgPool>>().await?;
    let cache = extract::<actix_web::web::Data<Arc<dyn AuthCachePort>>>().await?;

    // Snapshot the pre-update (key, device_id) so we can evict the
    // *previous* cache entry if the device was reassigned — the
    // legacy helper only ever evicted the post-update device, which
    // left the prior entry stale (B9).
    let previous: Option<(String, String)> = sqlx::query_as::<_, (String, String)>(
        "SELECT key, device_id FROM authentication_keys WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(pool.get_ref())
    .await
    .map_err(|e| ServerFnError::new(e.to_string()))?;

    // Look up subscription type for name + interval if changing subscription
    let (subscription_name, rate_limit_interval_id) = if let Some(st_id) = req.subscription_type_id
    {
        let st = sqlx::query_as::<_, crate::models::SubscriptionType>(
            "SELECT * FROM subscription_types WHERE id = $1",
        )
        .bind(st_id)
        .fetch_optional(pool.get_ref())
        .await
        .map_err(|e| ServerFnError::new(e.to_string()))?;

        match st {
            Some(st) => (Some(st.name), Some(st.rate_limit_interval_id)),
            None => (req.subscription.clone(), None),
        }
    } else {
        (req.subscription.clone(), None)
    };

    let expired_at = req.expired_at.as_deref().and_then(parse_expired_at);

    let updated = sqlx::query_as::<_, AuthenticationKey>(
        r#"UPDATE authentication_keys SET
            device_id = COALESCE($2, device_id),
            username = CASE WHEN $10 THEN NULL ELSE COALESCE($3, username) END,
            email = CASE WHEN $11 THEN NULL ELSE COALESCE($4, email) END,
            subscription = COALESCE($5, subscription),
            subscription_type_id = COALESCE($6, subscription_type_id),
            rate_limit_daily = COALESCE($7, rate_limit_daily),
            rate_limit_interval_id = COALESCE($8, rate_limit_interval_id),
            expired_at = $9,
            updated_by = 'admin',
            updated_at = NOW()
           WHERE id = $1
           RETURNING *"#,
    )
    .bind(id)
    .bind(&req.device_id)
    .bind(&req.username)
    .bind(&req.email)
    .bind(&subscription_name)
    .bind(req.subscription_type_id)
    .bind(req.rate_limit_daily)
    .bind(rate_limit_interval_id)
    .bind(expired_at)
    .bind(req.clear_username)
    .bind(req.clear_email)
    .fetch_one(pool.get_ref())
    .await
    .map_err(|e| {
        log::error!("Failed to update key id={}: {}", id, e);
        ServerFnError::new(e.to_string())
    })?;

    log::info!("Key updated: id={}", id);

    // Evict the prior `(key, old_device)` entry always (any field
    // change stales the cached snapshot); when the device was
    // reassigned, also evict the new `(key, new_device)` entry in
    // case something raced and populated it post-UPDATE.
    if let Some((raw_prev_key, raw_prev_device)) = previous {
        let prev_key = AuthKey::parse(raw_prev_key.clone())
            .map_err(|e| ServerFnError::new(format!("stored key: {:?}", e)))?;
        let prev_device = DeviceId::parse(raw_prev_device.clone())
            .map_err(|e| ServerFnError::new(format!("stored device: {:?}", e)))?;
        cache.invalidate(&prev_key, &prev_device).await;

        if raw_prev_device != updated.device_id {
            let new_device = DeviceId::parse(updated.device_id.clone())
                .map_err(|e| ServerFnError::new(format!("stored device: {:?}", e)))?;
            cache.invalidate(&prev_key, &new_device).await;
        }
    }

    Ok(updated)
}

#[server]
pub async fn revoke_key(id: i32) -> Result<(), ServerFnError> {
    super::require_admin().await?;

    use leptos_actix::extract;
    use std::sync::Arc;

    use crate::application::RevokeKey;
    use crate::domain::authentication::IssuedKeyId;

    let revoke = extract::<actix_web::web::Data<Arc<RevokeKey>>>().await?;

    revoke
        .execute(IssuedKeyId::new(id), "admin")
        .await
        .map_err(|e| {
            log::error!("Failed to revoke key id={}: {}", id, e);
            ServerFnError::new(e.to_string())
        })?;

    Ok(())
}

#[server]
pub async fn unrevoke_key(id: i32) -> Result<(), ServerFnError> {
    super::require_admin().await?;

    use leptos_actix::extract;
    use std::sync::Arc;

    use crate::application::UnrevokeKey;
    use crate::domain::authentication::IssuedKeyId;

    let unrevoke = extract::<actix_web::web::Data<Arc<UnrevokeKey>>>().await?;

    unrevoke
        .execute(IssuedKeyId::new(id), "admin")
        .await
        .map_err(|e| {
            log::error!("Failed to unrevoke key id={}: {}", id, e);
            ServerFnError::new(e.to_string())
        })?;

    Ok(())
}

#[server]
pub async fn reset_device(
    id: i32,
    expected_device_id: String,
    expected_installation_id: Option<String>,
) -> Result<(), ServerFnError> {
    use super::device_reset::{reset_license_devices, DeviceResetError, DeviceResetOutcome};
    use crate::domain::authentication::{AuthCachePort, AuthKey, DeviceId};
    use actix_web::web::Data;
    use leptos_actix::extract;
    use sqlx::PgPool;
    use std::sync::Arc;

    let actor = super::require_admin().await?;
    let pool = extract::<Data<PgPool>>().await?;
    let cache = extract::<Data<Arc<dyn AuthCachePort>>>().await?;
    let result = reset_license_devices(
        &pool,
        id,
        &expected_device_id,
        expected_installation_id.as_deref(),
        &actor,
    )
    .await
    .map_err(|err| match err {
        DeviceResetError::NotFound => ServerFnError::new("This key no longer exists."),
        DeviceResetError::BindingChanged => ServerFnError::new(
            "Device bindings changed. Check the refreshed row before trying again.",
        ),
        DeviceResetError::UnclaimedConflict => ServerFnError::new(
            "Another row for this API key is already unclaimed. No devices were reset.",
        ),
        DeviceResetError::Database(err) => {
            log::error!("Device reset failed for key #{id}: {err}");
            ServerFnError::new("Could not reset devices. Check the refreshed row.")
        }
    })?;

    if let DeviceResetOutcome::Reset {
        key,
        previous_device_id,
    } = result
    {
        // Only valid domain identifiers can have entries in the typed cache.
        if let Ok(key) = AuthKey::parse(key) {
            if let Ok(previous) = DeviceId::parse(previous_device_id) {
                if !previous.is_unclaimed() {
                    cache.invalidate(&key, &previous).await;
                }
            }
            cache.invalidate(&key, &DeviceId::unclaimed()).await;
        }
    }
    Ok(())
}

#[server]
pub async fn reset_rate_limit(id: i32) -> Result<(), ServerFnError> {
    super::require_admin().await?;

    use leptos_actix::extract;
    use std::sync::Arc;

    use crate::application::ResetRateLimit;
    use crate::domain::authentication::IssuedKeyId;

    let reset = extract::<actix_web::web::Data<Arc<ResetRateLimit>>>().await?;

    reset
        .execute(IssuedKeyId::new(id), chrono::Utc::now(), "admin")
        .await
        .map_err(|e| {
            log::error!("Failed to reset rate limit for key id={}: {}", id, e);
            ServerFnError::new(e.to_string())
        })?;

    Ok(())
}

#[cfg(feature = "ssr")]
fn generate_api_key() -> String {
    use base64::Engine;
    use rand::RngCore;

    let mut bytes = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut bytes);
    let token = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes);
    format!("klab_{}", token)
}

/// Parse the `expired_at` string coming from the admin form. The client now
/// sends an offset-aware RFC3339 instant (already converted to UTC); older
/// callers may still send a naive `%Y-%m-%dT%H:%M` — treat that as UTC.
#[cfg(feature = "ssr")]
fn parse_expired_at(s: &str) -> Option<chrono::DateTime<chrono::Utc>> {
    if s.is_empty() {
        return None;
    }
    chrono::DateTime::parse_from_rfc3339(s)
        .map(|dt| dt.with_timezone(&chrono::Utc))
        .ok()
        .or_else(|| {
            chrono::NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M")
                .ok()
                .map(|ndt| ndt.and_utc())
        })
}

#[cfg(all(test, feature = "ssr"))]
mod tests {
    use super::parse_expired_at;
    use chrono::TimeZone;

    #[test]
    fn parse_expired_at_reads_rfc3339_offset_to_utc() {
        // 2026-07-10 09:00 at UTC+7 → 02:00 UTC.
        let expected = chrono::Utc.with_ymd_and_hms(2026, 7, 10, 2, 0, 0).unwrap();
        assert_eq!(
            parse_expired_at("2026-07-10T09:00:00+07:00"),
            Some(expected)
        );
    }

    #[test]
    fn parse_expired_at_falls_back_to_naive_as_utc() {
        // Legacy naive input is interpreted as UTC.
        let expected = chrono::Utc.with_ymd_and_hms(2026, 7, 10, 9, 0, 0).unwrap();
        assert_eq!(parse_expired_at("2026-07-10T09:00"), Some(expected));
    }

    #[test]
    fn parse_expired_at_rejects_empty_and_garbage() {
        assert_eq!(parse_expired_at(""), None);
        assert_eq!(parse_expired_at("garbage"), None);
    }
}
