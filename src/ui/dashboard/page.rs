use crate::server::insights_service::get_dashboard_insights;
use crate::server::stats_service::get_dashboard_stats;
use crate::ui::dashboard::activity_feed::ActivityFeed;
use crate::ui::dashboard::charts::{ChartKind, ChartPanel};
use crate::ui::dashboard::date_range_picker::DateRangePicker;
use crate::ui::dashboard::expiring_keys::ExpiringKeys;
use crate::ui::dashboard::key_hygiene::KeyHygiene;
use crate::ui::dashboard::stats_cards::StatsCards;
use crate::ui::dashboard::tier_health::TierHealthPanel;
use crate::ui::shell::layout::Layout;
use crate::ui::tz::use_tz_offset;
use leptos::prelude::*;

#[component]
pub fn DashboardPage() -> impl IntoView {
    let date_range = RwSignal::new(("all".to_string(), String::new(), String::new()));
    let tz = use_tz_offset();

    let stats = Resource::new(
        move || (date_range.get(), tz.get()),
        move |((range, start, end), tz)| get_dashboard_stats(range, start, end, tz),
    );
    let all_time = Signal::derive(move || date_range.get().0 == "all");

    // Expiration, activity, tier health, and hygiene use the current inventory.
    let insights = Resource::new(|| (), move |_| get_dashboard_insights());
    let insights_data = Signal::derive(move || insights.get().and_then(Result::ok));

    view! {
        <Layout active_tab="dashboard">
            <div class="dashboard">
                <header class="dashboard-heading">
                    <div>
                        <h1>"Dashboard"</h1>
                        <p>"Monitor API keys, usage, and upcoming expirations."</p>
                    </div>
                    <a class="action-link dashboard-primary" href="/keys?create=true" rel="external">
                        <svg aria-hidden="true" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round">
                            <path d="M12 5v14M5 12h14"/>
                        </svg>
                        "Create Key"
                    </a>
                </header>

                <section class="dashboard-overview" aria-labelledby="key-overview-title">
                    <div class="dashboard-section-header">
                        <div>
                            <h2 id="key-overview-title">"Key overview"</h2>
                            <p>"Current status of keys created in the selected range."</p>
                        </div>
                        <DateRangePicker date_range=date_range/>
                    </div>
                    <Suspense fallback=|| view! { <DashboardLoading label="Loading key statistics…" cards=true/> }>
                        {move || stats.get().map(|result| match result {
                            Ok(data) => view! {
                                <StatsCards stats=data all_time=all_time/>
                            }.into_any(),
                            Err(_) => view! {
                                <DashboardError message="Couldn’t load key statistics." retry=Callback::new(move |_| stats.refetch())/>
                            }.into_any(),
                        })}
                    </Suspense>
                </section>

                <div class="dashboard-featured">
                    <Suspense fallback=|| view! { <DashboardLoading label="Checking upcoming expirations…" /> }>
                        {move || insights.get().map(|result| match result {
                            Ok(_) => view! { <ExpiringKeys insights=insights_data/> }.into_any(),
                            Err(_) => view! {
                                <DashboardError message="Couldn’t load upcoming expirations." retry=Callback::new(move |_| insights.refetch())/>
                            }.into_any(),
                        })}
                    </Suspense>
                    <Suspense fallback=|| view! { <DashboardLoading label="Loading daily creation trend…" /> }>
                        {move || stats.get().and_then(Result::ok).map(|data| view! {
                            <ChartPanel kind=ChartKind::Trend rows=data.daily_trend/>
                        })}
                    </Suspense>
                </div>

                <Suspense fallback=|| view! { <DashboardLoading label="Loading subscription and rate limit data…" /> }>
                    {move || stats.get().and_then(Result::ok).map(|data| view! {
                        <div class="dashboard-chart-grid">
                            <ChartPanel kind=ChartKind::Subscription rows=data.subscription_distribution/>
                            <ChartPanel kind=ChartKind::Usage rows=data.rate_limit_buckets/>
                        </div>
                    })}
                </Suspense>

                <section class="dashboard-insights" aria-labelledby="dashboard-insights-title">
                    <div class="dashboard-section-header">
                        <div>
                            <h2 id="dashboard-insights-title">"Current insights"</h2>
                            <p>"Latest admin activity and key health across all creation dates."</p>
                        </div>
                    </div>
                    <Suspense fallback=|| view! { <DashboardLoading label="Loading current insights…" /> }>
                        {move || insights.get().map(|result| match result {
                            Ok(_) => view! {
                                <div class="dashboard-insights-grid">
                                    <TierHealthPanel insights=insights_data/>
                                    <ActivityFeed insights=insights_data/>
                                </div>
                                <KeyHygiene insights=insights_data/>
                            }.into_any(),
                            Err(_) => view! {
                                <DashboardError message="Couldn’t load current insights." retry=Callback::new(move |_| insights.refetch())/>
                            }.into_any(),
                        })}
                    </Suspense>
                </section>
            </div>
        </Layout>
    }
}

#[component]
fn DashboardLoading(label: &'static str, #[prop(optional)] cards: bool) -> impl IntoView {
    if cards {
        view! {
            <div class="dashboard-metrics dashboard-metrics-loading" role="status">
                <span class="sr-only">{label}</span>
                {(0..4).map(|_| view! { <div class="dashboard-metric" aria-hidden="true"></div> }).collect_view()}
            </div>
        }
        .into_any()
    } else {
        view! {
            <div class="dashboard-panel dashboard-loading" role="status">
                <span class="dashboard-spinner" aria-hidden="true"></span>
                {label}
            </div>
        }
        .into_any()
    }
}

#[component]
fn DashboardError(message: &'static str, retry: Callback<()>) -> impl IntoView {
    view! {
        <div class="dashboard-panel dashboard-error">
            <p role="alert">{message}</p>
            <button type="button" class="dashboard-secondary" on:click=move |_| retry.run(())>"Try again"</button>
        </div>
    }
}
