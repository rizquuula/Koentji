use crate::server::analytics_service::UsageKeyOption;
use crate::services::search_usage_keys;
use crate::ui::shell::layout::Icon;
use leptos::prelude::*;
use std::time::Duration;
use wasm_bindgen::JsCast;

#[derive(Clone, PartialEq)]
enum Lookup {
    Browse,
    Pending,
    Matches(Vec<UsageKeyOption>),
    Failed,
}

fn owner(key: &UsageKeyOption) -> &str {
    key.username
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("Unnamed key")
}

fn move_cursor(index: usize, len: usize, down: bool) -> usize {
    if len == 0 {
        0
    } else if down {
        (index + 1) % len
    } else {
        (index + len - 1) % len
    }
}

// Scroll only the options list. Moving the entire page would displace the usage chart.
fn reveal_option(index: usize) {
    let Some(item) = document()
        .get_element_by_id(&format!("usage-option-{index}"))
        .and_then(|e| e.dyn_into::<web_sys::HtmlElement>().ok())
    else {
        return;
    };
    let Some(list) = item.parent_element() else {
        return;
    };
    let top = item.offset_top();
    let bottom = top + item.offset_height();
    if top < list.scroll_top() {
        list.set_scroll_top(top);
    } else if bottom > list.scroll_top() + list.client_height() {
        list.set_scroll_top(bottom - list.client_height());
    }
}

#[component]
pub(super) fn UsageFilter(
    options: Memo<Vec<UsageKeyOption>>,
    selected: RwSignal<Option<UsageKeyOption>>,
) -> impl IntoView {
    let input = NodeRef::<leptos::html::Input>::new();
    let open = RwSignal::new(false);
    let active = RwSignal::new(0usize);
    let lookup = RwSignal::new(Lookup::Browse);
    let timer = StoredValue::new(None::<TimeoutHandle>);
    let generation = StoredValue::new(0u64);
    let cancel = move || {
        timer.update_value(|slot| {
            if let Some(handle) = slot.take() {
                handle.clear();
            }
        });
        generation.update_value(|value| *value += 1);
    };
    on_cleanup(cancel);
    let close = move || {
        cancel();
        open.set(false);
        active.set(0);
        lookup.set(Lookup::Browse);
        if let Some(field) = input.get_untracked() {
            field.set_value("");
        }
    };

    // Only the chosen numeric ID reaches the chart resource. Keep the draft out of
    // navigation, analytics and persistent storage, and ignore late search responses.
    let search = move |ev| {
        cancel();
        open.set(true);
        active.set(0);
        let query = event_target_value(&ev);
        if query.trim().is_empty() {
            lookup.set(Lookup::Browse);
            return;
        }
        lookup.set(Lookup::Pending);
        let request = generation.get_value();
        let handle = set_timeout_with_handle(
            move || {
                leptos::task::spawn_local(async move {
                    let result = search_usage_keys(query).await;
                    if generation.try_get_value() == Some(request) {
                        lookup.set(match result {
                            Ok(keys) => Lookup::Matches(keys),
                            Err(_) => Lookup::Failed,
                        });
                    }
                });
            },
            Duration::from_millis(250),
        );
        match handle {
            Ok(handle) => timer.set_value(Some(handle)),
            Err(_) => lookup.set(Lookup::Failed),
        }
    };
    let rows = Memo::new(move |_| match lookup.get() {
        Lookup::Browse => std::iter::once(None)
            .chain(options.get().into_iter().map(Some))
            .collect::<Vec<_>>(),
        Lookup::Matches(keys) => keys.into_iter().map(Some).collect(),
        _ => Vec::new(),
    });
    let choose = move |index| {
        if let Some(key) = rows.with_untracked(|items| items.get(index).cloned()) {
            selected.set(key);
            close();
        }
    };
    let keydown = move |ev: leptos::ev::KeyboardEvent| {
        if ev.is_composing() {
            return;
        }
        match ev.key().as_str() {
            "ArrowDown" | "ArrowUp" => {
                ev.prevent_default();
                let down = ev.key() == "ArrowDown";
                let len = rows.with_untracked(Vec::len);
                let next = if !open.get_untracked() && down {
                    0
                } else {
                    move_cursor(active.get_untracked(), len, down)
                };
                open.set(true);
                active.set(next);
                request_animation_frame(move || reveal_option(next));
            }
            "Enter" if open.get_untracked() => {
                ev.prevent_default();
                choose(active.get_untracked());
            }
            "Escape" if open.get_untracked() => {
                ev.prevent_default();
                close();
            }
            _ => {}
        }
    };
    let status = move || {
        lookup.with(|state| match state {
            Lookup::Browse => "Most active in this window".to_string(),
            Lookup::Pending => "Searching…".to_string(),
            Lookup::Failed => "Search failed. Edit your search to retry.".to_string(),
            Lookup::Matches(keys) => match keys.len() {
                0 => "No matches. Try a different key or name.".to_string(),
                1 => "1 matching key".to_string(),
                n => format!("Showing {n} matching keys"),
            },
        })
    };

    view! {
        <div class="analytics-panel-header">
            <div class="usage-heading">
                <h2 class="analytics-panel-title" id="usage-heading">"Rate-limit usage consumed"</h2>
                <div class="usage-scope" aria-live="polite">
                    {move || match selected.get() {
                        None => view! { <span>"All users"</span> }.into_any(),
                        Some(key) => view! {
                            <button type="button" class="usage-chip" title="Clear usage filter"
                                aria-label=format!("Clear usage filter for {} · #{}", owner(&key), key.auth_key_id)
                                on:click=move |_| selected.set(None)>
                                <span>{owner(&key).to_owned()}</span>
                                <code>{format!("{} · #{}", key.auth_key, key.auth_key_id)}</code>
                                <Icon path="M6 6l12 12M6 18 18 6"/>
                            </button>
                        }.into_any()
                    }}
                </div>
            </div>
            <div class="usage-picker">
                <label class="sr-only" for="analytics-key-filter">"Filter by user or API key"</label>
                <div class="usage-field">
                    <Icon path="M20 20l-5-5m2-5a7 7 0 1 1-14 0 7 7 0 0 1 14 0Z"/>
                    <input id="analytics-key-filter" node_ref=input type="search" role="combobox"
                        placeholder="Search by key or name" autocomplete="off" autocapitalize="off"
                        spellcheck="false" aria-autocomplete="list" aria-controls=move || open.get().then_some("usage-options")
                        aria-expanded=move || open.get().to_string()
                        aria-activedescendant=move || (open.get() && active.get() < rows.with(Vec::len))
                            .then(|| format!("usage-option-{}", active.get()))
                        on:focus=move |_| open.set(true) on:click=move |_| open.set(true)
                        on:input=search on:keydown=keydown on:blur=move |_| close()/>
                    <Icon path="M6 9l6 6 6-6"/>
                </div>
                <Show when=move || open.get()>
                    <div class="usage-menu" on:mousedown=move |ev| ev.prevent_default()>
                        <p role="status">{status}</p>
                        <div role="listbox" id="usage-options" aria-label="Usage keys">
                            {move || rows.get().into_iter().enumerate().map(|(index, item)| {
                                let id = item.as_ref().map(|k| k.auth_key_id);
                                let chosen = move || selected.with(|s| s.as_ref().map(|k| k.auth_key_id) == id);
                                view! {
                                    <div role="option" id=format!("usage-option-{index}")
                                        aria-selected=move || chosen().to_string()
                                        class:highlighted=move || active.get() == index
                                        on:click=move |_| {
                                            choose(index);
                                            // Dismiss the on-screen keyboard after a pointer selection.
                                            if let Some(field) = input.get_untracked() {
                                                let _ = field.blur();
                                            }
                                        }>
                                        {match item {
                                            None => view! { <strong>"All users"</strong> }.into_any(),
                                            Some(key) => view! {
                                                <div>
                                                    <strong>{owner(&key).to_owned()}</strong>
                                                    <code>{key.auth_key}</code>
                                                </div>
                                                <small>{format!("#{}", key.auth_key_id)}</small>
                                            }.into_any(),
                                        }}
                                        <Icon path="M5 12l5 5L20 7"/>
                                    </div>
                                }
                            }).collect_view()}
                        </div>
                    </div>
                </Show>
            </div>
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keyboard_navigation_wraps_and_handles_empty_results() {
        assert_eq!(move_cursor(0, 0, false), 0);
        assert_eq!(move_cursor(0, 0, true), 0);
        assert_eq!(move_cursor(0, 3, false), 2);
        assert_eq!(move_cursor(2, 3, true), 0);
        assert_eq!(move_cursor(1, 3, false), 0);
    }
}
