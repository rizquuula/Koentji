use super::clipboard::CopyButton;
use crate::domain::authentication::device_id::UNCLAIMED_SENTINEL;
use crate::models::AuthenticationKey;
use crate::services::{
    list_key_subscriptions, list_keys, reset_device, reset_rate_limit, revoke_key,
    set_hide_revoked, unrevoke_key,
};
use crate::ui::design::modal::{ConfirmModal, Modal};
use crate::ui::design::toast::use_toast;
use crate::ui::design::PageHeader;
use crate::ui::keys::key_form::KeyForm;
use crate::ui::keys::key_table::KeyTable;
use crate::ui::shell::layout::Layout;
use leptos::prelude::*;
use leptos_router::hooks::query_signal;
use std::time::Duration;

#[derive(Clone, Copy, PartialEq, Eq)]
enum KeyAction {
    Revoke,
    Unrevoke,
    Reset,
}

#[component]
pub fn KeysPage() -> impl IntoView {
    // Keep the current view shareable. Leptos batches query-signal writes into
    // one navigation, so changing a filter can reset pagination in one step.
    let (page_q, set_page) = query_signal::<i32>("page");
    let (search_q, set_search) = query_signal::<String>("search");
    let (subscription_q, set_subscription) = query_signal::<String>("subscription");
    let (status_q, set_status) = query_signal::<String>("status");
    let (create_q, set_create) = query_signal::<bool>("create");
    let refresh_counter = RwSignal::new(0u32);

    let page = Signal::derive(move || page_q.get().unwrap_or(1).max(1));
    let search = Signal::derive(move || search_q.get().unwrap_or_default());
    let subscription_filter = Signal::derive(move || subscription_q.get().unwrap_or_default());
    let status_filter = Signal::derive(move || status_q.get().unwrap_or_default());
    let filtered = Signal::derive(move || {
        !search.get().is_empty()
            || !subscription_filter.get().is_empty()
            || !status_filter.get().is_empty()
    });

    let create_local = RwSignal::new(false);
    let show_create = Signal::derive(move || create_local.get() || create_q.get().unwrap_or(false));
    let close_create = move || {
        create_local.set(false);
        if create_q.get_untracked().unwrap_or(false) {
            set_create.set(None);
        }
    };

    let editing_key = RwSignal::new(None::<AuthenticationKey>);
    let created_key = RwSignal::new(None::<AuthenticationKey>);
    let toast = use_toast();

    let keys_resource = Resource::new(
        move || {
            (
                page.get(),
                search.get(),
                subscription_filter.get(),
                status_filter.get(),
                refresh_counter.get(),
            )
        },
        |(page, search, subscription, status, refresh)| async move {
            (refresh, list_keys(page, search, subscription, status).await)
        },
    );
    let subscriptions = Resource::new(|| (), |_| list_key_subscriptions());
    let keys = Signal::derive(move || keys_resource.get().and_then(|(_, result)| result.ok()));
    let list_failed = move || {
        keys_resource.with(|loaded| loaded.as_ref().is_some_and(|(_, result)| result.is_err()))
    };
    // The previous rows and preference can remain visible during a refresh.
    let list_ready = Signal::derive(move || {
        keys_resource.with(
            |loaded| matches!(loaded, Some((refresh, Ok(_))) if *refresh == refresh_counter.get()),
        )
    });

    // The explicit Revoked view temporarily overrides the saved preference.
    let revoked_only = move || status_filter.with(|status| status == "revoked");
    let hide_revoked = Signal::derive(move || {
        !revoked_only()
            && keys_resource
                .with(|loaded| matches!(loaded, Some((_, Ok(data))) if data.hide_revoked))
    });
    let saving_visibility = RwSignal::new(false);
    let toggle_visibility = move |_| {
        if saving_visibility.get_untracked() {
            return;
        }
        let next = !hide_revoked.get_untracked();
        saving_visibility.set(true);
        leptos::task::spawn_local(async move {
            let result = set_hide_revoked(next).await;
            if result.is_ok() && page.try_get_untracked().is_some_and(|page| page > 1) {
                set_page.set(None);
            } else {
                // Reload even after a lost response to recover the saved value.
                let _ = refresh_counter.try_update(|count| *count += 1);
            }
            let _ = saving_visibility.try_set(false);
            if result.is_err() {
                toast.error("Could not confirm the Hide revoked setting. Please try again.");
            }
        });
    };

    let confirmation = RwSignal::new(None::<(KeyAction, i32, String)>);
    let request_action = move |action, (id, masked_key)| {
        confirmation.set(Some((action, id, masked_key)));
    };
    let action_is = move |action| {
        confirmation.with(|current| {
            current
                .as_ref()
                .is_some_and(|(pending, _, _)| *pending == action)
        })
    };
    let confirmation_message = move |action| {
        confirmation.with(|current| {
            let Some((pending, id, masked_key)) = current.as_ref() else {
                return String::new();
            };
            if *pending != action {
                return String::new();
            }
            match action {
                KeyAction::Revoke => format!(
                    "Revoke {masked_key} (key #{id})? Authentication with this key will be denied until it is unrevoked."
                ),
                KeyAction::Unrevoke => format!(
                    "Unrevoke {masked_key} (key #{id})? The key can authenticate again if it has not expired."
                ),
                KeyAction::Reset => format!(
                    "Reset the quota for {masked_key} (key #{id})? Its remaining quota will be restored to the configured limit."
                ),
            }
        })
    };
    let run_action = Callback::new(move |_| {
        let Some((action, id, _)) = confirmation.get_untracked() else {
            return;
        };
        confirmation.set(None);
        leptos::task::spawn_local(async move {
            let (result, success, failure) = match action {
                KeyAction::Revoke => (
                    revoke_key(id).await,
                    "API key revoked",
                    "Failed to revoke key",
                ),
                KeyAction::Unrevoke => (
                    unrevoke_key(id).await,
                    "API key unrevoked",
                    "Failed to unrevoke key",
                ),
                KeyAction::Reset => (
                    reset_rate_limit(id).await,
                    "Quota reset",
                    "Failed to reset quota",
                ),
            };
            match result {
                Ok(()) => {
                    let _ = refresh_counter.try_update(|count| *count += 1);
                    toast.success(success);
                }
                Err(error) => toast.error(&format!("{failure}. {error}")),
            }
        });
    });
    let cancel_action = Callback::new(move |_| confirmation.set(None));

    let device_confirmation = RwSignal::new(None::<AuthenticationKey>);
    let device_reset_pending = RwSignal::new(false);
    let device_reset_disabled =
        Signal::derive(move || device_reset_pending.get() || !list_ready.get());
    let request_device_reset = Callback::new(move |key| {
        if !device_reset_disabled.get_untracked() {
            device_confirmation.set(Some(key));
        }
    });
    let run_device_reset = Callback::new(move |_| {
        if device_reset_pending.get_untracked() {
            return;
        }
        let Some(key) = device_confirmation.get_untracked() else {
            return;
        };
        device_reset_pending.set(true);
        device_confirmation.set(None);
        leptos::task::spawn_local(async move {
            let result = reset_device(key.id, key.device_id, key.v3_installation_id).await;
            let _ = refresh_counter.try_update(|count| *count += 1);
            let _ = device_reset_pending.try_set(false);
            match result {
                Ok(()) => toast.success("Device reset"),
                Err(ServerFnError::ServerError(message)) => toast.error(&message),
                Err(_) => toast.error(
                    "Could not confirm the reset. Check the refreshed row before trying again.",
                ),
            }
        });
    });

    let search_input = RwSignal::new(search.get_untracked());
    let pending_debounce = StoredValue::new(None::<TimeoutHandle>);
    let cancel_search = move || {
        pending_debounce.update_value(|slot| {
            if let Some(handle) = slot.take() {
                handle.clear();
            }
        });
    };

    // Only typing schedules a query write. Back/forward and Clear Filters
    // cancel edits that have not yet reached the URL.
    let on_search = move |event: leptos::ev::Event| {
        cancel_search();
        let term = event_target_value(&event);
        search_input.set(term.clone());
        let handle = set_timeout_with_handle(
            move || {
                let next = (!term.is_empty()).then_some(term);
                if search_q
                    .try_get_untracked()
                    .is_some_and(|current| current != next)
                {
                    set_search.set(next);
                    set_page.set(None);
                }
            },
            Duration::from_millis(300),
        );
        if let Ok(handle) = handle {
            pending_debounce.set_value(Some(handle));
        }
    };
    Effect::new(move |_| {
        let from_url = search.get();
        if search_input.get_untracked() != from_url {
            cancel_search();
            search_input.set(from_url);
        }
    });
    let clear_filters = move |_| {
        cancel_search();
        search_input.set(String::new());
        set_search.set(None);
        set_subscription.set(None);
        set_status.set(None);
        set_page.set(None);
    };

    view! {
        <Layout active_tab="keys">
            <div class="keys-page">
                <header class="keys-heading">
                    <PageHeader title="API Keys" subtitle="Issue keys, manage access, and monitor quota."/>
                    <button
                        type="button"
                        class="keys-button keys-button-primary"
                        on:click=move |_| create_local.set(true)
                    >
                        <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" aria-hidden="true">
                            <path stroke-linecap="round" stroke-width="2" d="M12 5v14m7-7H5"/>
                        </svg>
                        "Create Key"
                    </button>
                </header>

                {move || created_key.get().map(|key| view! {
                    <CreatedKeyNotice key=key on_close=Callback::new(move |_| created_key.set(None))/>
                })}

                <div class="keys-filter-bar" role="group" aria-label="Filter API keys">
                    <div class="keys-filter-field keys-search-field">
                        <label for="keys-search">"Search"</label>
                        <div class="keys-search">
                            <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" aria-hidden="true">
                                <circle cx="11" cy="11" r="6" stroke-width="1.7"/>
                                <path stroke-linecap="round" stroke-width="1.7" d="m16 16 4 4"/>
                            </svg>
                            <input
                                id="keys-search"
                                type="search"
                                placeholder="Device ID, user, or email"
                                prop:value=move || search_input.get()
                                on:input=on_search
                            />
                        </div>
                    </div>
                    <div class="keys-filter-field">
                        <label for="keys-subscription-filter">"Subscription"</label>
                        <Suspense fallback=|| view! {
                            <select id="keys-subscription-filter" disabled>
                                <option>"Loading subscriptions…"</option>
                            </select>
                        }>
                            {move || subscriptions.get().map(|result| {
                                let failed = result.is_err();
                                let plans = result.unwrap_or_default();
                                let known_names = plans.iter().map(|(name, _)| name.clone()).collect::<Vec<_>>();
                                view! {
                                    <select
                                        id="keys-subscription-filter"
                                        prop:value=move || subscription_filter.get()
                                        on:change=move |event| {
                                            let value = event_target_value(&event);
                                            set_subscription.set((!value.is_empty()).then_some(value));
                                            set_page.set(None);
                                        }
                                    >
                                        <option value="" selected=move || subscription_filter.with(String::is_empty)>"All plans"</option>
                                        {move || {
                                            let selected = subscription_filter.get();
                                            (!selected.is_empty() && !known_names.contains(&selected)).then(|| view! {
                                                <option value=selected.clone() selected>{selected.clone()}</option>
                                            })
                                        }}
                                        {plans.into_iter().map(|(name, label)| {
                                            let option_name = name.clone();
                                            view! { <option value=name selected=move || subscription_filter.with(|selected| selected == &option_name)>{label}</option> }
                                        }).collect_view()}
                                    </select>
                                    {failed.then(|| view! { <p class="keys-filter-error" role="alert">"Unable to load subscriptions."</p> })}
                                }
                            })}
                        </Suspense>
                    </div>
                    <div class="keys-filter-field">
                        <label for="keys-status-filter">"Status"</label>
                        <select
                            id="keys-status-filter"
                            prop:value=move || status_filter.get()
                            on:change=move |event| {
                                let value = event_target_value(&event);
                                set_status.set((!value.is_empty()).then_some(value));
                                set_page.set(None);
                            }
                        >
                            <option value="" selected=move || status_filter.get().is_empty()>"All statuses"</option>
                            <option value="active" selected=move || status_filter.get() == "active">"Active"</option>
                            <option value="expiring" selected=move || status_filter.get() == "expiring">"Expiring soon"</option>
                            <option value="expired" selected=move || status_filter.get() == "expired">"Expired"</option>
                            <option value="revoked" selected=move || status_filter.get() == "revoked">"Revoked"</option>
                        </select>
                    </div>
                    <Transition fallback=|| view! {
                        <button type="button" class="keys-visibility" disabled>"Hide revoked"</button>
                    }>
                        <button
                            type="button"
                            class="keys-visibility"
                            role="switch"
                            aria-checked=move || hide_revoked.get().to_string()
                            title=move || if revoked_only() {
                                "The Revoked view temporarily overrides this setting."
                            } else {
                                "Save this preference for your account."
                            }
                            disabled=move || revoked_only() || saving_visibility.get() || !list_ready.get()
                            on:click=toggle_visibility
                        >
                            "Hide revoked"
                        </button>
                    </Transition>
                    <button
                        type="button"
                        class="keys-button keys-button-secondary"
                        disabled=move || !filtered.get() && search_input.with(String::is_empty)
                        on:click=clear_filters
                    >
                        "Clear filters"
                    </button>
                </div>

                <Suspense fallback=|| view! {
                    <div class="keys-list-message" role="status">"Loading API keys…"</div>
                }>
                    <Show when=list_failed>
                        <div class="keys-list-message" role="alert">
                            <p>"Unable to load API keys."</p>
                            <button
                                type="button"
                                class="keys-button keys-button-secondary"
                                on:click=move |_| refresh_counter.update(|count| *count += 1)
                            >
                                "Try again"
                            </button>
                        </div>
                    </Show>
                    <Show when=move || !list_failed()>
                        <KeyTable
                            data=keys
                            filtered=filtered
                            on_edit=Callback::new(move |key| editing_key.set(Some(key)))
                            on_revoke=Callback::new(move |target| request_action(KeyAction::Revoke, target))
                            on_unrevoke=Callback::new(move |target| request_action(KeyAction::Unrevoke, target))
                            on_reset=Callback::new(move |target| request_action(KeyAction::Reset, target))
                            on_reset_device=request_device_reset
                            reset_device_disabled=device_reset_disabled
                            page=page
                            on_page_change=Callback::new(move |page| set_page.set((page > 1).then_some(page)))
                        />
                    </Show>
                </Suspense>
            </div>

            <Modal
                show=show_create
                on_close=Callback::new(move |_| close_create())
                title="Create New API Key"
            >
                {move || show_create.get().then(|| view! {
                    <KeyForm
                        on_submit=Callback::new(move |key| {
                            close_create();
                            created_key.set(Some(key));
                            refresh_counter.update(|count| *count += 1);
                        })
                        on_cancel=Callback::new(move |_| close_create())
                    />
                })}
            </Modal>

            <Modal
                show=Signal::derive(move || editing_key.with(Option::is_some))
                on_close=Callback::new(move |_| editing_key.set(None))
                title="Edit API Key"
            >
                {move || editing_key.get().map(|key| view! {
                    <KeyForm
                        editing=key
                        on_submit=Callback::new(move |_| {
                            editing_key.set(None);
                            refresh_counter.update(|count| *count += 1);
                            toast.success("API key updated");
                        })
                        on_cancel=Callback::new(move |_| editing_key.set(None))
                    />
                })}
            </Modal>

            <ConfirmModal
                show=Signal::derive(move || action_is(KeyAction::Revoke))
                on_confirm=run_action
                on_cancel=cancel_action
                title="Revoke API Key"
                message=""
                dynamic_message=Signal::derive(move || confirmation_message(KeyAction::Revoke))
                confirm_label="Revoke"
                danger=true
            />
            <ConfirmModal
                show=Signal::derive(move || action_is(KeyAction::Unrevoke))
                on_confirm=run_action
                on_cancel=cancel_action
                title="Unrevoke API Key"
                message=""
                dynamic_message=Signal::derive(move || confirmation_message(KeyAction::Unrevoke))
                confirm_label="Unrevoke"
            />
            <ConfirmModal
                show=Signal::derive(move || action_is(KeyAction::Reset))
                on_confirm=run_action
                on_cancel=cancel_action
                title="Reset Rate Limit"
                message=""
                dynamic_message=Signal::derive(move || confirmation_message(KeyAction::Reset))
                confirm_label="Reset"
            />
            <ConfirmModal
                show=Signal::derive(move || device_confirmation.with(Option::is_some))
                on_confirm=run_device_reset
                on_cancel=Callback::new(move |_| device_confirmation.set(None))
                title="Reset Device"
                message=""
                dynamic_message=Signal::derive(move || {
                    device_confirmation.with(|key| {
                        key.as_ref().map(reset_device_message).unwrap_or_default()
                    })
                })
                confirm_label="Reset Device"
                danger=true
            />
        </Layout>
    }
}

fn reset_device_message(key: &AuthenticationKey) -> String {
    let mut message = format!("Reset devices for {} (key #{})?", key.masked_key(), key.id);
    if key.device_id != UNCLAIMED_SENTINEL {
        message.push_str(&format!(
            " This clears v1/v2 device {}. The next device to authenticate can claim the key.",
            key.masked_device_id()
        ));
    }
    if let Some(installation) = key.masked_v3_installation_id() {
        message.push_str(&format!(
            " This retires v3 installation {installation}. Reactivation requires fresh installation keys. Offline access may last up to 5 minutes."
        ));
    }
    message.push_str(" The API key, subscription and quota stay the same.");
    message
}

#[component]
fn CreatedKeyNotice(key: AuthenticationKey, on_close: Callback<()>) -> impl IntoView {
    let revealed = RwSignal::new(false);
    let context = if key.device_id == UNCLAIMED_SENTINEL {
        "The first device that authenticates will claim this key.".to_string()
    } else {
        format!("Device ID {}.", key.device_id)
    };
    let clipboard_text = key.key.clone();
    let full_key = key.key;
    view! {
        <section class="keys-created" aria-label="New API key">
            <svg class="keys-created-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" aria-hidden="true">
                <circle cx="12" cy="12" r="9" stroke-width="1.7"/>
                <path stroke-linecap="round" stroke-linejoin="round" stroke-width="1.7" d="m8 12 3 3 5-6"/>
            </svg>
            <div class="keys-created-content" role="status">
                <h2>"API key created"</h2>
                <p>{context}</p>
            </div>
            <div class="keys-created-actions">
                <CopyButton text=clipboard_text label="Copy new API key" visible_label="Copy key"/>
                <button
                    type="button"
                    class="keys-button keys-button-secondary"
                    aria-expanded=move || revealed.get()
                    on:click=move |_| revealed.update(|shown| *shown = !*shown)
                >
                    {move || if revealed.get() { "Hide key" } else { "Reveal key" }}
                </button>
                <button
                    type="button"
                    class="keys-icon-button"
                    aria-label="Dismiss creation notice"
                    title="Dismiss creation notice"
                    on:click=move |_| on_close.run(())
                >
                    <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" aria-hidden="true">
                        <path stroke-linecap="round" stroke-width="1.7" d="m6 6 12 12M6 18 18 6"/>
                    </svg>
                </button>
            </div>
            {move || revealed.get().then(|| view! { <code>{full_key.clone()}</code> })}
        </section>
    }
}
