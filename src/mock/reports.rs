use std::cmp::Reverse;
use std::collections::{BTreeMap, HashSet};

use chrono::{Duration, Utc};
use leptos::prelude::ServerFnError;

use crate::models::{
    AuthenticationKey, DashboardInsights, DashboardStats, ExpiringKey, HygieneKey, KeyHygiene,
    TierHealth,
};
use crate::server::analytics_service::{
    effective_bucket_seconds, fill_missing_buckets, usage_key_search_id, usage_key_search_term,
    AnalyticsRange, AnalyticsSnapshot, DenialReasonCount, KeyTrafficRow, LatencyBucket,
    QuotaPressureRow, RateLimitUsageSnapshot, TimeGranularity, TrafficBucket, UsageBucket,
    UsageKeyOption, WindowSummary, USAGE_KEY_SEARCH_LIMIT,
};

pub async fn get_dashboard_stats(
    range: String,
    start_date: String,
    end_date: String,
    tz_offset_minutes: i32,
) -> Result<DashboardStats, ServerFnError> {
    let state = super::load();
    let (start, end) =
        crate::server::stats_service::resolve_date_range(&range, &start_date, &end_date);
    let creation_window = start.zip(end);
    let now = Utc::now();
    let mut stats = DashboardStats {
        total: 0,
        active: 0,
        expired: 0,
        deleted: 0,
        subscription_distribution: Vec::new(),
        rate_limit_buckets: Vec::new(),
        daily_trend: Vec::new(),
    };
    let mut distribution = BTreeMap::new();
    let mut daily_trend = BTreeMap::new();
    let mut rate_limit_buckets = BTreeMap::new();

    for key in state.keys.iter().filter(|key| {
        creation_window.is_none_or(|(start, end)| start <= key.created_at && key.created_at <= end)
    }) {
        stats.total += 1;
        let label = state
            .plans
            .iter()
            .find(|plan| Some(plan.id) == key.subscription_type_id)
            .map(|plan| plan.display_name.as_str())
            .or(key.subscription.as_deref())
            .unwrap_or("None");
        *distribution.entry(label.to_owned()).or_insert(0) += 1;
        let local_day = (key.created_at + Duration::minutes(i64::from(tz_offset_minutes)))
            .date_naive()
            .to_string();
        *daily_trend.entry(local_day).or_insert(0) += 1;

        if key.deleted_at.is_some() {
            stats.deleted += 1;
            continue;
        }
        if key.expired_at.is_some_and(|expiry| expiry <= now) {
            stats.expired += 1;
        } else {
            stats.active += 1;
        }
        let percent = key.rate_limit_percentage();
        let bucket = match percent {
            ..=25.0 => "0-25%",
            ..=50.0 => "25-50%",
            ..=75.0 => "50-75%",
            _ => "75-100%",
        };
        *rate_limit_buckets.entry(bucket.to_owned()).or_insert(0) += 1;
    }

    stats.subscription_distribution = distribution.into_iter().collect();
    stats
        .subscription_distribution
        .sort_by_key(|(_, count)| Reverse(*count));
    stats.rate_limit_buckets = rate_limit_buckets.into_iter().collect();
    stats.daily_trend = daily_trend.into_iter().collect();
    Ok(stats)
}

pub async fn get_dashboard_insights() -> Result<DashboardInsights, ServerFnError> {
    let state = super::load();
    let now = Utc::now();
    let mut active_by_plan = BTreeMap::new();
    let mut expiring_keys = Vec::new();
    let mut unclaimed = Vec::new();
    let mut dormant = Vec::new();

    for key in state.keys.iter().filter(|key| key.deleted_at.is_none()) {
        let active = key.expired_at.is_none_or(|expiry| expiry > now);
        if active {
            if let Some(plan) = key.subscription_type_id {
                *active_by_plan.entry(plan).or_insert(0) += 1;
            }
            if let Some(expired_at) = key
                .expired_at
                .filter(|expiry| *expiry <= now + Duration::days(90))
            {
                expiring_keys.push(ExpiringKey {
                    key: key.key.clone(),
                    username: key.username.clone(),
                    email: key.email.clone(),
                    device_id: key.device_id.clone(),
                    expired_at,
                    days_left: ((expired_at - now).num_seconds() + 86_399) / 86_400,
                });
            }
        }

        let is_unclaimed = key.device_id == "-";
        if is_unclaimed || (active && key.rate_limit_remaining >= key.rate_limit_daily) {
            let row = HygieneKey {
                key: key.key.clone(),
                username: key.username.clone(),
                email: key.email.clone(),
                device_id: (!is_unclaimed).then(|| key.device_id.clone()),
                created_at: key.created_at,
                age_days: (now - key.created_at).num_days().max(0),
            };
            if is_unclaimed {
                unclaimed.push(row);
            } else {
                dormant.push(row);
            }
        }
    }

    let mut tier_health: Vec<_> = state
        .plans
        .iter()
        .filter_map(|plan| {
            let interval = state
                .intervals
                .iter()
                .find(|interval| interval.id == plan.rate_limit_interval_id)?;
            Some(TierHealth {
                display_name: plan.display_name.clone(),
                rate_limit_amount: plan.rate_limit_amount.round() as i64,
                interval: interval.display_name.clone(),
                is_active: plan.is_active,
                active_keys: active_by_plan.get(&plan.id).copied().unwrap_or_default(),
            })
        })
        .collect();
    tier_health.sort_by(|a, b| {
        (Reverse(a.active_keys), &a.display_name).cmp(&(Reverse(b.active_keys), &b.display_name))
    });

    let mut recent_activity = state.activity;
    recent_activity.sort_by_key(|row| Reverse(row.occurred_at));
    recent_activity.truncate(10);
    expiring_keys.sort_by_key(|row| row.expired_at);
    expiring_keys.truncate(10);
    let unclaimed_total = unclaimed.len() as i64;
    let dormant_total = dormant.len() as i64;
    unclaimed.sort_by_key(|row| row.created_at);
    dormant.sort_by_key(|row| row.created_at);
    unclaimed.truncate(10);
    dormant.truncate(10);

    Ok(DashboardInsights {
        expiring_keys,
        recent_activity,
        tier_health,
        key_hygiene: KeyHygiene {
            unclaimed,
            unclaimed_total,
            dormant,
            dormant_total,
        },
    })
}

pub async fn get_analytics_snapshot(
    range: AnalyticsRange,
    granularity: TimeGranularity,
) -> Result<AnalyticsSnapshot, ServerFnError> {
    let state = super::load();
    let report = sample_activity(&state.keys, range, granularity, None);
    let total = report.keys.iter().map(|row| row.requests).sum::<u64>();
    let denied = report.keys.iter().map(|row| row.denied).sum::<u64>();
    let limited = denied * 56 / 100;
    let expired = denied * 22 / 100;
    let unknown = denied * 14 / 100;
    let denial_reasons = [
        ("RateLimitExceeded", limited),
        ("Expired", expired),
        ("UnknownKey", unknown),
        ("Revoked", denied - limited - expired - unknown),
    ]
    .into_iter()
    .filter(|&(_, count)| count > 0)
    .map(|(reason, count)| DenialReasonCount {
        reason: reason.to_owned(),
        count,
    })
    .collect();
    let busiest_keys = report
        .keys
        .iter()
        .take(10)
        .map(|row| KeyTrafficRow {
            auth_key: row.key.key.clone(),
            username: row.key.username.clone(),
            requests: row.requests,
            denied: row.denied,
            last_seen_unix: row.last_seen_unix,
        })
        .collect();
    let mut quota_pressure: Vec<_> = report
        .keys
        .iter()
        .map(|row| QuotaPressureRow {
            auth_key: row.key.key.clone(),
            username: row.key.username.clone(),
            remaining: row.key.rate_limit_remaining,
            limit: Some(row.key.rate_limit_daily),
        })
        .collect();
    quota_pressure.sort_by(|a, b| a.remaining.total_cmp(&b.remaining));
    quota_pressure.truncate(10);

    let latency_sum = report
        .buckets
        .iter()
        .map(|bucket| bucket.latency_weight)
        .sum::<f64>();
    let latency = report
        .buckets
        .iter()
        .map(|bucket| {
            let requests = bucket.traffic.allowed + bucket.traffic.denied;
            let p95 = (requests > 0).then(|| bucket.latency_weight / requests as f64);
            LatencyBucket {
                ts_unix_ms: bucket.traffic.ts_unix_ms,
                p50_ms: p95.map(|ms| ms * 0.55),
                p95_ms: p95,
                p99_ms: p95.map(|ms| ms * 1.55),
            }
        })
        .collect();
    let unique_devices = report
        .keys
        .iter()
        .map(|row| &row.key.device_id)
        .collect::<HashSet<_>>()
        .len();
    Ok(AnalyticsSnapshot {
        traffic: report
            .buckets
            .into_iter()
            .map(|bucket| bucket.traffic)
            .collect(),
        latency,
        denial_reasons,
        busiest_keys,
        quota_pressure,
        summary: WindowSummary {
            total,
            denied,
            p95_us: (total > 0).then(|| latency_sum / total as f64 * 1000.0),
            unique_keys: report.keys.len() as u64,
            unique_devices: unique_devices as u64,
        },
        bucket_secs: report.bucket_secs,
    })
}

pub async fn search_usage_keys(query: String) -> Result<Vec<UsageKeyOption>, ServerFnError> {
    Ok(matching_usage_keys(&super::load().keys, &query))
}

fn matching_usage_keys(keys: &[AuthenticationKey], query: &str) -> Vec<UsageKeyOption> {
    let Some(term) = usage_key_search_term(query) else {
        return Vec::new();
    };
    let requested_id = usage_key_search_id(term);
    let term = term.to_lowercase();
    let mut matches: Vec<_> = keys
        .iter()
        .filter_map(|key| {
            let (matches, exact) = if let Some(id) = requested_id {
                (key.id == id, true)
            } else {
                let credential = key.key.to_lowercase();
                let username = key.username.as_deref().unwrap_or_default().to_lowercase();
                (
                    credential.contains(&term) || username.contains(&term),
                    credential == term || username == term,
                )
            };
            matches.then_some((Reverse(exact), key.id, key))
        })
        .collect();
    matches.sort_unstable_by_key(|&(exact, id, _)| (exact, id));
    matches
        .into_iter()
        .take(USAGE_KEY_SEARCH_LIMIT)
        .map(|(_, _, key)| usage_key_option(key))
        .collect()
}

fn usage_key_option(key: &AuthenticationKey) -> UsageKeyOption {
    UsageKeyOption::from_stored_key(i64::from(key.id), &key.key, key.username.clone())
}

pub async fn get_rate_limit_usage(
    range: AnalyticsRange,
    auth_key_id: Option<i64>,
    granularity: TimeGranularity,
) -> Result<RateLimitUsageSnapshot, ServerFnError> {
    let state = super::load();
    let report = sample_activity(&state.keys, range, granularity, auth_key_id);
    Ok(RateLimitUsageSnapshot {
        buckets: report
            .buckets
            .into_iter()
            .map(|bucket| UsageBucket {
                ts_unix_ms: bucket.traffic.ts_unix_ms,
                usage: bucket.usage,
            })
            .collect(),
        available_keys: report
            .keys
            .into_iter()
            .take(200)
            .map(|row| usage_key_option(row.key))
            .collect(),
        bucket_secs: report.bucket_secs,
    })
}

struct SampleBucket {
    traffic: TrafficBucket,
    usage: f64,
    latency_weight: f64,
}

struct SampleKey<'a> {
    key: &'a AuthenticationKey,
    requests: u64,
    denied: u64,
    last_seen_unix: i64,
}

struct SampleReport<'a> {
    buckets: Vec<SampleBucket>,
    keys: Vec<SampleKey<'a>>,
    bucket_secs: u32,
}

fn sample_activity(
    keys: &[AuthenticationKey],
    range: AnalyticsRange,
    granularity: TimeGranularity,
    usage_key_id: Option<i64>,
) -> SampleReport<'_> {
    const HOUR: i64 = 3600;
    let now = Utc::now().timestamp();
    let start = now - i64::from(range.range_seconds());
    let bucket_secs = effective_bucket_seconds(range, granularity);
    let step = i64::from(bucket_secs);
    let first_bucket = start.div_euclid(step) * step;
    let mut buckets: Vec<_> = fill_missing_buckets(&[], now * 1000, range, bucket_secs)
        .into_iter()
        .map(|traffic| SampleBucket {
            traffic,
            usage: 0.0,
            latency_weight: 0.0,
        })
        .collect();
    let mut rows = Vec::new();

    for key in keys.iter().filter(|key| {
        key.device_id != "-"
            && (key.rate_limit_updated_at.is_some()
                || key.rate_limit_remaining < key.rate_limit_daily)
    }) {
        let key_end = key
            .expired_at
            .into_iter()
            .chain(key.deleted_at)
            .map(|date| date.timestamp())
            .fold(now + 1, i64::min);
        let mut cursor = start.max(key.created_at.timestamp());
        let mut row = SampleKey {
            key,
            requests: 0,
            denied: 0,
            last_seen_unix: 0,
        };
        let include_usage = usage_key_id.is_none_or(|id| id == i64::from(key.id));
        let request_factor = key.rate_limit_daily.clamp(16.0, 20_000.0).sqrt() as u64;
        let usage_per_request = 1.0 + f64::from(key.id.rem_euclid(5)) * 0.25;

        // Split the same synthetic hour across any requested chart buckets.
        // Cumulative shares keep request totals stable when the resolution changes.
        while cursor < key_end {
            let hour = cursor.div_euclid(HOUR);
            let hour_start = hour * HOUR;
            let index = (cursor - first_bucket).div_euclid(step);
            let segment_end = key_end
                .min(hour_start + HOUR)
                .min(first_bucket + (index + 1) * step);
            let daytime = (8..21).contains(&hour.rem_euclid(24));
            let jitter = (hour.wrapping_mul(31) ^ (i64::from(key.id) * 101)).rem_euclid(23) as u64;
            let hourly_allowed = request_factor * if daytime { 3 } else { 1 } + jitter;
            let hourly_denied = hourly_allowed * (3 + jitter % 6) / 100;
            let share = |count| {
                let elapsed = (cursor - hour_start) as u64;
                let end_elapsed = (segment_end - hour_start) as u64;
                count * end_elapsed / HOUR as u64 - count * elapsed / HOUR as u64
            };
            let allowed = share(hourly_allowed);
            let denied = share(hourly_denied);
            let requests = allowed + denied;
            let bucket = &mut buckets[index as usize];
            bucket.traffic.allowed += allowed;
            bucket.traffic.denied += denied;
            bucket.latency_weight += requests as f64 * (6.0 + jitter as f64 * 0.38);
            if include_usage {
                bucket.usage += allowed as f64 * usage_per_request;
            }
            row.requests += requests;
            row.denied += denied;
            if requests > 0 {
                row.last_seen_unix = segment_end - 1;
            }
            cursor = segment_end;
        }

        if row.requests > 0 {
            rows.push(row);
        }
    }
    rows.sort_by_key(|row| (Reverse(row.requests), row.key.id));
    SampleReport {
        buckets,
        keys: rows,
        bucket_secs,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usage_key_search_includes_idle_keys_and_orders_exact_matches_first() {
        let mut sample = super::super::seed::sample();
        let idle = &mut sample.keys[0];
        assert_eq!(idle.device_id, "-");
        idle.username = Some("Robin".into());
        idle.id = 99;

        let by_name = matching_usage_keys(&sample.keys, " rObIn ");
        assert_eq!(by_name[0].auth_key_id, 99);
        assert!(by_name.iter().any(|option| option.auth_key_id == 2));
        assert_eq!(matching_usage_keys(&sample.keys, "#99"), by_name[..1]);
        assert_eq!(
            matching_usage_keys(&sample.keys, "SaMpLe_0001"),
            by_name[..1]
        );
        assert_eq!(
            matching_usage_keys(&sample.keys, "MOCK_SAMPLE_0001_062F"),
            by_name[..1]
        );
        assert_eq!(by_name[0].auth_key, "mock_…062f");
        assert!(matching_usage_keys(&sample.keys, "%").is_empty());
        assert!(matching_usage_keys(&sample.keys, "sam_le_0001").is_empty());
        assert_eq!(
            matching_usage_keys(&sample.keys, "sample").len(),
            USAGE_KEY_SEARCH_LIMIT
        );
    }

    #[test]
    fn chart_totals_match_table_and_usage_filter() {
        let sample = super::super::seed::sample();
        for range in [
            AnalyticsRange::Last24h,
            AnalyticsRange::Last7d,
            AnalyticsRange::Last30d,
        ] {
            let report = sample_activity(&sample.keys, range, TimeGranularity::Minutely, None);
            let table: u64 = report.keys.iter().map(|r| r.requests).sum();
            let chart: u64 = report
                .buckets
                .iter()
                .map(|r| r.traffic.allowed + r.traffic.denied)
                .sum();
            assert!(chart > 0);
            assert_eq!(table, chart);
            let filtered = sample_activity(&sample.keys, range, TimeGranularity::Hourly, Some(-1));
            assert!(filtered.buckets.iter().all(|row| row.usage == 0.0));
        }
    }
}
