use crate::server::analytics_service::{micros_to_millis, WindowSummary};
use crate::ui::analytics::tables::deny_rate_pct;
use leptos::prelude::*;

#[component]
pub fn SummaryCards(summary: WindowSummary) -> impl IntoView {
    let total = summary.total.to_string();
    let deny_rate = format!("{:.1}%", deny_rate_pct(summary.total, summary.denied));
    let p95 = summary
        .p95_us
        .map(|us| format!("{:.1} ms", micros_to_millis(us)))
        .unwrap_or_else(|| "—".to_string());
    let unique_keys = summary.unique_keys.to_string();
    let unique_devices = summary.unique_devices.to_string();

    view! {
        <div class="analytics-metrics">
            <SummaryCard title="Total Requests" value=total/>
            <SummaryCard title="Deny Rate" value=deny_rate/>
            <SummaryCard title="p95 Latency" value=p95/>
            <SummaryCard title="Unique Keys" value=unique_keys/>
            <SummaryCard title="Unique Devices" value=unique_devices/>
        </div>
    }
}

#[component]
fn SummaryCard(title: &'static str, value: String) -> impl IntoView {
    view! {
        <div class="management-card analytics-metric">
            <p class="analytics-metric-title">{title}</p>
            <p class="analytics-metric-value text-2xl">{value}</p>
        </div>
    }
}
