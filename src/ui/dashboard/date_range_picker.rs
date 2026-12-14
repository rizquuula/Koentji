use leptos::prelude::*;

#[component]
pub fn DateRangePicker(date_range: RwSignal<(String, String, String)>) -> impl IntoView {
    let selection = RwSignal::new(date_range.get_untracked().0);
    let start_date = RwSignal::new(String::new());
    let end_date = RwSignal::new(String::new());

    view! {
        <div class="dashboard-date">
            <label for="dashboard-date-range">"Creation date"</label>
            <div class="dashboard-date-select">
                <svg aria-hidden="true" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.65" stroke-linecap="round" stroke-linejoin="round">
                    <rect x="3.5" y="5.5" width="17" height="15" rx="2"/>
                    <path d="M7.5 3.5v4m9-4v4m-13 3h17"/>
                </svg>
                <select
                    id="dashboard-date-range"
                    prop:value=move || selection.get()
                    on:change=move |ev| {
                        let next = event_target_value(&ev);
                        selection.set(next.clone());
                        if next != "custom" {
                            date_range.set((next, String::new(), String::new()));
                        }
                    }
                >
                    <option value="all">"All Time"</option>
                    <option value="7d">"Last 7 Days"</option>
                    <option value="30d">"Last 30 Days"</option>
                    <option value="90d">"Last 90 Days"</option>
                    <option value="custom">"Custom Range"</option>
                </select>
                <svg aria-hidden="true" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round">
                    <path d="m7 10 5 5 5-5"/>
                </svg>
            </div>
        </div>
        <Show when=move || selection.get() == "custom">
            <form
                class="dashboard-custom-range"
                aria-label="Custom creation date range"
                on:submit=move |ev| {
                    ev.prevent_default();
                    let start = start_date.get_untracked();
                    let end = end_date.get_untracked();
                    if !start.is_empty() && !end.is_empty() && start <= end {
                        date_range.set(("custom".to_string(), start, end));
                    }
                }
            >
                <label>
                    "From (UTC)"
                    <input
                        type="date"
                        required
                        max=move || end_date.get()
                        prop:value=move || start_date.get()
                        on:input=move |ev| start_date.set(event_target_value(&ev))
                    />
                </label>
                <label>
                    "To (UTC)"
                    <input
                        type="date"
                        required
                        min=move || start_date.get()
                        prop:value=move || end_date.get()
                        on:input=move |ev| end_date.set(event_target_value(&ev))
                    />
                </label>
                <button class="dashboard-secondary" type="submit">"Apply"</button>
            </form>
        </Show>
    }
}
