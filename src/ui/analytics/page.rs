use crate::server::analytics_service::{
    effective_granularity, AnalyticsRange, AnalyticsSnapshot, RateLimitUsageSnapshot,
    TimeGranularity,
};
use crate::services::{get_analytics_snapshot, get_rate_limit_usage};
use crate::ui::analytics::panels::{
    render_analytics_charts, render_usage_chart, DenialReasonsPanel, LatencyPanel, TrafficPanel,
    UsageChart,
};
use crate::ui::analytics::summary_cards::SummaryCards;
use crate::ui::analytics::tables::{key_label, BusiestKeysTable, QuotaPressureTable};
use crate::ui::design::{Button, ButtonVariant, PageHeader, Select};
use crate::ui::shell::layout::Layout;
use leptos::prelude::*;

/// Default auto-refresh cadence, in seconds — the dropdown's initial pick.
/// `0` is the "Off" sentinel: the page loads frozen on its first snapshot and
/// polls nothing until the admin picks a live cadence. Each tick would re-run
/// the full analytics query batch against a memory-capped ClickHouse, so
/// defaulting to Off keeps idle dashboards from generating sustained load.
const DEFAULT_REFRESH_SECS: u64 = 0;

/// Auto-refresh dropdown options as `(label, seconds)`. `0` is the "Off"
/// sentinel — a `0`-second interval means "don't poll", so the page freezes on
/// the current snapshot until the admin picks a live cadence again.
const REFRESH_OPTIONS: [(&str, u64); 5] =
    [("Off", 0), ("5s", 5), ("15s", 15), ("30s", 30), ("60s", 60)];

/// Parse a non-empty string to `Some(i64)`, empty string to `None`. The
/// dropdown stores the key id as a string (HTML value attributes are always
/// strings); this converts back for the server fn param.
fn parse_key_id(s: String) -> Option<i64> {
    if s.is_empty() {
        None
    } else {
        s.parse::<i64>().ok()
    }
}

#[component]
pub fn AnalyticsPage() -> impl IntoView {
    let range = RwSignal::new(AnalyticsRange::Last30d);
    // Daily (30 buckets over 30d) rather than a finer bucket: a lighter first
    // paint against the memory-capped ClickHouse. The bucket selector still
    // offers Hourly/Minutely for a finer view on demand.
    let granularity = RwSignal::new(TimeGranularity::Daily);
    let selected_key = RwSignal::new(String::new());
    // `0` is the "Off" sentinel — see `REFRESH_OPTIONS`.
    let refresh_secs = RwSignal::new(DEFAULT_REFRESH_SECS);

    let snapshot = Resource::new(
        move || (range.get(), granularity.get()),
        |(r, g)| get_analytics_snapshot(r, g),
    );
    let usage_resource = Resource::new(
        move || (range.get(), granularity.get(), selected_key.get()),
        |(r, g, k)| get_rate_limit_usage(r, parse_key_id(k), g),
    );

    // Keep the last successful report visible during polling and transient failures.
    let last_good = RwSignal::new(None::<AnalyticsSnapshot>);

    Effect::new(move || {
        if let Some(Ok(snap)) = snapshot.get() {
            render_analytics_charts(&snap, range.get_untracked() == AnalyticsRange::Last24h);
            last_good.set(Some(snap));
        }
    });

    #[cfg(any(feature = "hydrate", feature = "csr"))]
    on_cleanup(crate::ui::analytics::panels::clear_analytics_charts);

    let report = Signal::derive(move || {
        snapshot
            .get()
            .and_then(Result::ok)
            .or_else(|| last_good.get())
    });
    // Auto-refresh: tick at the admin-chosen cadence and refetch, skipping
    // ticks while the tab is hidden so background tabs don't hammer ClickHouse.
    // The interval is rebuilt whenever `refresh_secs` changes — the prior
    // handle is cleared first (held in a `StoredValue` so re-runs and final
    // disposal both reach it) or timers leak across cadence switches and
    // client-side navigations. A `0` cadence ("Off") tears the timer down and
    // installs none, freezing the page on the current snapshot.
    let timer = StoredValue::new(None::<leptos::prelude::IntervalHandle>);
    let clear_timer = move || {
        timer.update_value(|slot| {
            if let Some(handle) = slot.take() {
                handle.clear();
            }
        });
    };
    Effect::new(move |_| {
        let secs = refresh_secs.get();
        clear_timer();
        if secs == 0 {
            return;
        }
        let handle = set_interval_with_handle(
            move || {
                if !document().hidden() {
                    snapshot.refetch();
                    usage_resource.refetch();
                }
            },
            std::time::Duration::from_secs(secs),
        );
        match handle {
            Ok(handle) => timer.set_value(Some(handle)),
            // Don't fail silently — a dead timer would leave the dropdown
            // showing a live cadence while nothing refetches.
            Err(e) => leptos::logging::warn!("analytics auto-refresh timer failed to start: {e:?}"),
        }
    });
    on_cleanup(clear_timer);

    let retry = move |_| {
        snapshot.refetch();
        usage_resource.refetch();
    };
    let totals = Signal::derive(move || {
        report.get().map_or((0, 0), |snap| {
            let allowed = snap.summary.total.saturating_sub(snap.summary.denied);
            (allowed, snap.summary.denied)
        })
    });
    let has_latency =
        Signal::derive(move || report.get().is_some_and(|s| s.summary.p95_us.is_some()));
    let has_denials =
        Signal::derive(move || report.get().is_some_and(|s| !s.denial_reasons.is_empty()));

    // When the picked granularity is too fine for the window it's coerced up
    // (see `effective_bucket_seconds`); tell the admin what they're actually
    // looking at rather than silently swapping the resolution under them.
    let coercion_note = move || {
        let r = range.get();
        let g = granularity.get();
        let effective = effective_granularity(r, g);
        (effective != g).then(|| {
            format!(
                "{} is too fine for this window — showing {} buckets.",
                g.label(),
                effective.label().to_lowercase()
            )
        })
    };

    view! {
        <Layout active_tab="analytics">
            <div class="management-page analytics-view">
                <div class="management-header">
                    <PageHeader
                        title="Analytics"
                        subtitle="Monitor authentication traffic, latency, and rate-limit usage."
                    />
                </div>
                <div class="management-card analytics-controls">
                    <div class="analytics-range" role="group" aria-label="Time window">
                        <button
                            type="button"
                            aria-pressed=move || (range.get() == AnalyticsRange::Last24h).to_string()
                            on:click=move |_| range.set(AnalyticsRange::Last24h)
                        >"24 Hours"</button>
                        <button
                            type="button"
                            aria-pressed=move || (range.get() == AnalyticsRange::Last7d).to_string()
                            on:click=move |_| range.set(AnalyticsRange::Last7d)
                        >"7 Days"</button>
                        <button
                            type="button"
                            aria-pressed=move || (range.get() == AnalyticsRange::Last30d).to_string()
                            on:click=move |_| range.set(AnalyticsRange::Last30d)
                        >"30 Days"</button>
                    </div>
                    <label class="analytics-control" for="analytics-bucket">
                        "Bucket"
                        <select
                            id="analytics-bucket"
                            class="rounded-control border px-3 py-1.5"
                            aria-label="Bucket granularity"
                            prop:value=move || granularity.get().as_value().to_string()
                            on:change=move |ev| granularity.set(
                                TimeGranularity::from_value(&event_target_value(&ev))
                            )
                        >
                            {TimeGranularity::ALL.into_iter().map(|g| view! {
                                <option value=g.as_value()>{g.label()}</option>
                            }).collect::<Vec<_>>()}
                        </select>
                    </label>
                    <label class="analytics-control" for="analytics-refresh">
                        "Auto-refresh"
                        <select
                            id="analytics-refresh"
                            class="rounded-control border px-3 py-1.5"
                            aria-label="Auto-refresh interval"
                            prop:value=move || refresh_secs.get().to_string()
                            on:change=move |ev| refresh_secs.set(
                                event_target_value(&ev).parse::<u64>().unwrap_or(DEFAULT_REFRESH_SECS)
                            )
                        >
                            {REFRESH_OPTIONS.into_iter().map(|(label, secs)| view! {
                                <option value=secs.to_string()>{label}</option>
                            }).collect::<Vec<_>>()}
                        </select>
                    </label>
                    {move || coercion_note().map(|note| view! {
                        <p class="analytics-note" role="status">{note}</p>
                    })}
                </div>

                <Transition fallback=|| view! {
                    <div class="management-state management-card" role="status">"Loading analytics…"</div>
                }>
                    {move || matches!(snapshot.get(), Some(Err(_))).then(|| view! {
                        <div class="management-state management-card" role="alert">
                            <h2>"Failed to load analytics"</h2>
                            {move || report.get().is_some().then(|| view! { <p>"Showing the last available report."</p> })}
                            <Button
                                variant=ButtonVariant::Secondary
                                on_click=Callback::new(retry)
                            >"Try again"</Button>
                        </div>
                    })}
                    <Show when=move || report.get().is_some()>
                        <div class="analytics-report">
                            {move || report.get().map(|snap| view! { <SummaryCards summary=snap.summary/> })}
                            <TrafficPanel totals=totals/>
                            <div class="analytics-group">
                                <LatencyPanel has_latency=has_latency/>
                                <DenialReasonsPanel has_denials=has_denials/>
                            </div>
                            <UsageReport resource=usage_resource range=range selected_key=selected_key/>
                            <div class="analytics-group analytics-table-group">
                                {move || report.get().map(|snap| view! {
                                    <BusiestKeysTable rows=snap.busiest_keys/>
                                    <QuotaPressureTable rows=snap.quota_pressure/>
                                })}
                            </div>
                        </div>
                    </Show>
                </Transition>
            </div>
        </Layout>
    }
}

#[component]
fn UsageReport(
    resource: Resource<Result<RateLimitUsageSnapshot, ServerFnError>>,
    range: RwSignal<AnalyticsRange>,
    selected_key: RwSignal<String>,
) -> impl IntoView {
    let last_good = RwSignal::new(None::<RateLimitUsageSnapshot>);
    Effect::new(move || {
        if let Some(Ok(snap)) = resource.get() {
            render_usage_chart(&snap, range.get_untracked() == AnalyticsRange::Last24h);
            last_good.set(Some(snap));
        }
    });

    let report = Signal::derive(move || {
        resource
            .get()
            .and_then(Result::ok)
            .or_else(|| last_good.get())
    });
    let key_options = Memo::new(move |previous: Option<&Vec<(String, String)>>| {
        let selected = selected_key.get();
        let mut options = report.get().map_or_else(Vec::new, |snap| {
            snap.available_keys
                .into_iter()
                .map(|key| {
                    let label = key_label(key.username.as_deref(), &key.auth_key);
                    (key.auth_key_id.to_string(), label)
                })
                .collect()
        });
        // Keep a selected key visible when the new window has no events for it.
        if !selected.is_empty() && !options.iter().any(|(id, _)| id == &selected) {
            if let Some(option) =
                previous.and_then(|keys| keys.iter().find(|(id, _)| id == &selected))
            {
                options.push(option.clone());
            }
        }
        options
    });
    let ready = Signal::derive(move || report.get().is_some());
    let has_data = Signal::derive(move || {
        report
            .get()
            .is_some_and(|s| s.buckets.iter().any(|b| b.usage > 0.0))
    });
    let load_failed = move || matches!(resource.get(), Some(Err(_)));

    view! {
        <section class="management-card analytics-panel" aria-labelledby="usage-heading">
            <div class="analytics-panel-header">
                <h2 class="analytics-panel-title" id="usage-heading">"Rate-limit usage consumed"</h2>
                <label class="analytics-control analytics-user" for="analytics-key-filter">
                    "Filter by user"
                    <Select value=selected_key id="analytics-key-filter">
                        <option value="">"All users"</option>
                        <For each=move || key_options.get() key=Clone::clone let:option>
                            {
                                let (value, label) = option;
                                let selection = value.clone();
                                view! {
                                    <option
                                        value=value
                                        selected=move || selected_key.get() == selection
                                    >{label}</option>
                                }
                            }
                        </For>
                    </Select>
                </label>
            </div>
            <Show when=load_failed>
                <div class="management-error" role="alert">
                    "Failed to load rate-limit usage."
                    {move || ready.get().then_some(" Showing the last available usage.")}
                    <button
                        type="button"
                        class="ml-2 font-medium underline"
                        on:click=move |_| resource.refetch()
                    >"Try again"</button>
                </div>
            </Show>
            <Show when=move || ready.get() || !load_failed()>
                <UsageChart has_data=has_data ready=ready/>
            </Show>
        </section>
    }
}
