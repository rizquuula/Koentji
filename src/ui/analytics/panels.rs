use crate::server::analytics_service::{AnalyticsSnapshot, RateLimitUsageSnapshot};
use leptos::prelude::*;
use wasm_bindgen::prelude::*;

/// Typed bridge to the global `renderAnalyticsCharts(dataJson)` declared
/// in `public/js/analytics_charts.js` — same CSP-safe pattern as the
/// dashboard's `renderCharts`: no `eval`, no `window` smuggling, data
/// crosses the wasm → JS boundary as a single JSON *string*.
#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(js_name = renderAnalyticsCharts)]
    fn render_analytics_charts_js(data_json: &str);

    #[wasm_bindgen(js_name = renderUsageChart)]
    fn render_usage_chart_js(data_json: &str);

    #[wasm_bindgen(js_name = clearAnalyticsCharts)]
    pub fn clear_analytics_charts();
}

/// Serialize the snapshot into the wire payload the JS bridge expects and
/// hand it across. The x-axis carries raw unix-ms bucket timestamps plus a
/// `rangeIs24h` flag; the JS side formats them in the *browser's* timezone
/// ("HH:MM" for the 24h window, "DD Mon HH:MM" for wider windows where a bare
/// time would be ambiguous across days). Formatting can't live in Rust here:
/// this runs in wasm, where `chrono` has no access to the viewer's local zone.
pub fn render_analytics_charts(snapshot: &AnalyticsSnapshot, range_is_24h: bool) {
    let traffic_ts: Vec<i64> = snapshot.traffic.iter().map(|b| b.ts_unix_ms).collect();
    let allowed: Vec<u64> = snapshot.traffic.iter().map(|b| b.allowed).collect();
    let denied: Vec<u64> = snapshot.traffic.iter().map(|b| b.denied).collect();

    // Latency lines reuse the traffic x-axis labels (same bucket grid). Gaps
    // travel as JSON `null`; the JS renderer sets `spanGaps: false` so the
    // line breaks rather than interpolating across windows with no traffic.
    let latency_p50: Vec<Option<f64>> = snapshot.latency.iter().map(|b| b.p50_ms).collect();
    let latency_p95: Vec<Option<f64>> = snapshot.latency.iter().map(|b| b.p95_ms).collect();
    let latency_p99: Vec<Option<f64>> = snapshot.latency.iter().map(|b| b.p99_ms).collect();

    // Denial doughnut: parallel label/count/color arrays. Colors are keyed
    // by reason in Rust (one source of truth) so the JS slice order can't
    // drift from the palette. Unknown reasons fall back to a neutral gray.
    let denial_labels: Vec<&str> = snapshot
        .denial_reasons
        .iter()
        .map(|d| d.reason.as_str())
        .collect();
    let denial_counts: Vec<u64> = snapshot.denial_reasons.iter().map(|d| d.count).collect();
    let denial_colors: Vec<&str> = snapshot
        .denial_reasons
        .iter()
        .map(|d| denial_reason_color(&d.reason))
        .collect();

    let data = serde_json::json!({
        "trafficTs": traffic_ts,
        "rangeIs24h": range_is_24h,
        "bucketSecs": snapshot.bucket_secs,
        "trafficAllowed": allowed,
        "trafficDenied": denied,
        "latencyP50": latency_p50,
        "latencyP95": latency_p95,
        "latencyP99": latency_p99,
        "denialLabels": denial_labels,
        "denialCounts": denial_counts,
        "denialColors": denial_colors,
    });

    if let Ok(json_str) = serde_json::to_string(&data) {
        render_analytics_charts_js(&json_str);
    }
}

/// Stable color per `denial_reason` so the doughnut slice for a given reason
/// is the same hue across windows. Unknown reasons get a neutral gray.
fn denial_reason_color(reason: &str) -> &'static str {
    match reason {
        "RateLimitExceeded" => "#F59E0B",
        "Expired" => "#8B5CF6",
        "FreeTrialEnded" => "#EC4899",
        "Revoked" => "#DC2626",
        "UnknownKey" => "#6B7280",
        "BackendError" => "#0EA5E9",
        _ => "#9CA3AF",
    }
}

#[component]
pub fn TrafficPanel(totals: Signal<(u64, u64)>) -> impl IntoView {
    view! {
        <section class="management-card analytics-panel" aria-labelledby="traffic-heading">
            <div class="analytics-panel-header">
                <h2 class="analytics-panel-title" id="traffic-heading">"Traffic"</h2>
                <Show when=move || totals.get() == (0, 0)>
                    <p class="analytics-note">"No requests in this window"</p>
                </Show>
            </div>
            <div class="analytics-chart analytics-traffic">
                <canvas
                    id="traffic-chart"
                    role="img"
                    aria-label=move || {
                        let (allowed, denied) = totals.get();
                        format!("Requests over time. {allowed} allowed and {denied} denied.")
                    }
                ></canvas>
            </div>
        </section>
    }
}

#[component]
pub fn LatencyPanel(has_latency: Signal<bool>) -> impl IntoView {
    view! {
        <section class="management-card analytics-panel" aria-labelledby="latency-heading">
            <div class="analytics-panel-header">
                <h2 class="analytics-panel-title" id="latency-heading">"Latency (ms)"</h2>
                <Show when=move || !has_latency.get()>
                    <p class="analytics-note">"No latency samples in this window"</p>
                </Show>
            </div>
            <div class="analytics-chart">
                <canvas id="latency-chart" role="img" aria-label="p50, p95, and p99 latency over time"></canvas>
            </div>
        </section>
    }
}

#[component]
pub fn DenialReasonsPanel(has_denials: Signal<bool>) -> impl IntoView {
    view! {
        <section class="management-card analytics-panel" aria-labelledby="denials-heading">
            <div class="analytics-panel-header">
                <h2 class="analytics-panel-title" id="denials-heading">"Denials by reason"</h2>
            </div>
            <Show when=move || has_denials.get() fallback=|| view! {
                <p class="analytics-chart-empty">"No denials in this window"</p>
            }>
                <div class="analytics-chart">
                    <canvas id="denials-chart" role="img" aria-label="Denied requests grouped by reason"></canvas>
                </div>
            </Show>
        </section>
    }
}

/// Serialize the usage snapshot into the wire payload the JS bridge expects
/// and hand it across the wasm → JS boundary as a single JSON string.
pub fn render_usage_chart(snapshot: &RateLimitUsageSnapshot, range_is_24h: bool) {
    let ts: Vec<i64> = snapshot.buckets.iter().map(|b| b.ts_unix_ms).collect();
    let usage: Vec<f64> = snapshot.buckets.iter().map(|b| b.usage).collect();

    let data = serde_json::json!({
        "ts": ts,
        "usage": usage,
        "rangeIs24h": range_is_24h,
        "bucketSecs": snapshot.bucket_secs,
    });

    if let Ok(json_str) = serde_json::to_string(&data) {
        render_usage_chart_js(&json_str);
    }
}

#[component]
pub fn UsageChart(has_data: Signal<bool>, ready: Signal<bool>) -> impl IntoView {
    view! {
        <Show when=move || has_data.get() fallback=move || view! {
            <p class="analytics-chart-empty">
                {move || if ready.get() {
                    "No usage events in this window"
                } else {
                    "Loading usage…"
                }}
            </p>
        }>
            <div class="analytics-chart">
                <canvas id="usage-chart" role="img" aria-label="Rate-limit usage consumed over time"></canvas>
            </div>
        </Show>
    }
}
