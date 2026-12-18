use super::key_row::KeyRow;
use crate::models::{AuthenticationKey, KeyListResponse};
use leptos::prelude::*;

#[component]
pub fn KeyTable(
    #[prop(into)] data: Signal<Option<KeyListResponse>>,
    #[prop(into)] filtered: Signal<bool>,
    #[prop(into)] on_edit: Callback<AuthenticationKey>,
    #[prop(into)] on_revoke: Callback<(i32, String)>,
    #[prop(into)] on_unrevoke: Callback<(i32, String)>,
    #[prop(into)] on_reset: Callback<(i32, String)>,
    #[prop(into)] on_reset_device: Callback<AuthenticationKey>,
    #[prop(into)] reset_device_disabled: Signal<bool>,
    #[prop(into)] page: Signal<i32>,
    #[prop(into)] on_page_change: Callback<i32>,
) -> impl IntoView {
    let total_pages = move || {
        data.with(|data| {
            data.as_ref()
                .map(|data| (data.total as u64).div_ceil(data.per_page as u64).max(1))
                .unwrap_or(1)
        })
    };

    // Keep the stable For/Show branches under tbody so the server markup
    // retains the markers that hydration uses to attach dynamic rows.
    let rows = Signal::derive(move || data.get().map(|data| data.keys).unwrap_or_default());
    let is_empty = Signal::derive(move || {
        data.with(|data| data.as_ref().is_some_and(|data| data.keys.is_empty()))
    });

    view! {
        <div class="keys-table-card">
            <table class="keys-table" role="table">
                <caption class="sr-only">"API keys"</caption>
                <colgroup>
                    <col class="keys-col-value"/>
                    <col class="keys-col-value"/>
                    <col class="keys-col-v3-device"/>
                    <col class="keys-col-user"/>
                    <col class="keys-col-subscription"/>
                    <col class="keys-col-status"/>
                    <col class="keys-col-quota"/>
                    <col class="keys-col-date"/>
                    <col class="keys-col-actions"/>
                </colgroup>
                <thead role="rowgroup">
                    <tr role="row">
                        <th scope="col" role="columnheader">"API key"</th>
                        <th scope="col" role="columnheader">"Device ID"</th>
                        <th scope="col" role="columnheader">"V3 Device"</th>
                        <th scope="col" role="columnheader">"User"</th>
                        <th scope="col" role="columnheader">"Subscription"</th>
                        <th scope="col" role="columnheader">"Status"</th>
                        <th scope="col" role="columnheader">"Quota remaining"</th>
                        <th scope="col" role="columnheader">"Created"</th>
                        <th scope="col" role="columnheader">"Actions"</th>
                    </tr>
                </thead>
                <tbody role="rowgroup">
                    <For each=move || rows.get() key=|key| (key.id, key.row_version()) let:key>
                        <KeyRow
                            key=key
                            on_edit=on_edit
                            on_revoke=on_revoke
                            on_unrevoke=on_unrevoke
                            on_reset=on_reset
                            on_reset_device=on_reset_device
                            reset_device_disabled=reset_device_disabled
                        />
                    </For>
                    <Show when=move || is_empty.get()>
                        <tr class="keys-empty-row" role="row">
                            <td colspan="9" role="cell">
                                <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" aria-hidden="true">
                                    <path stroke-linecap="round" stroke-linejoin="round" stroke-width="1.6" d="M15 8a5 5 0 1 0-4.6 7H3v4h4v-2h3v-2m5-5h.01"/>
                                </svg>
                                <p>{move || if filtered.get() { "No API keys match" } else { "No API keys found" }}</p>
                                <span>{move || {
                                    if filtered.get() {
                                        "Try a different search or clear the filters."
                                    } else if page.get() > 1 {
                                        "Go back to see earlier results."
                                    } else if data.with(|list| list.as_ref().is_some_and(|list| list.hide_revoked)) {
                                        "Turn off Hide revoked to include revoked keys."
                                    } else {
                                        "Create an API key to grant access to a device."
                                    }
                                }}</span>
                            </td>
                        </tr>
                    </Show>
                </tbody>
            </table>
            <div class="keys-table-footer">
                <span aria-live="polite">
                    {move || data.with(|data| {
                        data.as_ref().map(|data| {
                            if data.keys.is_empty() {
                                return format!("{} API keys", data.total);
                            }
                            if data.total == 1 { return "1 API key".to_string(); }
                            let first = i64::from(data.page - 1) * i64::from(data.per_page) + 1;
                            let last = first + data.keys.len() as i64 - 1;
                            format!("{first}–{last} of {} API keys", data.total)
                        })
                    })}
                </span>
                <Show when=move || { total_pages() > 1 || page.get() > 1 }>
                    <nav aria-label="API key pages" class="keys-pagination">
                        <button
                            type="button"
                            class="keys-button keys-button-secondary"
                            disabled=move || page.get() <= 1
                            on:click=move |_| on_page_change.run(page.get() - 1)
                        >
                            "Previous"
                        </button>
                        <button
                            type="button"
                            class="keys-button keys-button-secondary"
                            disabled=move || { page.get() as u64 >= total_pages() }
                            on:click=move |_| on_page_change.run(page.get() + 1)
                        >
                            "Next"
                        </button>
                    </nav>
                </Show>
            </div>
        </div>
    }
}
