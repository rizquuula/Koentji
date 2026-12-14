use crate::domain::authentication::device_id::UNCLAIMED_SENTINEL;
use crate::models::{AuthenticationKey, CreateKeyRequest, UpdateKeyRequest};
use crate::server::subscription_service::list_subscription_types;
use crate::ui::design::{Button, ButtonType, ButtonVariant, Input, Toggle};
use leptos::prelude::*;

#[component]
pub fn KeyForm(
    #[prop(optional)] editing: Option<AuthenticationKey>,
    #[prop(into)] on_submit: Callback<AuthenticationKey>,
    #[prop(into)] on_cancel: Callback<()>,
) -> impl IntoView {
    let is_editing = editing.is_some();
    let key = editing;

    // The datetime-local field is entered/displayed in the viewer's local zone.
    // Existing expiration values are filled only when an edit opens on the
    // client, after the timezone offset is available.
    let tz_offset = crate::ui::tz::use_tz_offset();

    let subs_resource = Resource::new(|| (), |_| list_subscription_types());

    let device_id = RwSignal::new(
        key.as_ref()
            .map(|k| k.device_id.clone())
            .unwrap_or_default(),
    );
    let username = RwSignal::new(
        key.as_ref()
            .and_then(|k| k.username.clone())
            .unwrap_or_default(),
    );
    let email = RwSignal::new(
        key.as_ref()
            .and_then(|k| k.email.clone())
            .unwrap_or_default(),
    );
    let subscription_type_id = RwSignal::new(
        key.as_ref()
            .and_then(|k| k.subscription_type_id)
            .map(|id| id.to_string())
            .unwrap_or_default(),
    );
    let initial_rate_limit = key.as_ref().map(|k| k.rate_limit_daily).unwrap_or(6000.0);
    let rate_limit = RwSignal::new(initial_rate_limit.to_string());
    let expired_at = RwSignal::new(
        key.as_ref()
            .and_then(|k| {
                k.expired_at.map(|e| {
                    crate::ui::tz::to_local(e, tz_offset.get_untracked())
                        .format("%Y-%m-%dT%H:%M")
                        .to_string()
                })
            })
            .unwrap_or_default(),
    );
    let submitting = RwSignal::new(false);
    let submit_error = RwSignal::new(None::<String>);
    let unclaimed = RwSignal::new(false);
    // Holds what the admin typed, so toggling back off restores it.
    let stashed_device_id = RwSignal::new(String::new());

    // An explicit callback rather than an Effect: the swap must run only on a
    // real flip, never on mount, and must stay ordered against the stash.
    let on_unclaimed_change = Callback::new(move |on: bool| {
        if on {
            stashed_device_id.set(device_id.get_untracked());
            device_id.set(UNCLAIMED_SENTINEL.to_string());
        } else {
            device_id.set(stashed_device_id.get_untracked());
        }
    });

    let editing_id = key.as_ref().map(|k| k.id);

    let handle_submit = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        if submitting.get_untracked() {
            return;
        }
        submitting.set(true);
        submit_error.set(None);

        let device_id = device_id.get();
        let username = username.get();
        let email = email.get();
        let subscription_type_id_val = subscription_type_id.get();
        let rate_limit = rate_limit.get();
        // Convert the typed local wall-clock string back to a UTC RFC3339
        // instant before it goes on the wire; the server accepts both.
        let expired_at = expired_at.get();
        let expired_at = if expired_at.is_empty() {
            None
        } else {
            crate::ui::tz::from_local(&expired_at, tz_offset.get_untracked())
                .map(|dt| dt.to_rfc3339())
        };

        let st_id: Option<i32> = subscription_type_id_val.parse().ok();
        let username = (!username.trim().is_empty()).then_some(username);
        let email = (!email.trim().is_empty()).then_some(email);
        let changed_username = key.as_ref().is_some_and(|k| k.username != username);
        let changed_email = key.as_ref().is_some_and(|k| k.email != email);

        leptos::task::spawn_local(async move {
            let result = if let Some(id) = editing_id {
                let req = UpdateKeyRequest {
                    device_id: Some(device_id),
                    clear_username: changed_username && username.is_none(),
                    clear_email: changed_email && email.is_none(),
                    username: username.filter(|_| changed_username),
                    email: email.filter(|_| changed_email),
                    subscription: None, // derived from subscription_type_id on server
                    subscription_type_id: st_id,
                    rate_limit_daily: rate_limit.parse().ok(),
                    expired_at,
                };
                crate::server::key_service::update_key(id, req).await
            } else {
                let req = CreateKeyRequest {
                    device_id,
                    username,
                    email,
                    subscription: None, // derived from subscription_type_id on server
                    subscription_type_id: st_id,
                    rate_limit_daily: rate_limit.parse().ok(),
                    expired_at,
                };
                crate::server::key_service::create_key(req).await
            };

            let _ = submitting.try_set(false);
            match result {
                Ok(key) => on_submit.run(key),
                Err(err) => {
                    let _ = submit_error.try_set(Some(format!(
                        "Failed to {} key. {err}",
                        if is_editing { "update" } else { "create" },
                    )));
                }
            }
        });
    };

    // The subscription <select> cannot use the plain `Select` primitive —
    // selecting a subscription also back-fills the rate-limit field, which
    // is domain coupling that doesn't belong inside a generic Select.
    let readonly_rate = Signal::derive(move || !is_editing);

    view! {
        <form class="keys-form" on:submit=handle_submit>
            <div class="keys-form-fields">
                <div>
                    <label for="key-device-id" class="block text-sm font-medium text-ink-body mb-1">"Device ID *"</label>
                    <Input
                        id="key-device-id"
                        value=device_id
                        required=true
                        readonly=Signal::derive(move || unclaimed.get())
                    />
                    // Create only. Flipping an already-bound key back to
                    // unclaimed is the ReassignDevice verb, which evicts two
                    // cache keys — Edit keeps the plain text field.
                    {(!is_editing).then(|| view! {
                        <Toggle
                            id="key-device-unclaimed"
                            checked=unclaimed
                            label="Leave unclaimed — bind on first use"
                            on_change=on_unclaimed_change
                        />
                        <p class="keys-form-hint">
                            "The key binds to the first device that authenticates with it."
                        </p>
                    })}
                </div>
                <div>
                    <label for="key-username" class="block text-sm font-medium text-ink-body mb-1">"Username "<span class="keys-form-hint">"(optional)"</span></label>
                    <Input id="key-username" value=username />
                </div>
                <div>
                    <label for="key-email" class="block text-sm font-medium text-ink-body mb-1">"Email "<span class="keys-form-hint">"(optional)"</span></label>
                    <Input id="key-email" value=email input_type="email" />
                </div>
                <div>
                    <label for="key-subscription" class="block text-sm font-medium text-ink-body mb-1">"Subscription"</label>
                    <Suspense fallback=|| view! { <span class="keys-form-hint">"Loading subscriptions…"</span> }>
                        {move || subs_resource.get().map(|result| {
                            match result {
                                Ok(subs) => {
                                    let subs_for_change = subs.clone();
                                    let on_sub_change = move |ev: leptos::ev::Event| {
                                        let val = event_target_value(&ev);
                                        subscription_type_id.set(val.clone());
                                        let amount = val.parse::<i32>().ok()
                                            .and_then(|id| subs_for_change.iter().find(|sub| sub.id == id))
                                            .map(|sub| sub.rate_limit_amount)
                                            .unwrap_or(initial_rate_limit);
                                        rate_limit.set(amount.to_string());
                                    };
                                    view! {
                                        <select
                                            id="key-subscription"
                                            class="w-full px-3 py-2 border border-surface-strong rounded-control focus:ring-2 focus:ring-brand-500 focus:border-brand-500"
                                            prop:value=move || subscription_type_id.get()
                                            on:change=on_sub_change
                                        >
                                            <option value="">{if is_editing { "Keep current subscription" } else { "No subscription" }}</option>
                                            {subs.into_iter().map(|sub| {
                                                let val = sub.id.to_string();
                                                view! {
                                                    <option value=val>{sub.display_name}</option>
                                                }
                                            }).collect::<Vec<_>>()}
                                        </select>
                                    }.into_any()
                                },
                                Err(_) => view! {
                                    <span class="text-feedback-danger">"Failed to load subscriptions"</span>
                                }.into_any(),
                            }
                        })}
                    </Suspense>
                </div>
                <div>
                    <label for="key-rate-limit" class="block text-sm font-medium text-ink-body mb-1">"Rate Limit"</label>
                    <Input
                        id="key-rate-limit"
                        value=rate_limit
                        input_type="number"
                        min="0"
                        step="any"
                        readonly=readonly_rate
                    />
                    <p class="keys-form-hint">
                        {if is_editing { "You can override the subscription limit for this key." } else { "Uses the subscription limit, or 6,000 without a subscription." }}
                    </p>
                </div>
                <div>
                    <label for="key-expired-at" class="block text-sm font-medium text-ink-body mb-1">"Expiration Date "<span class="keys-form-hint">"(optional)"</span></label>
                    <Input id="key-expired-at" value=expired_at input_type="datetime-local" />
                </div>
                {move || submit_error.get().map(|error| view! {
                    <p class="keys-form-error" role="alert">{error}</p>
                })}
                <div class="keys-form-actions">
                    <Button
                        variant=ButtonVariant::Secondary
                        on_click=Callback::new(move |_| on_cancel.run(()))
                    >
                        "Cancel"
                    </Button>
                    <Button
                        variant=ButtonVariant::Primary
                        button_type=ButtonType::Submit
                        disabled=Signal::derive(move || submitting.get())
                    >
                        {move || match (is_editing, submitting.get()) {
                            (true, true) => "Saving…",
                            (true, false) => "Update Key",
                            (false, true) => "Creating…",
                            (false, false) => "Create Key",
                        }}
                    </Button>
                </div>
            </div>
        </form>
    }
}
