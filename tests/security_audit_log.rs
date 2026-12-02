//! Security audit history is transactionally coupled to key lifecycle writes.
//! Run against a disposable PostgreSQL instance with --test-threads=1.

#![cfg(feature = "ssr")]

mod common;

use common::{a_key, fresh_pool};
use serde_json::{json, Value};

#[tokio::test]
async fn security_audit_records_lifecycle_changes_without_credentials_or_pii() {
    let pool = fresh_pool().await;
    let seeded = a_key()
        .with_key("klab_security_audit_secret")
        .with_device("security-audit-device")
        .with_username("Private Name")
        .with_email("private@example.com")
        .insert(&pool)
        .await;

    sqlx::query(
        "UPDATE authentication_keys SET deleted_at = NOW(), deleted_by = 'operator-revoke' WHERE id = $1",
    )
    .bind(seeded.id)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "UPDATE authentication_keys SET deleted_at = NULL, deleted_by = NULL, updated_by = 'operator-restore' WHERE id = $1",
    )
    .bind(seeded.id)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "UPDATE authentication_keys SET device_id = 'new-private-device', expired_at = NOW(), updated_by = 'operator-policy' WHERE id = $1",
    )
    .bind(seeded.id)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query("DELETE FROM authentication_keys WHERE id = $1")
        .bind(seeded.id)
        .execute(&pool)
        .await
        .unwrap();

    let rows: Vec<(String, String, String, String, Value)> = sqlx::query_as(
        "SELECT event_type, actor, actor_source, database_role::text, payload FROM security_audit_log WHERE aggregate_id = $1 ORDER BY id",
    )
    .bind(seeded.id)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(rows.len(), 5);
    assert_eq!(rows[0].0, "KeyIssued");
    assert_eq!(rows[0].1, "test");
    assert_eq!(rows[0].2, "created_by");
    assert_eq!(rows[1].0, "KeyRevoked");
    assert_eq!(rows[1].1, "operator-revoke");
    assert_eq!(rows[1].2, "deleted_by");
    assert_eq!(rows[2].0, "KeyUnrevoked");
    assert_eq!(rows[2].1, "operator-restore");
    assert_eq!(rows[2].2, "updated_by");
    assert_eq!(rows[3].0, "KeySecurityChanged");
    assert_eq!(rows[3].1, "operator-policy");
    assert_eq!(
        rows[3].4,
        json!({"changed_fields": ["device_binding", "expiry"]})
    );
    assert_eq!(rows[4].0, "KeyRemoved");
    assert_eq!(rows[4].1, rows[4].3);
    assert_eq!(rows[4].2, "database_role");
    assert!(rows.iter().all(|row| !row.3.is_empty()));

    let serialized = serde_json::to_string(&rows).unwrap();
    for secret in [
        seeded.key.as_str(),
        seeded.device_id.as_str(),
        "new-private-device",
        "Private Name",
        "private@example.com",
    ] {
        assert!(!serialized.contains(secret), "audit exposed {secret}");
    }
}

#[tokio::test]
async fn ordinary_consumes_and_window_resets_do_not_emit_lifecycle_events() {
    let pool = fresh_pool().await;
    let seeded = a_key().insert(&pool).await;

    sqlx::query(
        "UPDATE authentication_keys SET rate_limit_remaining = rate_limit_remaining - 1, rate_limit_updated_at = NOW() WHERE id = $1",
    )
    .bind(seeded.id)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "UPDATE authentication_keys SET rate_limit_remaining = rate_limit_daily, rate_limit_updated_at = NOW() WHERE id = $1",
    )
    .bind(seeded.id)
    .execute(&pool)
    .await
    .unwrap();

    let count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM security_audit_log WHERE aggregate_id = $1")
            .bind(seeded.id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(count, 1, "only creation is a lifecycle event");
}

#[tokio::test]
async fn explicit_quota_reset_is_audited_even_when_quota_is_already_full() {
    let pool = fresh_pool().await;
    let seeded = a_key().insert(&pool).await;

    let mut tx = pool.begin().await.unwrap();
    sqlx::query("SELECT set_config('koentji.security_operation', 'rate_limit_reset', true)")
        .execute(&mut *tx)
        .await
        .unwrap();
    sqlx::query(
        "UPDATE authentication_keys SET rate_limit_remaining = rate_limit_daily, rate_limit_updated_at = NOW(), updated_by = 'operator-reset' WHERE id = $1",
    )
    .bind(seeded.id)
    .execute(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();

    let (actor, payload): (String, Value) = sqlx::query_as(
        "SELECT actor, payload FROM security_audit_log WHERE aggregate_id = $1 AND event_type = 'KeySecurityChanged'",
    )
    .bind(seeded.id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(actor, "operator-reset");
    assert_eq!(payload, json!({"changed_fields": ["quota_reset"]}));

    // The marker is transaction-local and cannot label the next heartbeat.
    sqlx::query(
        "UPDATE authentication_keys SET rate_limit_remaining = rate_limit_remaining - 1 WHERE id = $1",
    )
    .bind(seeded.id)
    .execute(&pool)
    .await
    .unwrap();
    let count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM security_audit_log WHERE aggregate_id = $1")
            .bind(seeded.id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(count, 2);
}

#[tokio::test]
async fn failed_security_audit_insert_rolls_back_the_key_mutation() {
    let pool = fresh_pool().await;
    let seeded = a_key().insert(&pool).await;

    // The temporary failure and its DDL remain in one transaction. Rollback
    // removes the constraint, including when the tested UPDATE aborts it.
    let mut tx = pool.begin().await.unwrap();
    sqlx::query(
        "ALTER TABLE security_audit_log ADD CONSTRAINT security_audit_test_failure CHECK (false) NOT VALID",
    )
    .execute(&mut *tx)
    .await
    .unwrap();
    let error = sqlx::query(
        "UPDATE authentication_keys SET deleted_at = NOW(), deleted_by = 'operator-test' WHERE id = $1",
    )
    .bind(seeded.id)
    .execute(&mut *tx)
    .await
    .expect_err("a security change must not commit without its audit event");
    assert!(error.to_string().contains("security_audit_test_failure"));
    tx.rollback().await.unwrap();

    let revoked: bool =
        sqlx::query_scalar("SELECT deleted_at IS NOT NULL FROM authentication_keys WHERE id = $1")
            .bind(seeded.id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(
        !revoked,
        "revocation rolled back with its missing audit event"
    );

    // Also proves that rollback restored the normal audit path.
    sqlx::query(
        "UPDATE authentication_keys SET deleted_at = NOW(), deleted_by = 'operator-test' WHERE id = $1",
    )
    .bind(seeded.id)
    .execute(&pool)
    .await
    .unwrap();
    let count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM security_audit_log WHERE aggregate_id = $1")
            .bind(seeded.id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(count, 2, "only creation and committed revocation survive");
}
