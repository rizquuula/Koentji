//! Integration tests for
//! [`koentji::infrastructure::postgres::PostgresIssuedKeyRepository`].
//!
//! These hit a real Postgres (the shared test DB the harness sets up)
//! — mocking the DB would defeat the point. Every test calls
//! `reset(&pool)` first so cross-test pollution is impossible.
//!
//! Coverage:
//! - `find` hydrates username/email/window_seconds/expired_at/deleted_at.
//! - `consume_quota` atomically decrements and refuses to go negative.
//! - `consume_quota` under concurrency never oversells.
//! - `claim_unclaimed_key` rebinds a pre-issued `device_id = '-'` row.
//! - `claim_unclaimed_key` returns `None` for a plain unknown key.
//! - `claim_unclaimed_key` returns `None` for the retired `FREE_TRIAL`
//!   marker — no key is ever auto-provisioned.
//! - Admin verbs: `issue_key`, `revoke_key`, `reassign_device`,
//!   `reset_rate_limit`, `extend_expiration` — each on the happy path,
//!   the unknown-id branch, and (where relevant) the idempotent branch.

#![cfg(feature = "ssr")]

mod common;

use chrono::{DateTime, Duration, Utc};
use koentji::domain::authentication::{
    AuthKey, ConsumeOutcome, DenialReason, DeviceId, IssueKeyCommand, IssuedKeyId,
    IssuedKeyRepository, RateLimitAmount, RateLimitUsage, SubscriptionName,
};
use koentji::infrastructure::postgres::PostgresIssuedKeyRepository;
use std::sync::Arc;

use common::{a_key, fresh_pool};

fn now() -> DateTime<Utc> {
    Utc::now()
}

fn repo(pool: sqlx::PgPool) -> PostgresIssuedKeyRepository {
    PostgresIssuedKeyRepository::new(pool)
}

fn auth_key(s: &str) -> AuthKey {
    AuthKey::parse(s.to_string()).expect("valid test key")
}

fn device(s: &str) -> DeviceId {
    DeviceId::parse(s.to_string()).expect("valid test device")
}

fn usage(n: f64) -> RateLimitUsage {
    RateLimitUsage::new(n).expect("non-negative usage")
}

/// The default `a_key()` insert leaves `rate_limit_updated_at` NULL,
/// which the consume SQL treats as "window has elapsed" → reset. For
/// tests that want the within-window branch, stamp a recent timestamp.
async fn stamp_updated_now(pool: &sqlx::PgPool, id: i32) {
    sqlx::query("UPDATE authentication_keys SET rate_limit_updated_at = NOW() WHERE id = $1")
        .bind(id)
        .execute(pool)
        .await
        .expect("stamp updated_at");
}

#[tokio::test]
async fn find_returns_none_for_an_unknown_key() {
    let pool = fresh_pool().await;
    let r = repo(pool.clone());

    let found = r
        .find(&auth_key("no_such_key"), &device("no_such_device"))
        .await
        .expect("find must not error");
    assert!(found.is_none());
}

#[tokio::test]
async fn find_hydrates_identity_and_ledger_fields() {
    let pool = fresh_pool().await;
    let inserted = a_key()
        .with_key("klab_find_id")
        .with_device("dev-find")
        .with_rate_limit(100.0)
        .with_remaining(37.0)
        .with_username("alice")
        .with_email("alice@example.com")
        .insert(&pool)
        .await;

    let r = repo(pool.clone());
    let snap = r
        .find(&auth_key(&inserted.key), &device(&inserted.device_id))
        .await
        .expect("find must not error")
        .expect("key exists");

    assert_eq!(snap.key.as_str(), "klab_find_id");
    assert_eq!(snap.device_id.as_str(), "dev-find");
    assert_eq!(snap.rate_limit.daily.value(), 100.0);
    assert_eq!(snap.rate_limit.remaining.value(), 37.0);
    assert_eq!(snap.username.as_deref(), Some("alice"));
    assert_eq!(snap.email.as_deref(), Some("alice@example.com"));
    assert!(snap.revoked_at.is_none());
}

#[tokio::test]
async fn find_treats_a_revoked_key_as_revoked_not_missing() {
    let pool = fresh_pool().await;
    let inserted = a_key()
        .with_key("klab_revoked")
        .with_device("dev-revoked")
        .revoked()
        .insert(&pool)
        .await;

    let r = repo(pool.clone());
    let snap = r
        .find(&auth_key(&inserted.key), &device(&inserted.device_id))
        .await
        .expect("find must not error")
        .expect("revoked row still hydrates");
    assert!(snap.revoked_at.is_some());
}

#[tokio::test]
async fn find_uses_daily_window_when_no_interval_linked() {
    let pool = fresh_pool().await;
    let inserted = a_key()
        .with_key("klab_default_window")
        .with_device("dev-window")
        .with_interval("daily")
        .insert(&pool)
        .await;

    let r = repo(pool.clone());
    let snap = r
        .find(&auth_key(&inserted.key), &device(&inserted.device_id))
        .await
        .expect("find must not error")
        .expect("key exists");
    assert_eq!(snap.rate_limit.window.as_seconds(), 86_400);
}

#[tokio::test]
async fn consume_quota_allows_and_decrements_within_quota() {
    let pool = fresh_pool().await;
    let inserted = a_key()
        .with_key("klab_consume_1")
        .with_device("dev-consume-1")
        .with_rate_limit(100.0)
        .with_remaining(10.0)
        .insert(&pool)
        .await;
    stamp_updated_now(&pool, inserted.id).await;

    let r = repo(pool.clone());
    let out = r
        .consume_quota(
            &auth_key(&inserted.key),
            &device(&inserted.device_id),
            usage(1.0),
            now(),
        )
        .await
        .expect("consume must not error");

    match out {
        ConsumeOutcome::Allowed { remaining, .. } => assert_eq!(remaining.value(), 9.0),
        ConsumeOutcome::Denied { .. } => panic!("expected Allowed"),
    }
}

#[tokio::test]
async fn consume_quota_allows_exactly_at_the_boundary() {
    // remaining == usage is Allowed — predicate is `>=`. The last slot
    // drains to exactly 0, and the next consume is refused.
    let pool = fresh_pool().await;
    let inserted = a_key()
        .with_key("klab_consume_boundary")
        .with_device("dev-boundary")
        .with_rate_limit(10.0)
        .with_remaining(1.0)
        .insert(&pool)
        .await;
    stamp_updated_now(&pool, inserted.id).await;

    let r = repo(pool.clone());
    let out = r
        .consume_quota(
            &auth_key(&inserted.key),
            &device(&inserted.device_id),
            usage(1.0),
            now(),
        )
        .await
        .expect("consume must not error");

    match out {
        ConsumeOutcome::Allowed { remaining, .. } => assert_eq!(remaining.value(), 0.0),
        ConsumeOutcome::Denied { .. } => panic!("expected Allowed at boundary"),
    }

    let next = r
        .consume_quota(
            &auth_key(&inserted.key),
            &device(&inserted.device_id),
            usage(1.0),
            now(),
        )
        .await
        .expect("consume must not error");
    assert!(matches!(
        next,
        ConsumeOutcome::Denied {
            reason: DenialReason::RateLimitExceeded
        }
    ));
}

#[tokio::test]
async fn consume_quota_resets_when_the_window_has_elapsed() {
    let pool = fresh_pool().await;
    let inserted = a_key()
        .with_key("klab_consume_reset")
        .with_device("dev-reset")
        .with_rate_limit(10.0)
        .with_remaining(0.0)
        .insert(&pool)
        .await;

    sqlx::query("UPDATE authentication_keys SET rate_limit_updated_at = $1 WHERE id = $2")
        .bind(Utc::now() - Duration::days(2))
        .bind(inserted.id)
        .execute(&pool)
        .await
        .expect("nudge timestamp");

    let r = repo(pool.clone());
    let out = r
        .consume_quota(
            &auth_key(&inserted.key),
            &device(&inserted.device_id),
            usage(1.0),
            now(),
        )
        .await
        .expect("consume must not error");

    match out {
        ConsumeOutcome::Allowed { remaining, .. } => assert_eq!(remaining.value(), 9.0),
        ConsumeOutcome::Denied { .. } => panic!("expected reset + Allowed"),
    }
}

#[tokio::test]
async fn consume_quota_never_oversells_under_concurrency() {
    // A classic read-modify-write leak would let 21 spawned consumers
    // race past remaining==20 — the atomic UPDATE with `>=` ensures
    // exactly 20 Allowed and the surplus refused.
    let pool = fresh_pool().await;
    let inserted = a_key()
        .with_key("klab_consume_race")
        .with_device("dev-race")
        .with_rate_limit(20.0)
        .with_remaining(20.0)
        .insert(&pool)
        .await;
    stamp_updated_now(&pool, inserted.id).await;
    let r = Arc::new(repo(pool.clone()));

    let mut handles = Vec::new();
    for _ in 0..21 {
        let r = r.clone();
        let k = inserted.key.clone();
        let d = inserted.device_id.clone();
        handles.push(tokio::spawn(async move {
            r.consume_quota(&auth_key(&k), &device(&d), usage(1.0), now())
                .await
                .expect("consume must not error")
        }));
    }

    let mut allowed = 0;
    for h in handles {
        if matches!(h.await.unwrap(), ConsumeOutcome::Allowed { .. }) {
            allowed += 1;
        }
    }
    // Predicate `>=`: all 20 starting slots are consumable, so
    // exactly 20 attempts win and the 21st is refused.
    assert_eq!(allowed, 20);

    let (final_remaining,): (f64,) =
        sqlx::query_as("SELECT rate_limit_remaining FROM authentication_keys WHERE id = $1")
            .bind(inserted.id)
            .fetch_one(&pool)
            .await
            .expect("read back");
    assert_eq!(final_remaining, 0.0);
}

#[tokio::test]
async fn consume_quota_denies_when_usage_exceeds_daily() {
    let pool = fresh_pool().await;
    let inserted = a_key()
        .with_key("klab_consume_usage_gt_daily")
        .with_device("dev-usage-gt-daily")
        .with_rate_limit(5.0)
        .insert(&pool)
        .await;
    stamp_updated_now(&pool, inserted.id).await;

    let r = repo(pool.clone());
    let out = r
        .consume_quota(
            &auth_key(&inserted.key),
            &device(&inserted.device_id),
            usage(6.0),
            now(),
        )
        .await
        .expect("consume must not error");

    assert!(matches!(
        out,
        ConsumeOutcome::Denied {
            reason: DenialReason::RateLimitExceeded
        }
    ));
}

#[tokio::test]
async fn claim_unclaimed_key_denies_the_retired_free_trial_marker() {
    // Free trials are gone: `FREE_TRIAL` is now just another unknown
    // key. Nothing is auto-provisioned, so the use case denies with
    // `DenialReason::UnknownKey`.
    let pool = fresh_pool().await;
    let r = repo(pool.clone());

    let out = r
        .claim_unclaimed_key(&auth_key("FREE_TRIAL"), &device("dev-new-trial"))
        .await
        .expect("claim must not error");

    assert!(out.is_none(), "the marker must no longer provision a key");

    let (count,): (i64,) =
        sqlx::query_as("SELECT COUNT(*) FROM authentication_keys WHERE key = $1")
            .bind("FREE_TRIAL")
            .fetch_one(&pool)
            .await
            .expect("count");
    assert_eq!(count, 0, "no row may be inserted for the marker");
}

#[tokio::test]
async fn claim_unclaimed_key_rebinds_a_pre_issued_key() {
    // Admin-issued "pre-bound" row sits with device_id='-'; the first
    // device to call in claims it by rebinding.
    let pool = fresh_pool().await;
    let _ = a_key()
        .with_key("klab_preissued_42")
        .with_device("-")
        .insert(&pool)
        .await;

    let r = repo(pool.clone());
    let out = r
        .claim_unclaimed_key(&auth_key("klab_preissued_42"), &device("dev-new-owner"))
        .await
        .expect("claim must not error")
        .expect("rebind returns a fresh snapshot");

    assert_eq!(out.device_id.as_str(), "dev-new-owner");

    // Only one row for that key — device_id='-' is gone.
    let (count,): (i64,) =
        sqlx::query_as("SELECT COUNT(*) FROM authentication_keys WHERE key = $1")
            .bind("klab_preissued_42")
            .fetch_one(&pool)
            .await
            .expect("count");
    assert_eq!(count, 1);
}

#[tokio::test]
async fn claim_unclaimed_key_returns_none_for_an_unknown_key() {
    let pool = fresh_pool().await;
    let r = repo(pool.clone());

    let out = r
        .claim_unclaimed_key(&auth_key("klab_nope"), &device("dev-nope"))
        .await
        .expect("claim must not error");

    assert!(out.is_none());
}

// ---- Admin verbs (Phase 2.1–2.3) ------------------------------------------

fn issue_command(key: &str, device_s: &str, daily: f64) -> IssueKeyCommand {
    IssueKeyCommand {
        key: auth_key(key),
        device: device(device_s),
        subscription: Some(SubscriptionName::parse("free".to_string()).unwrap()),
        subscription_type_id: None,
        rate_limit_daily: RateLimitAmount::new(daily).expect("positive daily"),
        rate_limit_interval_id: None,
        username: Some("ada".to_string()),
        email: Some("ada@example.com".to_string()),
        expired_at: None,
        issued_by: "test-admin".to_string(),
    }
}

#[tokio::test]
async fn issue_key_inserts_and_returns_aggregate() {
    let pool = fresh_pool().await;
    let r = repo(pool.clone());

    let issued = r
        .issue_key(issue_command("klab_issued_1", "dev-issued-1", 100.0))
        .await
        .expect("issue must not error");

    assert_eq!(issued.key.as_str(), "klab_issued_1");
    assert_eq!(issued.device_id.as_str(), "dev-issued-1");
    assert_eq!(issued.rate_limit.daily.value(), 100.0);
    assert_eq!(issued.username.as_deref(), Some("ada"));
    assert_eq!(issued.email.as_deref(), Some("ada@example.com"));
    assert!(issued.revoked_at.is_none());
    assert_eq!(
        issued.subscription.as_ref().map(|s| s.as_str()),
        Some("free")
    );
}

#[tokio::test]
async fn issue_key_defaults_remaining_to_daily() {
    let pool = fresh_pool().await;
    let r = repo(pool.clone());

    let issued = r
        .issue_key(issue_command(
            "klab_issued_remaining",
            "dev-remaining",
            250.0,
        ))
        .await
        .expect("issue must not error");

    // Freshly issued rows start the window with full quota.
    assert_eq!(issued.rate_limit.remaining.value(), 250.0);
    assert_eq!(issued.rate_limit.daily.value(), 250.0);
}

#[tokio::test]
async fn revoke_key_soft_deletes_and_returns_key_device() {
    let pool = fresh_pool().await;
    let inserted = a_key()
        .with_key("klab_revoke_me")
        .with_device("dev-revoke-me")
        .insert(&pool)
        .await;

    let r = repo(pool.clone());
    let out = r
        .revoke_key(IssuedKeyId::new(inserted.id), "test-admin")
        .await
        .expect("revoke must not error")
        .expect("row matched");

    assert_eq!(out.0.as_str(), "klab_revoke_me");
    assert_eq!(out.1.as_str(), "dev-revoke-me");

    let snap = r
        .find(&auth_key("klab_revoke_me"), &device("dev-revoke-me"))
        .await
        .expect("find must not error")
        .expect("row exists (soft-deleted)");
    assert!(snap.revoked_at.is_some());
}

#[tokio::test]
async fn revoke_key_is_idempotent_and_preserves_original_timestamp() {
    // Calling revoke twice must not bump `deleted_at` — a second admin
    // click during a slow network round-trip shouldn't rewrite history.
    let pool = fresh_pool().await;
    let inserted = a_key()
        .with_key("klab_idempotent")
        .with_device("dev-idempotent")
        .insert(&pool)
        .await;

    let r = repo(pool.clone());

    r.revoke_key(IssuedKeyId::new(inserted.id), "admin-1")
        .await
        .expect("first revoke")
        .expect("row matched");
    let first_deleted_at: Option<DateTime<Utc>> =
        sqlx::query_scalar("SELECT deleted_at FROM authentication_keys WHERE id = $1")
            .bind(inserted.id)
            .fetch_one(&pool)
            .await
            .expect("snapshot first timestamp");
    let first = first_deleted_at.expect("first revoke stamped deleted_at");

    // Second call still returns Some — the caller can re-evict its cache.
    let out = r
        .revoke_key(IssuedKeyId::new(inserted.id), "admin-2")
        .await
        .expect("second revoke")
        .expect("row still matches");
    assert_eq!(out.0.as_str(), "klab_idempotent");

    let second_deleted_at: Option<DateTime<Utc>> =
        sqlx::query_scalar("SELECT deleted_at FROM authentication_keys WHERE id = $1")
            .bind(inserted.id)
            .fetch_one(&pool)
            .await
            .expect("snapshot second timestamp");
    assert_eq!(
        second_deleted_at.expect("still revoked"),
        first,
        "deleted_at must be preserved across idempotent revokes",
    );
}

#[tokio::test]
async fn revoke_key_returns_none_for_an_unknown_id() {
    let pool = fresh_pool().await;
    let r = repo(pool.clone());

    let out = r
        .revoke_key(IssuedKeyId::new(9_999_999), "test-admin")
        .await
        .expect("revoke must not error");
    assert!(out.is_none());
}

#[tokio::test]
async fn unrevoke_key_clears_deleted_columns() {
    let pool = fresh_pool().await;
    let inserted = a_key()
        .with_key("klab_unrevoke_me")
        .with_device("dev-unrevoke-me")
        .revoked()
        .insert(&pool)
        .await;

    let r = repo(pool.clone());
    let out = r
        .unrevoke_key(IssuedKeyId::new(inserted.id), "test-admin")
        .await
        .expect("unrevoke must not error")
        .expect("row matched");

    assert_eq!(out.0.as_str(), "klab_unrevoke_me");
    assert_eq!(out.1.as_str(), "dev-unrevoke-me");

    // deleted_at / deleted_by are both cleared; the row hydrates active.
    let (deleted_at, deleted_by): (Option<DateTime<Utc>>, Option<String>) =
        sqlx::query_as("SELECT deleted_at, deleted_by FROM authentication_keys WHERE id = $1")
            .bind(inserted.id)
            .fetch_one(&pool)
            .await
            .expect("snapshot deleted columns");
    assert!(deleted_at.is_none(), "deleted_at cleared");
    assert!(deleted_by.is_none(), "deleted_by cleared");

    let snap = r
        .find(&auth_key("klab_unrevoke_me"), &device("dev-unrevoke-me"))
        .await
        .expect("find must not error")
        .expect("row exists (active)");
    assert!(
        snap.revoked_at.is_none(),
        "unrevoked row is no longer revoked"
    );
}

#[tokio::test]
async fn unrevoke_key_is_idempotent_on_active_key() {
    // Unrevoking a never-revoked (active) key is a harmless no-op that
    // still returns the row so the caller can re-evict its cache.
    let pool = fresh_pool().await;
    let inserted = a_key()
        .with_key("klab_already_active")
        .with_device("dev-already-active")
        .insert(&pool)
        .await;

    let r = repo(pool.clone());
    let out = r
        .unrevoke_key(IssuedKeyId::new(inserted.id), "test-admin")
        .await
        .expect("unrevoke must not error")
        .expect("row still matches");
    assert_eq!(out.0.as_str(), "klab_already_active");

    let deleted_at: Option<DateTime<Utc>> =
        sqlx::query_scalar("SELECT deleted_at FROM authentication_keys WHERE id = $1")
            .bind(inserted.id)
            .fetch_one(&pool)
            .await
            .expect("snapshot deleted_at");
    assert!(deleted_at.is_none(), "still active after no-op unrevoke");
}

#[tokio::test]
async fn unrevoke_key_returns_none_for_unknown_id() {
    let pool = fresh_pool().await;
    let r = repo(pool.clone());

    let out = r
        .unrevoke_key(IssuedKeyId::new(9_999_999), "test-admin")
        .await
        .expect("unrevoke must not error");
    assert!(out.is_none());
}

#[tokio::test]
async fn reassign_device_returns_previous_and_current_devices() {
    let pool = fresh_pool().await;
    let inserted = a_key()
        .with_key("klab_reassign")
        .with_device("dev-before")
        .insert(&pool)
        .await;

    let r = repo(pool.clone());
    let out = r
        .reassign_device(
            IssuedKeyId::new(inserted.id),
            &device("dev-after"),
            "test-admin",
        )
        .await
        .expect("reassign must not error")
        .expect("row matched");

    assert_eq!(out.key.as_str(), "klab_reassign");
    assert_eq!(out.previous_device.as_str(), "dev-before");
    assert_eq!(out.current_device.as_str(), "dev-after");

    // The moved row really did move.
    let (device_row,): (String,) =
        sqlx::query_as("SELECT device_id FROM authentication_keys WHERE id = $1")
            .bind(inserted.id)
            .fetch_one(&pool)
            .await
            .expect("row exists");
    assert_eq!(device_row, "dev-after");
}

#[tokio::test]
async fn reassign_device_returns_none_for_an_unknown_id() {
    let pool = fresh_pool().await;
    let r = repo(pool.clone());

    let out = r
        .reassign_device(
            IssuedKeyId::new(9_999_999),
            &device("dev-ghost"),
            "test-admin",
        )
        .await
        .expect("reassign must not error");
    assert!(out.is_none());
}

#[tokio::test]
async fn reset_rate_limit_restores_daily_and_stamps_updated_at() {
    let pool = fresh_pool().await;
    let inserted = a_key()
        .with_key("klab_reset")
        .with_device("dev-reset-admin")
        .with_rate_limit(500.0)
        .with_remaining(3.0)
        .insert(&pool)
        .await;

    let r = repo(pool.clone());
    let reset_at = now();
    let out = r
        .reset_rate_limit(IssuedKeyId::new(inserted.id), reset_at, "test-admin")
        .await
        .expect("reset must not error")
        .expect("row matched");

    assert_eq!(out.0.as_str(), "klab_reset");
    assert_eq!(out.1.as_str(), "dev-reset-admin");

    let (remaining, updated_at): (f64, Option<DateTime<Utc>>) = sqlx::query_as(
        "SELECT rate_limit_remaining, rate_limit_updated_at FROM authentication_keys WHERE id = $1",
    )
    .bind(inserted.id)
    .fetch_one(&pool)
    .await
    .expect("row exists");
    assert_eq!(remaining, 500.0);
    let stamped = updated_at.expect("updated_at stamped");
    assert!(
        (stamped - reset_at).num_seconds().abs() < 2,
        "updated_at should be close to the reset moment",
    );
}

#[tokio::test]
async fn reset_rate_limit_returns_none_for_an_unknown_id() {
    let pool = fresh_pool().await;
    let r = repo(pool.clone());

    let out = r
        .reset_rate_limit(IssuedKeyId::new(9_999_999), now(), "test-admin")
        .await
        .expect("reset must not error");
    assert!(out.is_none());
}

#[tokio::test]
async fn extend_expiration_sets_and_clears_expiry() {
    let pool = fresh_pool().await;
    let inserted = a_key()
        .with_key("klab_extend")
        .with_device("dev-extend")
        .insert(&pool)
        .await;

    let r = repo(pool.clone());
    let new_expiry = Utc::now() + Duration::days(30);

    let out = r
        .extend_expiration(
            IssuedKeyId::new(inserted.id),
            Some(new_expiry),
            "test-admin",
        )
        .await
        .expect("extend must not error")
        .expect("row matched");
    assert_eq!(out.0.as_str(), "klab_extend");

    let (expired_at,): (Option<DateTime<Utc>>,) =
        sqlx::query_as("SELECT expired_at FROM authentication_keys WHERE id = $1")
            .bind(inserted.id)
            .fetch_one(&pool)
            .await
            .expect("row exists");
    let set = expired_at.expect("expired_at is now set");
    assert!(
        (set - new_expiry).num_seconds().abs() < 2,
        "expired_at should match the requested value",
    );

    // Clearing with None should null it back out.
    r.extend_expiration(IssuedKeyId::new(inserted.id), None, "test-admin")
        .await
        .expect("clear must not error")
        .expect("row matched");
    let (cleared,): (Option<DateTime<Utc>>,) =
        sqlx::query_as("SELECT expired_at FROM authentication_keys WHERE id = $1")
            .bind(inserted.id)
            .fetch_one(&pool)
            .await
            .expect("row exists");
    assert!(cleared.is_none(), "clearing expiry should null the column");
}

#[tokio::test]
async fn expired_at_round_trips_the_exact_utc_instant() {
    // The admin form now sends an offset-aware instant already normalized to
    // UTC; guard that a specific `expired_at` stored on a key reads back
    // byte-for-byte, so a local-zone entry lands on the intended instant.
    use chrono::TimeZone;

    let pool = fresh_pool().await;
    let intended = Utc.with_ymd_and_hms(2026, 7, 10, 2, 0, 0).unwrap();
    let inserted = a_key()
        .with_key("klab_expired_roundtrip")
        .with_device("dev-expired-roundtrip")
        .expires_at(intended)
        .insert(&pool)
        .await;

    let (stored,): (Option<DateTime<Utc>>,) =
        sqlx::query_as("SELECT expired_at FROM authentication_keys WHERE id = $1")
            .bind(inserted.id)
            .fetch_one(&pool)
            .await
            .expect("row exists");
    assert_eq!(
        stored.expect("expired_at is set"),
        intended,
        "stored expiry must equal the intended UTC instant exactly",
    );
}

#[tokio::test]
async fn extend_expiration_returns_none_for_an_unknown_id() {
    let pool = fresh_pool().await;
    let r = repo(pool.clone());

    let out = r
        .extend_expiration(IssuedKeyId::new(9_999_999), Some(Utc::now()), "test-admin")
        .await
        .expect("extend must not error");
    assert!(out.is_none());
}

#[tokio::test]
async fn concurrent_same_device_claims_resolve_the_same_binding() {
    let pool = fresh_pool().await;
    let inserted = a_key().with_device("-").insert(&pool).await;
    let repo = Arc::new(repo(pool));
    let barrier = Arc::new(tokio::sync::Barrier::new(8));
    let mut attempts = Vec::new();
    for _ in 0..8 {
        let repo = repo.clone();
        let barrier = barrier.clone();
        let raw_key = inserted.key.clone();
        attempts.push(tokio::spawn(async move {
            barrier.wait().await;
            repo.claim_unclaimed_key(&auth_key(&raw_key), &device("same-device"))
                .await
                .unwrap()
                .unwrap()
                .id
        }));
    }
    for attempt in attempts {
        assert_eq!(attempt.await.unwrap().value(), inserted.id);
    }
}
