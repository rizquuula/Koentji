use sqlx::PgPool;

use crate::domain::authentication::device_id::UNCLAIMED_SENTINEL;

pub enum DeviceResetOutcome {
    Reset {
        key: String,
        previous_device_id: String,
    },
    AlreadyUnclaimed,
}

#[derive(Debug)]
pub enum DeviceResetError {
    NotFound,
    BindingChanged,
    UnclaimedConflict,
    Database(sqlx::Error),
}

impl From<sqlx::Error> for DeviceResetError {
    fn from(error: sqlx::Error) -> Self {
        if error.as_database_error().is_some_and(|database_error| {
            database_error.is_unique_violation()
                && database_error.constraint() == Some("idx_auth_keys_key_device_unique")
        }) {
            Self::UnclaimedConflict
        } else {
            Self::Database(error)
        }
    }
}

/// Clear both bindings on one license, provided they still match the admin's view.
pub async fn reset_license_devices(
    pool: &PgPool,
    license_id: i32,
    expected_device_id: &str,
    expected_installation_id: Option<&str>,
    actor: &str,
) -> Result<DeviceResetOutcome, DeviceResetError> {
    let mut tx = pool.begin().await?;
    // Legacy claims and v3 registration also lock the license first. Read the
    // installation in a separate statement so it includes commits we waited for.
    let (key, previous_device_id): (String, String) =
        sqlx::query_as("SELECT key, device_id FROM authentication_keys WHERE id = $1 FOR UPDATE")
            .bind(license_id)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or(DeviceResetError::NotFound)?;
    let active_installation_id: Option<String> = sqlx::query_scalar(
        "SELECT id FROM auth_v3_installations WHERE license_id = $1 AND revoked_at IS NULL",
    )
    .bind(license_id)
    .fetch_optional(&mut *tx)
    .await?;

    if previous_device_id != expected_device_id
        || active_installation_id.as_deref() != expected_installation_id
    {
        return Err(DeviceResetError::BindingChanged);
    }

    let legacy_device_cleared = previous_device_id != UNCLAIMED_SENTINEL;
    if !legacy_device_cleared && active_installation_id.is_none() {
        tx.commit().await?;
        return Ok(DeviceResetOutcome::AlreadyUnclaimed);
    }

    sqlx::query(
        "UPDATE authentication_keys
         SET device_id = $2, updated_by = $3, updated_at = NOW()
         WHERE id = $1",
    )
    .bind(license_id)
    .bind(UNCLAIMED_SENTINEL)
    .bind(actor)
    .execute(&mut *tx)
    .await?;

    // The license trigger advances the epoch and retires installations when
    // device_id changes. Apply those effects here for a v3-only reset.
    if !legacy_device_cleared {
        sqlx::query(
            "UPDATE auth_v3_license_state SET authorization_epoch = authorization_epoch + 1
             WHERE license_id = $1",
        )
        .bind(license_id)
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "UPDATE auth_v3_installations SET revoked_at = clock_timestamp()
             WHERE license_id = $1 AND revoked_at IS NULL",
        )
        .bind(license_id)
        .execute(&mut *tx)
        .await?;
    }

    // Record the reset and its authenticated actor even when updated_by was
    // already set to this actor or the legacy binding was already unclaimed.
    sqlx::query(
        "INSERT INTO security_audit_log
             (event_type, aggregate_id, actor, actor_source, database_role, payload)
         VALUES ('DeviceBindingsReset', $1, $2, 'operator', current_user,
                 jsonb_build_object('legacy_device_cleared', $3::boolean,
                                    'v3_installation_retired', $4::boolean))",
    )
    .bind(license_id)
    .bind(actor)
    .bind(legacy_device_cleared)
    .bind(active_installation_id.is_some())
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;
    Ok(DeviceResetOutcome::Reset {
        key,
        previous_device_id,
    })
}
