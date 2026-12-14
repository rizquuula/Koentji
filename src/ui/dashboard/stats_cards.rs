use crate::models::DashboardStats;
use leptos::prelude::*;

#[component]
pub fn StatsCards(stats: DashboardStats, all_time: Signal<bool>) -> impl IntoView {
    view! {
        <div class="dashboard-metrics">
            <StatCard title="Total Keys" value=stats.total kind="total" href="/keys" all_time=all_time
                icon="M15 8h.01m5.5 1.5a5.5 5.5 0 0 1-7.2 5.23L10 18H7.5v2.5h-4v-4l6.77-6.77A5.5 5.5 0 1 1 20.5 9.5Z"/>
            <StatCard title="Active Keys" value=stats.active kind="active" href="/keys?status=active" all_time=all_time
                icon="M12 21a9 9 0 1 0 0-18 9 9 0 0 0 0 18Zm-4-9 2.5 2.5L16 9"/>
            <StatCard title="Expired Keys" value=stats.expired kind="expired" href="/keys?status=expired" all_time=all_time
                icon="M12 21a9 9 0 1 0 0-18 9 9 0 0 0 0 18Zm0-13v4l2.5 2"/>
            <StatCard title="Revoked Keys" value=stats.deleted kind="revoked" href="/keys?status=revoked" all_time=all_time
                icon="M12 21c4-2 7-4.5 7-8.5V6.2L12 3 5 6.2v6.3C5 16.5 8 19 12 21Zm-2.5-12 5 5m0-5-5 5"/>
        </div>
    }
}

#[component]
fn StatCard(
    title: &'static str,
    value: i64,
    kind: &'static str,
    href: &'static str,
    all_time: Signal<bool>,
    icon: &'static str,
) -> impl IntoView {
    let contents = move || {
        view! {
            <div class="dashboard-metric-top">
                <span class="dashboard-icon" data-tone=kind>
                    <svg aria-hidden="true" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round">
                        <path d=icon/>
                    </svg>
                </span>
                <Show when=move || all_time.get()>
                    <svg class="dashboard-metric-arrow" aria-hidden="true" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.65" stroke-linecap="round" stroke-linejoin="round">
                        <path d="M7 17 17 7M7 7h10v10"/>
                    </svg>
                </Show>
            </div>
            <p class="dashboard-metric-label">{title}</p>
            <p class="text-2xl dashboard-metric-value">{value}</p>
        }
    };

    move || {
        if all_time.get() {
            view! { <a class="dashboard-metric" href=href>{contents()}</a> }.into_any()
        } else {
            view! { <div class="dashboard-metric">{contents()}</div> }.into_any()
        }
    }
}
