use leptos::prelude::*;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum AnalyticsRange {
    Last24h,
    Last7d,
    Last30d,
}

impl AnalyticsRange {
    /// Total window length in seconds.
    pub fn range_seconds(self) -> u32 {
        match self {
            AnalyticsRange::Last24h => 86_400,
            AnalyticsRange::Last7d => 604_800,
            AnalyticsRange::Last30d => 2_592_000,
        }
    }
}

/// Bucket resolution the admin picks independently of the window. The window
/// (`AnalyticsRange`) says *how far back* to look; the granularity says *how
/// coarse* each bucket is. A silly pairing (minutely over 30 days) is reined
/// in by [`effective_bucket_seconds`] rather than rejected.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum TimeGranularity {
    Minutely,
    Hourly,
    Daily,
    Weekly,
    Monthly,
}

/// Standard bucket sizes in ascending order — the ladder `effective_bucket_seconds`
/// climbs when a finer granularity would blow past [`MAX_BUCKETS`]. A "month"
/// is the conventional 30-day approximation (matches `Last30d`'s span).
const GRANULARITY_STEPS: [u32; 5] = [60, 3_600, 86_400, 604_800, 2_592_000];

/// Hard cap on buckets per chart. Past this the x-axis is an unreadable smear
/// and the densify loop balloons, so a too-fine granularity is coerced up to
/// the next standard step until the window fits. 1500 keeps the existing
/// 24h-minutely view (1440 buckets) intact.
pub const MAX_BUCKETS: u32 = 1500;

impl TimeGranularity {
    /// Every variant, smallest first — drives the selector's option list.
    pub const ALL: [TimeGranularity; 5] = [
        TimeGranularity::Minutely,
        TimeGranularity::Hourly,
        TimeGranularity::Daily,
        TimeGranularity::Weekly,
        TimeGranularity::Monthly,
    ];

    /// Requested bucket size in seconds, *before* clamping to the window.
    pub fn bucket_seconds(self) -> u32 {
        match self {
            TimeGranularity::Minutely => 60,
            TimeGranularity::Hourly => 3_600,
            TimeGranularity::Daily => 86_400,
            TimeGranularity::Weekly => 604_800,
            TimeGranularity::Monthly => 2_592_000,
        }
    }

    /// Human label for the dropdown.
    pub fn label(self) -> &'static str {
        match self {
            TimeGranularity::Minutely => "Minutely",
            TimeGranularity::Hourly => "Hourly",
            TimeGranularity::Daily => "Daily",
            TimeGranularity::Weekly => "Weekly",
            TimeGranularity::Monthly => "Monthly",
        }
    }

    /// Stable string for the `<option value>` round-trip (HTML values are
    /// always strings).
    pub fn as_value(self) -> &'static str {
        match self {
            TimeGranularity::Minutely => "minutely",
            TimeGranularity::Hourly => "hourly",
            TimeGranularity::Daily => "daily",
            TimeGranularity::Weekly => "weekly",
            TimeGranularity::Monthly => "monthly",
        }
    }

    /// Inverse of [`as_value`]; unknown strings fall back to `Hourly`.
    pub fn from_value(s: &str) -> TimeGranularity {
        match s {
            "minutely" => TimeGranularity::Minutely,
            "daily" => TimeGranularity::Daily,
            "weekly" => TimeGranularity::Weekly,
            "monthly" => TimeGranularity::Monthly,
            _ => TimeGranularity::Hourly,
        }
    }
}

/// Effective bucket size for a (window, granularity) pair. Starts at the
/// requested granularity and climbs `GRANULARITY_STEPS` until the window holds
/// at most [`MAX_BUCKETS`] buckets, so e.g. "30 days, minutely" (43 200 buckets)
/// becomes hourly rather than an unreadable line. Pure — unit-tested without a DB.
pub fn effective_bucket_seconds(range: AnalyticsRange, granularity: TimeGranularity) -> u32 {
    let requested = granularity.bucket_seconds();
    let range_secs = range.range_seconds();
    // Walk the ladder from the requested step up; take the first that fits the
    // cap. If none fits (absurdly wide window), the coarsest step wins.
    let mut chosen = *GRANULARITY_STEPS.last().expect("ladder is non-empty");
    for &step in GRANULARITY_STEPS.iter() {
        // Skip steps strictly finer than the requested granularity — we only
        // ever coerce coarser, never finer.
        if step < requested {
            continue;
        }
        chosen = step;
        if range_secs / step <= MAX_BUCKETS {
            break;
        }
    }
    chosen
}

/// The granularity actually rendered after clamping — what the UI shows in its
/// "coerced to …" note. Maps the effective bucket size back onto a variant.
pub fn effective_granularity(
    range: AnalyticsRange,
    granularity: TimeGranularity,
) -> TimeGranularity {
    // Exhaustive over `GRANULARITY_STEPS` so adding a step without a matching
    // arm here is a loud `unreachable!` at runtime rather than a silently wrong
    // "Monthly" label.
    match effective_bucket_seconds(range, granularity) {
        60 => TimeGranularity::Minutely,
        3_600 => TimeGranularity::Hourly,
        86_400 => TimeGranularity::Daily,
        604_800 => TimeGranularity::Weekly,
        2_592_000 => TimeGranularity::Monthly,
        other => unreachable!("effective_bucket_seconds returned a non-ladder value: {other}"),
    }
}

/// One time bucket of traffic: allowed + denied counts. The stack top
/// (allowed + denied) is the total request volume for the bucket.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TrafficBucket {
    pub ts_unix_ms: i64,
    pub allowed: u64,
    pub denied: u64,
}

/// One time bucket of latency percentiles in milliseconds, aligned to the
/// same bucket boundaries as `TrafficBucket`. Each percentile is `Option`
/// because a bucket with no events is a *gap*, not zero latency — a
/// zero-filled latency line would lie. The chart spans these gaps as breaks.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LatencyBucket {
    pub ts_unix_ms: i64,
    pub p50_ms: Option<f64>,
    pub p95_ms: Option<f64>,
    pub p99_ms: Option<f64>,
}

/// One slice of the denial breakdown: a `denial_reason` and how many denials
/// carried it in the window. Allowed events carry an empty `denial_reason`,
/// so this only ever holds the genuine denial reasons.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DenialReasonCount {
    pub reason: String,
    pub count: u64,
}

/// One row of the busiest-keys table: a key's request volume, denials, and
/// the unix-seconds timestamp of its most recent event in the window.
/// `username` comes from Postgres so the admin reads *whose* traffic this is
/// rather than an opaque key; `None` when the key is unnamed or deleted.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct KeyTrafficRow {
    pub auth_key: String,
    pub username: Option<String>,
    pub requests: u64,
    pub denied: u64,
    pub last_seen_unix: i64,
}

/// One row of the quota-pressure table: a key's latest authoritative
/// `remaining` (from ClickHouse) paired with its full per-window `limit` and
/// owning `username` (both from Postgres). Both are `None` when the key no
/// longer exists in Postgres (deleted but still has events in the ClickHouse
/// window); `username` is also `None` for a key that was never named.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct QuotaPressureRow {
    pub auth_key: String,
    pub username: Option<String>,
    pub remaining: f64,
    pub limit: Option<f64>,
}

/// One time bucket of rate-limit usage consumed, summed across all or a single
/// key. Aligned to the same `bucket_seconds` grid as traffic buckets.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct UsageBucket {
    pub ts_unix_ms: i64,
    pub usage: f64,
}

/// One key-picker entry, with a numeric filter id, a safe key label, and an
/// optional owner name. The key label is masked or derived from the id.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct UsageKeyOption {
    pub auth_key_id: i64,
    pub auth_key: String,
    pub username: Option<String>,
}

#[cfg(any(feature = "ssr", feature = "mock", test))]
impl UsageKeyOption {
    pub(crate) fn from_stored_key(auth_key_id: i64, key: &str, username: Option<String>) -> Self {
        // Reveal at most five leading and four trailing characters. Keys too
        // short to hide at least eight characters use the id label instead.
        let len = key.chars().count();
        let auth_key = if len >= 17 {
            let prefix: String = key.chars().take(5).collect();
            let suffix: String = key.chars().skip(len - 4).collect();
            format!("{prefix}…{suffix}")
        } else {
            format!("key:{auth_key_id}")
        };
        Self {
            auth_key_id,
            auth_key,
            username,
        }
    }
}

#[cfg(any(feature = "ssr", feature = "mock"))]
pub(crate) const USAGE_KEY_SEARCH_LIMIT: usize = 20;

#[cfg(any(feature = "ssr", feature = "mock"))]
pub(crate) fn usage_key_search_term(query: &str) -> Option<&str> {
    let term = query.trim();
    // The key and username columns both hold at most 255 characters.
    (!term.is_empty() && term.chars().take(256).count() <= 255 && !term.contains('\0'))
        .then_some(term)
}

#[cfg(any(feature = "ssr", feature = "mock"))]
pub(crate) fn usage_key_search_id(term: &str) -> Option<i32> {
    let id = term.strip_prefix('#')?;
    if !id.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    id.parse().ok()
}

/// Payload returned by `get_rate_limit_usage`. Carries the densified usage
/// buckets for the requested window/key combination plus the list of keys that
/// had any traffic in the window (for the filter dropdown).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RateLimitUsageSnapshot {
    pub buckets: Vec<UsageBucket>,
    pub available_keys: Vec<UsageKeyOption>,
    /// Effective bucket size these buckets are aligned to (after clamping).
    /// Carried on the snapshot so the chart labels itself from the same value
    /// the data was bucketed with, rather than recomputing it client-side.
    pub bucket_secs: u32,
}

/// Window-wide rollup for the summary stat cards. `p95_us` is `Option`
/// because an empty window has no latency to report (renders "—").
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct WindowSummary {
    pub total: u64,
    pub denied: u64,
    pub p95_us: Option<f64>,
    pub unique_keys: u64,
    pub unique_devices: u64,
}

/// Densify usage sums to the same `bucket_seconds`-aligned grid as traffic,
/// filling missing buckets with `usage: 0.0`. Unlike latency, a bucket with
/// no events genuinely consumed zero units, so 0.0 is correct (not a gap).
///
/// Pure: no ClickHouse, no async — unit-tested under plain `cargo test`.
pub fn fill_missing_usage_buckets(
    queried: &[UsageBucket],
    now_unix_ms: i64,
    range: AnalyticsRange,
    bucket_secs: u32,
) -> Vec<UsageBucket> {
    let bucket_ms = bucket_secs as i64 * 1000;
    let range_ms = range.range_seconds() as i64 * 1000;

    let last_bucket = (now_unix_ms / bucket_ms) * bucket_ms;
    let first_bucket = ((now_unix_ms - range_ms) / bucket_ms) * bucket_ms;

    let mut lookup = std::collections::HashMap::new();
    for b in queried {
        lookup.insert(b.ts_unix_ms, b.usage);
    }

    let mut out = Vec::new();
    let mut ts = first_bucket;
    while ts <= last_bucket {
        let usage = lookup.get(&ts).copied().unwrap_or(0.0);
        out.push(UsageBucket {
            ts_unix_ms: ts,
            usage,
        });
        ts += bucket_ms;
    }
    out
}

/// Microseconds → milliseconds for display. Pure (TDD'd) so the conversion
/// lives in one tested place rather than scattered across the wire layer.
pub fn micros_to_millis(micros: f64) -> f64 {
    micros / 1000.0
}

/// Data-only analytics payload. The UI renders it client-side via Chart.js;
/// no server-rendered SVG. Grows in later milestones (more panels).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AnalyticsSnapshot {
    pub traffic: Vec<TrafficBucket>,
    pub latency: Vec<LatencyBucket>,
    pub denial_reasons: Vec<DenialReasonCount>,
    pub busiest_keys: Vec<KeyTrafficRow>,
    pub quota_pressure: Vec<QuotaPressureRow>,
    pub summary: WindowSummary,
    /// Effective bucket size the traffic/latency grids are aligned to (after
    /// clamping). Lets the chart format its x-axis from the same value the data
    /// was bucketed with — no client-side recompute that could drift.
    pub bucket_secs: u32,
}

/// Fill `bucket_seconds`-aligned gaps so sparse traffic doesn't render a
/// misleading chart. `queried` holds only the buckets that had events;
/// `now_unix_ms` is the window end. Every aligned bucket from window start
/// (`now - range_seconds`, snapped down to a bucket boundary) through the
/// `now` bucket is emitted, with missing ones as `{ allowed: 0, denied: 0 }`.
///
/// Pure: no ClickHouse, no async — unit-tested under plain `cargo test`.
pub fn fill_missing_buckets(
    queried: &[TrafficBucket],
    now_unix_ms: i64,
    range: AnalyticsRange,
    bucket_secs: u32,
) -> Vec<TrafficBucket> {
    let bucket_ms = bucket_secs as i64 * 1000;
    let range_ms = range.range_seconds() as i64 * 1000;

    // Snap both ends down to a bucket boundary, mirroring ClickHouse's
    // `toStartOfInterval` so queried timestamps land on these slots exactly.
    let last_bucket = (now_unix_ms / bucket_ms) * bucket_ms;
    let first_bucket = ((now_unix_ms - range_ms) / bucket_ms) * bucket_ms;

    let mut lookup = std::collections::HashMap::new();
    for b in queried {
        lookup.insert(b.ts_unix_ms, (b.allowed, b.denied));
    }

    let mut out = Vec::new();
    let mut ts = first_bucket;
    while ts <= last_bucket {
        let (allowed, denied) = lookup.get(&ts).copied().unwrap_or((0, 0));
        out.push(TrafficBucket {
            ts_unix_ms: ts,
            allowed,
            denied,
        });
        ts += bucket_ms;
    }
    out
}

/// Densify latency percentiles to the same `bucket_seconds`-aligned grid as
/// traffic, but missing buckets stay `None` rather than zero: a gap in the
/// latency line is honest about "no traffic", whereas a 0ms point would
/// imply impossibly fast requests. `queried` holds only buckets with events.
///
/// Pure: no ClickHouse, no async — unit-tested under plain `cargo test`.
pub fn fill_missing_latency_buckets(
    queried: &[LatencyBucket],
    now_unix_ms: i64,
    range: AnalyticsRange,
    bucket_secs: u32,
) -> Vec<LatencyBucket> {
    let bucket_ms = bucket_secs as i64 * 1000;
    let range_ms = range.range_seconds() as i64 * 1000;

    let last_bucket = (now_unix_ms / bucket_ms) * bucket_ms;
    let first_bucket = ((now_unix_ms - range_ms) / bucket_ms) * bucket_ms;

    let mut lookup = std::collections::HashMap::new();
    for b in queried {
        lookup.insert(b.ts_unix_ms, (b.p50_ms, b.p95_ms, b.p99_ms));
    }

    let mut out = Vec::new();
    let mut ts = first_bucket;
    while ts <= last_bucket {
        let (p50_ms, p95_ms, p99_ms) = lookup.get(&ts).copied().unwrap_or((None, None, None));
        out.push(LatencyBucket {
            ts_unix_ms: ts,
            p50_ms,
            p95_ms,
            p99_ms,
        });
        ts += bucket_ms;
    }
    out
}

#[cfg(feature = "ssr")]
#[derive(clickhouse::Row, serde::Deserialize)]
struct TrafficRow {
    ts_unix_ms: i64,
    allowed: u64,
    denied: u64,
}

#[cfg(feature = "ssr")]
#[derive(clickhouse::Row, serde::Deserialize)]
struct LatencyRow {
    ts_unix_ms: i64,
    p50_us: f64,
    p95_us: f64,
    p99_us: f64,
}

#[cfg(feature = "ssr")]
#[derive(clickhouse::Row, serde::Deserialize)]
struct DenialReasonRow {
    denial_reason: String,
    count: u64,
}

/// `clickhouse::Row` decodes RowBinary *positionally*, so this field order must
/// mirror the SELECT list of the busiest-keys query exactly.
#[cfg(feature = "ssr")]
#[derive(clickhouse::Row, serde::Deserialize)]
struct BusiestKeyRow {
    auth_key: String,
    auth_key_id: i64,
    requests: u64,
    denied: u64,
    last_seen_unix: i64,
}

#[cfg(feature = "ssr")]
#[derive(clickhouse::Row, serde::Deserialize)]
struct QuotaRow {
    auth_key_id: i64,
    auth_key: String,
    remaining: f64,
}

#[cfg(feature = "ssr")]
#[derive(clickhouse::Row, serde::Deserialize)]
struct SummaryRow {
    total: u64,
    denied: u64,
    p95_us: f64,
    unique_keys: u64,
    unique_devices: u64,
}

#[cfg(feature = "ssr")]
#[derive(clickhouse::Row, serde::Deserialize)]
struct UsageRow {
    ts_unix_ms: i64,
    usage: f64,
}

#[cfg(feature = "ssr")]
#[derive(clickhouse::Row, serde::Deserialize)]
struct AvailableKeyRow {
    auth_key_id: i64,
}

#[cfg(feature = "ssr")]
async fn lookup_usage_keys(
    pool: &sqlx::PgPool,
    ids: &[i32],
) -> Result<std::collections::HashMap<i64, UsageKeyOption>, ServerFnError> {
    if ids.is_empty() {
        return Ok(std::collections::HashMap::new());
    }

    let rows: Vec<(i32, String, Option<String>)> =
        sqlx::query_as("SELECT id, key, username FROM authentication_keys WHERE id = ANY($1)")
            .bind(ids)
            .fetch_all(pool)
            .await
            .map_err(|_| ServerFnError::new("Could not load usage key labels."))?;
    Ok(rows
        .into_iter()
        .map(|(id, key, username)| {
            let id = i64::from(id);
            (id, UsageKeyOption::from_stored_key(id, &key, username))
        })
        .collect())
}

/// Resolve `id -> (username, rate_limit_daily)` for a batch of key ids in a
/// single `id = ANY($1)` round trip (never N queries). Ids absent from
/// Postgres — deleted keys that still have events in the ClickHouse window —
/// simply miss the map. `auth_key_id = 0` is the unknown-key sentinel and is
/// filtered out before binding.
#[cfg(feature = "ssr")]
async fn lookup_keys(
    pool: &sqlx::PgPool,
    ids: &[i64],
) -> Result<std::collections::HashMap<i64, (Option<String>, f64)>, ServerFnError> {
    let mut wanted: Vec<i32> = ids
        .iter()
        .copied()
        .filter(|id| *id != 0)
        .map(|id| id as i32)
        .collect();
    wanted.sort_unstable();
    wanted.dedup();

    let mut out = std::collections::HashMap::new();
    if wanted.is_empty() {
        return Ok(out);
    }

    let rows: Vec<(i32, Option<String>, f64)> = sqlx::query_as(
        "SELECT id, username, rate_limit_daily FROM authentication_keys WHERE id = ANY($1)",
    )
    .bind(wanted)
    .fetch_all(pool)
    .await
    .map_err(|e| ServerFnError::new(e.to_string()))?;

    for (id, username, limit) in rows {
        out.insert(id as i64, (username, limit));
    }
    Ok(out)
}

#[server]
pub async fn search_usage_keys(query: String) -> Result<Vec<UsageKeyOption>, ServerFnError> {
    super::require_admin().await?;

    use actix_web::web;
    use leptos_actix::extract;

    let Some(term) = usage_key_search_term(&query) else {
        return Ok(Vec::new());
    };
    let pool = extract::<web::Data<sqlx::PgPool>>().await?;
    let rows: Vec<(i32, String, Option<String>)> = if let Some(id) = usage_key_search_id(term) {
        sqlx::query_as("SELECT id, key, username FROM authentication_keys WHERE id = $1")
            .bind(id)
            .fetch_all(pool.get_ref())
            .await
    } else {
        // strpos matches the term literally, including SQL wildcard characters.
        sqlx::query_as(
            "SELECT id, key, username FROM authentication_keys
             WHERE strpos(lower(key), lower($1)) > 0
                OR strpos(lower(username), lower($1)) > 0
             ORDER BY (lower(key) = lower($1) OR COALESCE(lower(username) = lower($1), false)) DESC,
                      id
             LIMIT $2",
        )
        .bind(term)
        .bind(USAGE_KEY_SEARCH_LIMIT as i64)
        .fetch_all(pool.get_ref())
        .await
    }
    .map_err(|_| ServerFnError::new("Could not search usage keys."))?;

    Ok(rows
        .into_iter()
        .map(|(id, key, username)| UsageKeyOption::from_stored_key(i64::from(id), &key, username))
        .collect())
}

#[server(GetRateLimitUsage, "/api")]
pub async fn get_rate_limit_usage(
    range: AnalyticsRange,
    auth_key_id: Option<i64>,
    granularity: TimeGranularity,
) -> Result<RateLimitUsageSnapshot, ServerFnError> {
    super::require_admin().await?;

    use actix_web::web;
    use leptos_actix::extract;

    let client = extract::<web::Data<clickhouse::Client>>().await?;
    let bucket_secs = effective_bucket_seconds(range, granularity);
    let range_secs = range.range_seconds();

    // Available-keys query: always unfiltered so the dropdown stays populated
    // regardless of which key is currently selected.
    let keys_fut = client
        .query(
            "SELECT auth_key_id
             FROM auth_events
             WHERE ts >= now() - INTERVAL ? second
               AND auth_key_id != 0
             GROUP BY auth_key_id
             ORDER BY sum(usage) DESC
             LIMIT 200",
        )
        .bind(range_secs)
        .fetch_all::<AvailableKeyRow>();

    // Usage query: two variants so the predicate binding is type-safe. When a
    // key filter is active we add `AND auth_key_id = ?`; when aggregating all
    // keys the predicate is omitted entirely (no dummy bind needed).
    let (usage_rows, key_rows) = match auth_key_id {
        Some(key_id) => {
            let usage_fut = client
                .query(
                    "SELECT toInt64(toUnixTimestamp(toStartOfInterval(ts, INTERVAL ? second))) * 1000 AS ts_unix_ms,
                            sum(usage) AS usage
                     FROM auth_events
                     WHERE ts >= now() - INTERVAL ? second
                       AND auth_key_id = ?
                     GROUP BY ts_unix_ms
                     ORDER BY ts_unix_ms",
                )
                .bind(bucket_secs)
                .bind(range_secs)
                .bind(key_id)
                .fetch_all::<UsageRow>();

            tokio::try_join!(usage_fut, keys_fut).map_err(|e| ServerFnError::new(e.to_string()))?
        }
        None => {
            let usage_fut = client
                .query(
                    "SELECT toInt64(toUnixTimestamp(toStartOfInterval(ts, INTERVAL ? second))) * 1000 AS ts_unix_ms,
                            sum(usage) AS usage
                     FROM auth_events
                     WHERE ts >= now() - INTERVAL ? second
                     GROUP BY ts_unix_ms
                     ORDER BY ts_unix_ms",
                )
                .bind(bucket_secs)
                .bind(range_secs)
                .fetch_all::<UsageRow>();

            tokio::try_join!(usage_fut, keys_fut).map_err(|e| ServerFnError::new(e.to_string()))?
        }
    };

    // Fetch display labels from Postgres for the suggested keys. Older events
    // can contain credentials, so only the numeric ids come from ClickHouse.
    let pool = extract::<web::Data<sqlx::PgPool>>().await?;
    let key_ids: Vec<i32> = key_rows
        .iter()
        .filter_map(|row| i32::try_from(row.auth_key_id).ok())
        .collect();
    let mut key_options = lookup_usage_keys(pool.get_ref(), &key_ids).await?;

    let available_keys: Vec<UsageKeyOption> = key_rows
        .into_iter()
        .map(|row| {
            key_options
                .remove(&row.auth_key_id)
                .unwrap_or_else(|| UsageKeyOption::from_stored_key(row.auth_key_id, "", None))
        })
        .collect();

    let queried: Vec<UsageBucket> = usage_rows
        .into_iter()
        .map(|r| UsageBucket {
            ts_unix_ms: r.ts_unix_ms,
            usage: r.usage,
        })
        .collect();

    let now_unix_ms = chrono::Utc::now().timestamp_millis();
    let buckets = fill_missing_usage_buckets(&queried, now_unix_ms, range, bucket_secs);

    Ok(RateLimitUsageSnapshot {
        buckets,
        available_keys,
        bucket_secs,
    })
}

#[server(GetAnalyticsSnapshot, "/api")]
pub async fn get_analytics_snapshot(
    range: AnalyticsRange,
    granularity: TimeGranularity,
) -> Result<AnalyticsSnapshot, ServerFnError> {
    super::require_admin().await?;

    use actix_web::web;
    use leptos_actix::extract;

    let client = extract::<web::Data<clickhouse::Client>>().await?;
    let bucket_secs = effective_bucket_seconds(range, granularity);
    let range_secs = range.range_seconds();

    // Fan the per-panel ClickHouse queries out concurrently rather than
    // awaiting them one after another — they're independent reads against the
    // same window, so serializing them just adds round-trip latency.
    let traffic_fut = client
        .query(
            // `toStartOfInterval(DateTime64, INTERVAL n second)` returns a
            // plain `DateTime` in ClickHouse 24.x, which `toUnixTimestamp64Milli`
            // rejects (it wants a `DateTime64`). Buckets are whole-second
            // aligned anyway, so take epoch seconds and scale to ms.
            "SELECT toInt64(toUnixTimestamp(toStartOfInterval(ts, INTERVAL ? second))) * 1000 AS ts_unix_ms,
                    countIf(decision = 'allowed') AS allowed,
                    countIf(decision = 'denied') AS denied
             FROM auth_events
             WHERE ts >= now() - INTERVAL ? second
             GROUP BY ts_unix_ms
             ORDER BY ts_unix_ms",
        )
        .bind(bucket_secs)
        .bind(range_secs)
        .fetch_all::<TrafficRow>();

    let latency_fut = client
        .query(
            // Same `toStartOfInterval` epoch-ms quirk as traffic above. Empty
            // buckets simply don't appear here — they become gaps client-side.
            "SELECT toInt64(toUnixTimestamp(toStartOfInterval(ts, INTERVAL ? second))) * 1000 AS ts_unix_ms,
                    quantile(0.5)(latency_us) AS p50_us,
                    quantile(0.95)(latency_us) AS p95_us,
                    quantile(0.99)(latency_us) AS p99_us
             FROM auth_events
             WHERE ts >= now() - INTERVAL ? second
             GROUP BY ts_unix_ms
             ORDER BY ts_unix_ms",
        )
        .bind(bucket_secs)
        .bind(range_secs)
        .fetch_all::<LatencyRow>();

    let denial_fut = client
        .query(
            "SELECT denial_reason, count() AS count
             FROM auth_events
             WHERE decision = 'denied' AND ts >= now() - INTERVAL ? second
             GROUP BY denial_reason
             ORDER BY count DESC",
        )
        .bind(range_secs)
        .fetch_all::<DenialReasonRow>();

    // Grouped by `auth_key`, so the id has to be aggregated: `max` rather than
    // `any` because unknown-key denials carry `auth_key_id = 0`, and `any`
    // could pick that sentinel over the real id when a key string has both.
    let busiest_fut = client
        .query(
            "SELECT auth_key,
                    max(auth_key_id) AS auth_key_id,
                    count() AS requests,
                    countIf(decision = 'denied') AS denied,
                    max(toInt64(toUnixTimestamp(ts))) AS last_seen_unix
             FROM auth_events
             WHERE ts >= now() - INTERVAL ? second
             GROUP BY auth_key
             ORDER BY requests DESC
             LIMIT 10",
        )
        .bind(range_secs)
        .fetch_all::<BusiestKeyRow>();

    // Latest authoritative `remaining` per key. Denied events hardcode
    // `remaining_after = 0` and `UnknownKey`/free-trial-miss denials carry
    // `auth_key_id = 0`, so both filters are mandatory or the figures lie.
    // `argMax(remaining_after, ts)` takes the most recent allowed event's
    // remaining; lowest-remaining keys first surface the ones nearing zero.
    let quota_fut = client
        .query(
            "SELECT auth_key_id,
                    any(auth_key) AS auth_key,
                    argMax(remaining_after, ts) AS remaining
             FROM auth_events
             WHERE decision = 'allowed' AND auth_key_id != 0
                   AND ts >= now() - INTERVAL ? second
             GROUP BY auth_key_id
             ORDER BY remaining ASC
             LIMIT 10",
        )
        .bind(range_secs)
        .fetch_all::<QuotaRow>();

    let summary_fut = client
        .query(
            "SELECT count() AS total,
                    countIf(decision = 'denied') AS denied,
                    quantile(0.95)(latency_us) AS p95_us,
                    uniqExact(auth_key) AS unique_keys,
                    uniqExact(device_id) AS unique_devices
             FROM auth_events
             WHERE ts >= now() - INTERVAL ? second",
        )
        .bind(range_secs)
        .fetch_all::<SummaryRow>();

    // Run the panel queries in two sequential batches rather than one 6-wide
    // fan-out. The ClickHouse server is capped at 1 GiB total (low-mem.xml), so
    // limiting how many `AggregatingTransform`s run at once keeps peak memory
    // bounded. Batch 1 is the lighter counters; batch 2 holds the heavies
    // (two `quantile`, `uniqExact`, and the high-cardinality `GROUP BY auth_key`).
    let (traffic_rows, denial_rows, quota_rows) =
        tokio::try_join!(traffic_fut, denial_fut, quota_fut)
            .map_err(|e| ServerFnError::new(e.to_string()))?;
    let (latency_rows, busiest_rows, summary_rows) =
        tokio::try_join!(latency_fut, busiest_fut, summary_fut)
            .map_err(|e| ServerFnError::new(e.to_string()))?;

    let queried_traffic: Vec<TrafficBucket> = traffic_rows
        .into_iter()
        .map(|r| TrafficBucket {
            ts_unix_ms: r.ts_unix_ms,
            allowed: r.allowed,
            denied: r.denied,
        })
        .collect();

    let queried_latency: Vec<LatencyBucket> = latency_rows
        .into_iter()
        .map(|r| LatencyBucket {
            ts_unix_ms: r.ts_unix_ms,
            p50_ms: Some(micros_to_millis(r.p50_us)),
            p95_ms: Some(micros_to_millis(r.p95_us)),
            p99_ms: Some(micros_to_millis(r.p99_us)),
        })
        .collect();

    let denial_reasons: Vec<DenialReasonCount> = denial_rows
        .into_iter()
        .map(|r| DenialReasonCount {
            reason: r.denial_reason,
            count: r.count,
        })
        .collect();

    // Resolve each surfaced key's owning username and full per-window limit
    // from Postgres in a single `id = ANY($1)` query (never N round-trips) over
    // the *union* of both tables' ids — the two panels overlap heavily, and one
    // batched lookup beats two. `rate_limit_daily` is the per-window amount;
    // `rate_limit_remaining` is the live ledger we deliberately ignore here —
    // ClickHouse's `argMax(remaining_after)` is the window's authoritative
    // remaining. Keys deleted from Postgres but still present in the ClickHouse
    // window simply miss the lookup → `limit = None` and an unlabelled key.
    let key_ids: Vec<i64> = quota_rows
        .iter()
        .map(|r| r.auth_key_id)
        .chain(busiest_rows.iter().map(|r| r.auth_key_id))
        .collect();
    let pool = extract::<web::Data<sqlx::PgPool>>().await?;
    let key_meta = lookup_keys(pool.get_ref(), &key_ids).await?;

    let busiest_keys: Vec<KeyTrafficRow> = busiest_rows
        .into_iter()
        .map(|r| KeyTrafficRow {
            username: key_meta
                .get(&r.auth_key_id)
                .and_then(|(username, _)| username.clone()),
            auth_key: r.auth_key,
            requests: r.requests,
            denied: r.denied,
            last_seen_unix: r.last_seen_unix,
        })
        .collect();

    let quota_pressure: Vec<QuotaPressureRow> = quota_rows
        .into_iter()
        .map(|r| {
            let meta = key_meta.get(&r.auth_key_id);
            QuotaPressureRow {
                auth_key: r.auth_key,
                username: meta.and_then(|(username, _)| username.clone()),
                remaining: r.remaining,
                limit: meta.map(|(_, limit)| *limit),
            }
        })
        .collect();

    // Aggregate-only query always returns exactly one row. An empty window
    // yields total = 0; collapse the meaningless p95 (0/NaN) to `None` so the
    // card shows "—" rather than a fake "0 ms".
    let summary = summary_rows
        .into_iter()
        .next()
        .map(|r| WindowSummary {
            total: r.total,
            denied: r.denied,
            p95_us: if r.total == 0 || r.p95_us.is_nan() {
                None
            } else {
                Some(r.p95_us)
            },
            unique_keys: r.unique_keys,
            unique_devices: r.unique_devices,
        })
        .unwrap_or(WindowSummary {
            total: 0,
            denied: 0,
            p95_us: None,
            unique_keys: 0,
            unique_devices: 0,
        });

    let now_unix_ms = chrono::Utc::now().timestamp_millis();
    let traffic = fill_missing_buckets(&queried_traffic, now_unix_ms, range, bucket_secs);
    let latency = fill_missing_latency_buckets(&queried_latency, now_unix_ms, range, bucket_secs);

    Ok(AnalyticsSnapshot {
        traffic,
        latency,
        denial_reasons,
        busiest_keys,
        quota_pressure,
        summary,
        bucket_secs,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn granularity_bucket_seconds_are_the_standard_steps() {
        assert_eq!(TimeGranularity::Minutely.bucket_seconds(), 60);
        assert_eq!(TimeGranularity::Hourly.bucket_seconds(), 3_600);
        assert_eq!(TimeGranularity::Daily.bucket_seconds(), 86_400);
        assert_eq!(TimeGranularity::Weekly.bucket_seconds(), 604_800);
        assert_eq!(TimeGranularity::Monthly.bucket_seconds(), 2_592_000);
    }

    #[test]
    fn granularity_value_round_trips() {
        for g in TimeGranularity::ALL {
            assert_eq!(TimeGranularity::from_value(g.as_value()), g);
        }
        // Unknown strings fall back to Hourly rather than panicking.
        assert_eq!(
            TimeGranularity::from_value("nonsense"),
            TimeGranularity::Hourly
        );
    }

    #[test]
    fn effective_bucket_keeps_a_fitting_granularity_untouched() {
        // 24h / 1min = 1440 buckets, under the cap — left as minutely.
        assert_eq!(
            effective_bucket_seconds(AnalyticsRange::Last24h, TimeGranularity::Minutely),
            60
        );
        // 30d / 1day = 30 buckets — left as daily.
        assert_eq!(
            effective_bucket_seconds(AnalyticsRange::Last30d, TimeGranularity::Daily),
            86_400
        );
    }

    #[test]
    fn effective_bucket_coerces_too_fine_granularity_up() {
        // 7d / 1min = 10 080 buckets > 1500 → climbs to hourly (168 buckets).
        assert_eq!(
            effective_bucket_seconds(AnalyticsRange::Last7d, TimeGranularity::Minutely),
            3_600
        );
        // 30d / 1min = 43 200 → also hourly (720 buckets ≤ 1500).
        assert_eq!(
            effective_bucket_seconds(AnalyticsRange::Last30d, TimeGranularity::Minutely),
            3_600
        );
        assert_eq!(
            effective_granularity(AnalyticsRange::Last30d, TimeGranularity::Minutely),
            TimeGranularity::Hourly
        );
    }

    #[test]
    fn effective_bucket_allows_coarse_granularity_on_a_short_window() {
        // Monthly bucket over 24h collapses to a single bucket — that's fine,
        // not coerced (the requested step already fits the cap).
        assert_eq!(
            effective_bucket_seconds(AnalyticsRange::Last24h, TimeGranularity::Monthly),
            2_592_000
        );
        assert_eq!(
            effective_granularity(AnalyticsRange::Last24h, TimeGranularity::Monthly),
            TimeGranularity::Monthly
        );
    }

    #[test]
    fn range_seconds_matches_range() {
        assert_eq!(AnalyticsRange::Last24h.range_seconds(), 86_400);
        assert_eq!(AnalyticsRange::Last7d.range_seconds(), 604_800);
        assert_eq!(AnalyticsRange::Last30d.range_seconds(), 2_592_000);
    }

    // `Last24h`: 60s buckets => 60_000 ms. Pin `now` to a bucket boundary
    // (28_333_334 * 60_000) so the expected slots are easy to reason about.
    const BUCKET_MS_24H: i64 = 60_000;
    const ALIGNED_NOW: i64 = 1_700_000_040_000;

    #[test]
    fn fill_empty_input_yields_dense_zeroed_window() {
        let now = ALIGNED_NOW;
        let out = fill_missing_buckets(&[], now, AnalyticsRange::Last24h, 60);

        // 24h / 60s = 1440 buckets, plus the inclusive end bucket = 1441.
        assert_eq!(out.len(), 1441);
        assert!(out.iter().all(|b| b.allowed == 0 && b.denied == 0));
        // Boundary-aligned and strictly increasing by one bucket.
        assert_eq!(out.first().unwrap().ts_unix_ms % BUCKET_MS_24H, 0);
        assert_eq!(out.last().unwrap().ts_unix_ms, now);
        for w in out.windows(2) {
            assert_eq!(w[1].ts_unix_ms - w[0].ts_unix_ms, BUCKET_MS_24H);
        }
    }

    #[test]
    fn fill_gap_in_the_middle_inserts_zeros() {
        let now = ALIGNED_NOW;
        // Two real buckets two slots apart, leaving one empty slot between.
        let a = now - 3 * BUCKET_MS_24H;
        let b = now - BUCKET_MS_24H;
        let queried = vec![
            TrafficBucket {
                ts_unix_ms: a,
                allowed: 10,
                denied: 2,
            },
            TrafficBucket {
                ts_unix_ms: b,
                allowed: 5,
                denied: 1,
            },
        ];
        let out = fill_missing_buckets(&queried, now, AnalyticsRange::Last24h, 60);

        let mid = out
            .iter()
            .find(|x| x.ts_unix_ms == now - 2 * BUCKET_MS_24H)
            .expect("missing middle bucket should be synthesized");
        assert_eq!((mid.allowed, mid.denied), (0, 0));

        let first_real = out.iter().find(|x| x.ts_unix_ms == a).unwrap();
        assert_eq!((first_real.allowed, first_real.denied), (10, 2));
        let second_real = out.iter().find(|x| x.ts_unix_ms == b).unwrap();
        assert_eq!((second_real.allowed, second_real.denied), (5, 1));
    }

    #[test]
    fn fill_leading_gap_zero_pads_the_window_start() {
        let now = ALIGNED_NOW;
        // Only the final bucket has data; everything before must be zeros.
        let queried = vec![TrafficBucket {
            ts_unix_ms: now,
            allowed: 7,
            denied: 3,
        }];
        let out = fill_missing_buckets(&queried, now, AnalyticsRange::Last24h, 60);

        assert_eq!(
            (out.first().unwrap().allowed, out.first().unwrap().denied),
            (0, 0)
        );
        assert_eq!(
            (out.last().unwrap().allowed, out.last().unwrap().denied),
            (7, 3)
        );
    }

    #[test]
    fn fill_trailing_gap_zero_pads_the_window_end() {
        let now = ALIGNED_NOW;
        // Only the first bucket has data; everything after must be zeros.
        let first = ((now - 86_400_000) / BUCKET_MS_24H) * BUCKET_MS_24H;
        let queried = vec![TrafficBucket {
            ts_unix_ms: first,
            allowed: 9,
            denied: 0,
        }];
        let out = fill_missing_buckets(&queried, now, AnalyticsRange::Last24h, 60);

        assert_eq!(
            (out.first().unwrap().allowed, out.first().unwrap().denied),
            (9, 0)
        );
        assert_eq!(
            (out.last().unwrap().allowed, out.last().unwrap().denied),
            (0, 0)
        );
    }

    #[test]
    fn micros_to_millis_scales_by_1000() {
        assert_eq!(micros_to_millis(1000.0), 1.0);
        assert_eq!(micros_to_millis(0.0), 0.0);
        assert_eq!(micros_to_millis(2500.0), 2.5);
        // Sub-millisecond latencies keep their fractional part.
        assert_eq!(micros_to_millis(500.0), 0.5);
    }

    #[test]
    fn fill_latency_empty_input_is_all_gaps_not_zeros() {
        let now = ALIGNED_NOW;
        let out = fill_missing_latency_buckets(&[], now, AnalyticsRange::Last24h, 60);

        assert_eq!(out.len(), 1441);
        // Every slot is a gap (None), never a misleading 0ms point.
        assert!(out
            .iter()
            .all(|b| b.p50_ms.is_none() && b.p95_ms.is_none() && b.p99_ms.is_none()));
        assert_eq!(out.last().unwrap().ts_unix_ms, now);
    }

    #[test]
    fn fill_latency_preserves_values_and_gaps_them_in_between() {
        let now = ALIGNED_NOW;
        let a = now - 2 * BUCKET_MS_24H;
        let queried = vec![LatencyBucket {
            ts_unix_ms: a,
            p50_ms: Some(1.5),
            p95_ms: Some(4.0),
            p99_ms: Some(9.0),
        }];
        let out = fill_missing_latency_buckets(&queried, now, AnalyticsRange::Last24h, 60);

        let real = out.iter().find(|x| x.ts_unix_ms == a).unwrap();
        assert_eq!(real.p50_ms, Some(1.5));
        assert_eq!(real.p95_ms, Some(4.0));
        assert_eq!(real.p99_ms, Some(9.0));

        // The neighbouring slot with no events stays a gap.
        let gap = out
            .iter()
            .find(|x| x.ts_unix_ms == now - BUCKET_MS_24H)
            .unwrap();
        assert!(gap.p50_ms.is_none() && gap.p95_ms.is_none() && gap.p99_ms.is_none());
    }

    #[test]
    fn fill_snaps_unaligned_now_to_bucket_boundaries() {
        // `now` sits mid-bucket; output endpoints must still be aligned.
        let now = 1_700_000_000_000 + 37_123;
        let out = fill_missing_buckets(&[], now, AnalyticsRange::Last24h, 60);

        assert_eq!(out.first().unwrap().ts_unix_ms % BUCKET_MS_24H, 0);
        assert_eq!(out.last().unwrap().ts_unix_ms % BUCKET_MS_24H, 0);
        assert!(out.last().unwrap().ts_unix_ms <= now);
        assert!(out.last().unwrap().ts_unix_ms > now - BUCKET_MS_24H);
    }

    #[test]
    fn usage_key_labels_hide_credentials_and_support_unicode() {
        let long = UsageKeyOption::from_stored_key(42, "αβγδεhidden01ζηθι", Some("Maya".into()));
        assert_eq!(long.auth_key, "αβγδε…ζηθι");
        assert_eq!(long.username.as_deref(), Some("Maya"));

        for key in ["", "短い", "abcde1234567wxyz"] {
            let short = UsageKeyOption::from_stored_key(42, key, None);
            assert_eq!(short.auth_key, "key:42");
        }
    }

    // --- fill_missing_usage_buckets ---

    #[test]
    fn fill_usage_empty_input_yields_dense_zeroed_window() {
        let now = ALIGNED_NOW;
        let out = fill_missing_usage_buckets(&[], now, AnalyticsRange::Last24h, 60);

        // Same slot count as traffic: 1440 + 1 inclusive.
        assert_eq!(out.len(), 1441);
        assert!(out.iter().all(|b| b.usage == 0.0));
        // Aligned and monotonically increasing by one bucket.
        assert_eq!(out.first().unwrap().ts_unix_ms % BUCKET_MS_24H, 0);
        assert_eq!(out.last().unwrap().ts_unix_ms, now);
        for w in out.windows(2) {
            assert_eq!(w[1].ts_unix_ms - w[0].ts_unix_ms, BUCKET_MS_24H);
        }
    }

    #[test]
    fn fill_usage_gap_in_middle_inserts_zero() {
        let now = ALIGNED_NOW;
        let a = now - 3 * BUCKET_MS_24H;
        let b = now - BUCKET_MS_24H;
        let queried = vec![
            UsageBucket {
                ts_unix_ms: a,
                usage: 5.5,
            },
            UsageBucket {
                ts_unix_ms: b,
                usage: 2.0,
            },
        ];
        let out = fill_missing_usage_buckets(&queried, now, AnalyticsRange::Last24h, 60);

        let mid = out
            .iter()
            .find(|x| x.ts_unix_ms == now - 2 * BUCKET_MS_24H)
            .expect("gap bucket must be synthesised");
        assert_eq!(mid.usage, 0.0);

        let first_real = out.iter().find(|x| x.ts_unix_ms == a).unwrap();
        assert_eq!(first_real.usage, 5.5);
        let second_real = out.iter().find(|x| x.ts_unix_ms == b).unwrap();
        assert_eq!(second_real.usage, 2.0);
    }

    #[test]
    fn fill_usage_aligned_boundary_start_and_end() {
        // Verify first/last bucket are on bucket boundaries even for a non-24h
        // range. 7d at hourly resolution = 168 buckets, well under the cap.
        let now = ALIGNED_NOW;
        let bucket_secs = effective_bucket_seconds(AnalyticsRange::Last7d, TimeGranularity::Hourly);
        let out = fill_missing_usage_buckets(&[], now, AnalyticsRange::Last7d, bucket_secs);
        let bucket_ms = bucket_secs as i64 * 1000;
        assert_eq!(out.first().unwrap().ts_unix_ms % bucket_ms, 0);
        assert_eq!(out.last().unwrap().ts_unix_ms % bucket_ms, 0);
        assert_eq!(
            out.last().unwrap().ts_unix_ms,
            (now / bucket_ms) * bucket_ms
        );
    }
}
