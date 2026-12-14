use leptos::prelude::*;
use wasm_bindgen::prelude::*;

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(js_name = renderDashboardChart)]
    fn render_dashboard_chart(id: &str, data_json: &str);

    #[cfg(target_arch = "wasm32")]
    #[wasm_bindgen(js_name = destroyDashboardChart)]
    fn destroy_dashboard_chart(id: &str);
}

#[derive(Clone, Copy)]
pub enum ChartKind {
    Trend,
    Subscription,
    Usage,
}

impl ChartKind {
    fn presentation(
        self,
    ) -> (
        &'static str,
        &'static str,
        &'static str,
        &'static str,
        &'static str,
    ) {
        match self {
            Self::Trend => (
                "trend-chart",
                "Daily Creation Trend",
                "Keys created per day in the selected range.",
                "Date",
                "No keys created in this range",
            ),
            Self::Subscription => (
                "subscription-chart",
                "Subscription Distribution",
                "Keys in the selected date range, grouped by tier.",
                "Tier",
                "No keys in this range",
            ),
            Self::Usage => (
                "rate-limit-chart",
                "Rate Limit Usage",
                "Daily quota used by non-revoked keys in the selected range.",
                "Quota used",
                "No eligible keys in this range",
            ),
        }
    }
}

#[component]
pub fn ChartPanel(kind: ChartKind, rows: Vec<(String, i64)>) -> impl IntoView {
    let (id, title, description, column, empty_text) = kind.presentation();

    let body = if rows.is_empty() {
        view! { <p class="dashboard-empty dashboard-chart-empty">{empty_text}</p> }.into_any()
    } else {
        let data = serde_json::to_string(&rows).expect("chart data serializes");
        Effect::new(move || render_dashboard_chart(id, &data));
        on_cleanup(move || {
            #[cfg(target_arch = "wasm32")]
            destroy_dashboard_chart(id);
        });

        view! {
            <div class="dashboard-plot">
                <canvas id=id aria-hidden="true"></canvas>
                <p class="dashboard-plot-fallback">"Chart unavailable. Open the data table to see the values."</p>
            </div>
            <details class="dashboard-chart-data">
                <summary>"View data" <span class="sr-only">{format!(" for {title}")}</span></summary>
                <div class="dashboard-chart-data-scroll">
                    <table>
                        <thead>
                            <tr><th scope="col">{column}</th><th scope="col">"Keys"</th></tr>
                        </thead>
                        <tbody>
                            {rows.into_iter().map(|(label, count)| view! {
                                <tr><td>{label}</td><td>{count}</td></tr>
                            }).collect_view()}
                        </tbody>
                    </table>
                </div>
            </details>
        }.into_any()
    };

    view! {
        <div class="dashboard-panel dashboard-chart">
            <div class="dashboard-panel-header">
                <div>
                    <h2>{title}</h2>
                    <p>{description}</p>
                </div>
            </div>
            {body}
        </div>
    }
}
