//! Run against disposable PostgreSQL with --test-threads=1.
#![cfg(feature = "ssr")]

mod common;

use common::{a_key, an_unclaimed_key, fresh_pool};
use koentji::server::device_reset::{reset_license_devices, DeviceResetError, DeviceResetOutcome};
use serde_json::{json, Value};
use sqlx::PgPool;

async fn enroll(pool: &PgPool, license_id: i32) {
    sqlx::query(
        "INSERT INTO auth_v3_license_state
             (license_id, public_id, credential_verifier, verifier_version, authorization_epoch)
         VALUES ($1, 'reset-test-license', decode(repeat('a1', 32), 'hex'), 'test-verifier', 7)",
    )
    .bind(license_id)
    .execute(pool)
    .await
    .unwrap();

    for (id, retired) in [("historical", true), ("active", false)] {
        sqlx::query(
            "INSERT INTO auth_v3_installations
                 (id, license_id, signing_jwk, encryption_jwk, signing_thumbprint,
                  encryption_thumbprint, product, revoked_at)
             VALUES ($1, $2, '{\"role\":\"signing\"}', '{\"role\":\"encryption\"}',
                     'sign-' || $1::text, 'encrypt-' || $1::text, 'test-addon',
                     CASE WHEN $3 THEN TIMESTAMPTZ '2026-12-01 00:00:00+00' END)",
        )
        .bind(id)
        .bind(license_id)
        .bind(retired)
        .execute(pool)
        .await
        .unwrap();
    }

    sqlx::query(
        "INSERT INTO auth_v3_results
             (license_id, request_id, payload_hash, operation, response, http_status,
              issued_at, expires_at, retain_until)
         VALUES ($1, 'reset-test-request', decode(repeat('b2', 32), 'hex'), 'auth',
                 'reset-test-encrypted-result', 200, now(), now() + INTERVAL '5 minutes',
                 now() + INTERVAL '10 minutes')",
    )
    .bind(license_id)
    .execute(pool)
    .await
    .unwrap();
}

async fn snapshot(pool: &PgPool, license_id: i32) -> Value {
    sqlx::query_scalar(
        "SELECT jsonb_build_object(
             'license', (SELECT to_jsonb(k) FROM authentication_keys k WHERE k.id = $1),
             'v3_state', (SELECT to_jsonb(s) FROM auth_v3_license_state s WHERE s.license_id = $1),
             'installations', (SELECT jsonb_object_agg(i.id, to_jsonb(i))
                               FROM auth_v3_installations i WHERE i.license_id = $1),
             'replay', (SELECT jsonb_agg(to_jsonb(r) ORDER BY r.request_id)
                         FROM auth_v3_results r WHERE r.license_id = $1),
             'audit', (SELECT jsonb_agg(to_jsonb(a) ORDER BY a.id)
                        FROM security_audit_log a WHERE a.aggregate_id = $1))",
    )
    .bind(license_id)
    .fetch_one(pool)
    .await
    .unwrap()
}

#[tokio::test]
async fn reset_clears_both_bindings_and_preserves_license_and_installation_history() {
    let pool = fresh_pool().await;
    let license = a_key()
        .with_username("License Owner")
        .with_email("owner@example.com")
        .with_remaining(123.5)
        .expired()
        .revoked()
        .insert(&pool)
        .await;
    let sibling = a_key().with_key(&license.key).insert(&pool).await;
    sqlx::query(
        "UPDATE authentication_keys SET rate_limit_updated_at = now(), updated_by = 'reset-admin'
         WHERE id = $1",
    )
    .bind(license.id)
    .execute(&pool)
    .await
    .unwrap();
    enroll(&pool, license.id).await;
    let mut before = snapshot(&pool, license.id).await;
    let sibling_before = snapshot(&pool, sibling.id).await;

    let outcome = reset_license_devices(
        &pool,
        license.id,
        &license.device_id,
        Some("active"),
        "reset-admin",
    )
    .await
    .unwrap();
    assert!(
        matches!(outcome, DeviceResetOutcome::Reset { key, previous_device_id }
        if key == license.key && previous_device_id == license.device_id)
    );

    let after = snapshot(&pool, license.id).await;
    before["license"]["device_id"] = json!("-");
    before["license"]["updated_at"] = after["license"]["updated_at"].clone();
    before["v3_state"]["authorization_epoch"] = json!(8);
    let revoked_at = after["installations"]["active"]["revoked_at"].clone();
    assert!(revoked_at.is_string());
    before["installations"]["active"]["revoked_at"] = revoked_at;
    for field in ["license", "v3_state", "installations", "replay"] {
        assert_eq!(after[field], before[field], "unexpected change in {field}");
    }
    assert_eq!(snapshot(&pool, sibling.id).await, sibling_before);

    let events = after["audit"].as_array().unwrap();
    let reset_event = &events[2];
    assert_eq!(events.len(), 3);
    assert_eq!(reset_event["event_type"], "DeviceBindingsReset");
    assert_eq!(reset_event["actor"], "reset-admin");
    assert_eq!(reset_event["actor_source"], "operator");
    assert_eq!(
        reset_event["payload"],
        json!({"legacy_device_cleared": true, "v3_installation_retired": true})
    );
}

#[tokio::test]
async fn v3_only_reset_advances_epoch_once_even_with_concurrent_requests() {
    let pool = fresh_pool().await;
    let license = an_unclaimed_key().insert(&pool).await;
    enroll(&pool, license.id).await;

    let (first, second) = tokio::join!(
        reset_license_devices(&pool, license.id, "-", Some("active"), "first-admin"),
        reset_license_devices(&pool, license.id, "-", Some("active"), "second-admin"),
    );
    let actor = match (first, second) {
        (Ok(DeviceResetOutcome::Reset { .. }), Err(DeviceResetError::BindingChanged)) => {
            "first-admin"
        }
        (Err(DeviceResetError::BindingChanged), Ok(DeviceResetOutcome::Reset { .. })) => {
            "second-admin"
        }
        _ => panic!("exactly one admin should reset the displayed installation"),
    };

    let after = snapshot(&pool, license.id).await;
    assert_eq!(after["license"]["device_id"], "-");
    assert_eq!(after["license"]["updated_by"], actor);
    assert_eq!(after["v3_state"]["authorization_epoch"], 8);
    assert!(after["installations"]["active"]["revoked_at"].is_string());
    let events = after["audit"].as_array().unwrap();
    assert_eq!(events.len(), 2);
    assert_eq!(events[1]["actor"], actor);
    assert_eq!(
        events[1]["payload"],
        json!({"legacy_device_cleared": false, "v3_installation_retired": true})
    );

    let retry = reset_license_devices(&pool, license.id, "-", None, "reset-admin")
        .await
        .unwrap();
    assert!(matches!(retry, DeviceResetOutcome::AlreadyUnclaimed));
    assert_eq!(snapshot(&pool, license.id).await, after);
}

#[tokio::test]
async fn stale_bindings_and_unclaimed_collision_leave_both_license_rows_intact() {
    let pool = fresh_pool().await;
    let license = a_key().insert(&pool).await;
    let sibling = an_unclaimed_key()
        .with_key(&license.key)
        .insert(&pool)
        .await;
    enroll(&pool, license.id).await;
    let before = snapshot(&pool, license.id).await;
    let sibling_before = snapshot(&pool, sibling.id).await;

    for (device, installation) in [
        ("wrong-device", Some("active")),
        (&*license.device_id, None),
    ] {
        assert!(matches!(
            reset_license_devices(&pool, license.id, device, installation, "reset-admin").await,
            Err(DeviceResetError::BindingChanged)
        ));
    }
    assert!(matches!(
        reset_license_devices(
            &pool,
            license.id,
            &license.device_id,
            Some("active"),
            "reset-admin"
        )
        .await,
        Err(DeviceResetError::UnclaimedConflict)
    ));
    assert_eq!(snapshot(&pool, license.id).await, before);
    assert_eq!(snapshot(&pool, sibling.id).await, sibling_before);
}

#[tokio::test]
async fn failed_reset_audit_rolls_back_all_binding_and_epoch_changes() {
    let pool = fresh_pool().await;
    let license = a_key().insert(&pool).await;
    enroll(&pool, license.id).await;
    let before = snapshot(&pool, license.id).await;

    sqlx::query(
        "ALTER TABLE security_audit_log ADD CONSTRAINT reject_device_reset_test
         CHECK (event_type <> 'DeviceBindingsReset')",
    )
    .execute(&pool)
    .await
    .unwrap();
    let result = reset_license_devices(
        &pool,
        license.id,
        &license.device_id,
        Some("active"),
        "reset-admin",
    )
    .await;
    sqlx::query("ALTER TABLE security_audit_log DROP CONSTRAINT reject_device_reset_test")
        .execute(&pool)
        .await
        .unwrap();

    assert!(matches!(result, Err(DeviceResetError::Database(error))
        if error.as_database_error().and_then(|error| error.constraint())
            == Some("reject_device_reset_test")));
    assert_eq!(snapshot(&pool, license.id).await, before);
}

#[tokio::test]
async fn reset_clears_a_historical_legacy_device_without_v3_state() {
    let pool = fresh_pool().await;
    let license = a_key().with_device("").insert(&pool).await;

    let outcome = reset_license_devices(&pool, license.id, "", None, "reset-admin")
        .await
        .unwrap();
    assert!(
        matches!(outcome, DeviceResetOutcome::Reset { previous_device_id, .. }
        if previous_device_id.is_empty())
    );
    let after = snapshot(&pool, license.id).await;
    assert_eq!(after["license"]["device_id"], "-");
    assert!(after["v3_state"].is_null());
    assert!(after["installations"].is_null());
}
