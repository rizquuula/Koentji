use leptos::prelude::*;

use crate::models::*;
use crate::server::rate_limit_service::list_all_rate_limit_intervals;
use crate::server::subscription_service::*;
use crate::ui::design::modal::{ConfirmModal, Modal};
use crate::ui::design::toast::use_toast;
use crate::ui::design::{
    Badge, BadgeTone, Button, ButtonType, ButtonVariant, Input, PageHeader, Select, Stack,
};
use crate::ui::shell::layout::Layout;

#[component]
pub fn SubscriptionsPage() -> impl IntoView {
    let toast = use_toast();
    let refresh_trigger = RwSignal::new(0u32);

    let subs_resource = Resource::new(
        move || refresh_trigger.get(),
        |_| list_all_subscription_types(),
    );

    let intervals_resource = Resource::new(|| (), |_| list_all_rate_limit_intervals());
    let confirm_delete_id = RwSignal::new(None::<i32>);

    let show_form = RwSignal::new(false);
    let submitting = RwSignal::new(false);
    let editing = RwSignal::new(None::<SubscriptionType>);

    let open_create = move |_| {
        editing.set(None);
        show_form.set(true);
    };

    let open_edit = move |sub: SubscriptionType| {
        editing.set(Some(sub));
        show_form.set(true);
    };

    let on_form_submit = Callback::new(move |_: ()| {
        show_form.set(false);
        editing.set(None);
        refresh_trigger.update(|v| *v += 1);
        toast.success("Subscription type saved successfully.");
    });

    let on_form_cancel = Callback::new(move |_: ()| {
        if !submitting.get_untracked() {
            show_form.set(false);
            editing.set(None);
        }
    });

    let handle_toggle_active = move |id: i32, current_active: bool| {
        leptos::task::spawn_local(async move {
            let req = UpdateSubscriptionTypeRequest {
                name: None,
                display_name: None,
                rate_limit_amount: None,
                rate_limit_interval_id: None,
                is_active: Some(!current_active),
            };
            match update_subscription_type(id, req).await {
                Ok(_) => {
                    refresh_trigger.update(|v| *v += 1);
                    toast.success(if current_active {
                        "Subscription deactivated."
                    } else {
                        "Subscription activated."
                    });
                }
                Err(e) => toast.error(&format!("Could not change subscription status. {e}")),
            }
        });
    };

    let do_delete = move || {
        if let Some(id) = confirm_delete_id.get_untracked() {
            confirm_delete_id.set(None);
            leptos::task::spawn_local(async move {
                match delete_subscription_type(id).await {
                    Ok(_) => {
                        refresh_trigger.update(|v| *v += 1);
                        toast.success("Subscription type deleted.");
                    }
                    Err(e) => toast.error(&format!("Could not delete the subscription type. {e}")),
                }
            });
        }
    };

    view! {
        <Layout active_tab="subscriptions">
            <div class="management-page">
                <div class="management-header">
                    <PageHeader
                        title="Subscription Types"
                        subtitle="Set the quota and reset interval for each subscription tier."
                    />
                    <Button
                        variant=ButtonVariant::Primary
                        on_click=Callback::new(open_create)
                    >
                        <span class="management-primary-label">
                            <svg class="w-4 h-4" aria-hidden="true" fill="none" stroke="currentColor" viewBox="0 0 24 24">
                                <path stroke-linecap="round" stroke-linejoin="round" stroke-width="2" d="M12 4v16m8-8H4"/>
                            </svg>
                            <span>"Add Subscription"</span>
                        </span>
                    </Button>
                </div>

                <Transition fallback=|| view! {
                    <div class="management-state management-card" role="status">
                        "Loading subscription types…"
                    </div>
                }>
                    {move || subs_resource.get().map(|result| {
                        match result {
                            Ok(subs) if subs.is_empty() => view! {
                                <div class="management-state management-card">
                                    <h2>"No subscription types yet"</h2>
                                    <p>"Add a subscription to set a rate limit for a tier."</p>
                                </div>
                            }.into_any(),
                            Ok(subs) => {
                                let intervals = intervals_resource
                                    .get()
                                    .and_then(Result::ok)
                                    .unwrap_or_default();
                                view! {
                                    <div class="management-card management-table-wrap">
                                        <table class="management-table management-catalog" role="table" aria-label="Subscription types">
                                            <thead role="rowgroup">
                                                <tr role="row">
                                                    <th role="columnheader" scope="col">"Display Name"</th>
                                                    <th role="columnheader" scope="col">"Name"</th>
                                                    <th role="columnheader" scope="col">"Rate Limit"</th>
                                                    <th role="columnheader" scope="col">"Interval"</th>
                                                    <th role="columnheader" scope="col">"Status"</th>
                                                    <th role="columnheader" scope="col">"Actions"</th>
                                                </tr>
                                            </thead>
                                            <tbody role="rowgroup">
                                                {subs.into_iter().map(|sub| {
                                                    let id = sub.id;
                                                    let is_active = sub.is_active;
                                                    let interval_name = intervals.iter()
                                                        .find(|i| i.id == sub.rate_limit_interval_id)
                                                        .map(|i| if i.is_active {
                                                            i.display_name.clone()
                                                        } else {
                                                            format!("{} (inactive)", i.display_name)
                                                        })
                                                        .unwrap_or_else(|| format!("Interval #{}", sub.rate_limit_interval_id));
                                                    view! {
                                                        <tr role="row">
                                                            <td role="cell" data-label="Display Name" class="management-display">{sub.display_name.clone()}</td>
                                                            <td role="cell" data-label="Name" class="management-code font-mono">{sub.name.clone()}</td>
                                                            <td role="cell" data-label="Rate Limit" class="management-number">{sub.rate_limit_amount.to_string()}</td>
                                                            <td role="cell" data-label="Interval" class="management-interval">{interval_name}</td>
                                                            <td role="cell" class="management-status">
                                                                <Badge tone=if is_active { BadgeTone::Success } else { BadgeTone::Neutral }>
                                                                    {if is_active { "Active" } else { "Inactive" }}
                                                                </Badge>
                                                            </td>
                                                            <td role="cell" class="management-actions">
                                                                <div>
                                                                    <button
                                                                        type="button"
                                                                        class="management-edit"
                                                                        on:click=move |_| open_edit(sub.clone())
                                                                    >
                                                                        "Edit"
                                                                    </button>
                                                                    <button
                                                                        type="button"
                                                                        on:click=move |_| handle_toggle_active(id, is_active)
                                                                    >
                                                                        {if is_active { "Deactivate" } else { "Activate" }}
                                                                    </button>
                                                                    <button
                                                                        type="button"
                                                                        class="management-delete"
                                                                        on:click=move |_| confirm_delete_id.set(Some(id))
                                                                    >
                                                                        "Delete"
                                                                    </button>
                                                                </div>
                                                            </td>
                                                        </tr>
                                                    }
                                                }).collect::<Vec<_>>()}
                                            </tbody>
                                        </table>
                                    </div>
                                }.into_any()
                            },
                            Err(_) => view! {
                                <div class="management-state management-card" role="alert">
                                    <h2>"Could not load subscription types"</h2>
                                    <Button
                                        variant=ButtonVariant::Secondary
                                        on_click=Callback::new(move |_| refresh_trigger.update(|v| *v += 1))
                                    >
                                        "Try again"
                                    </Button>
                                </div>
                            }.into_any(),
                        }
                    })}
                </Transition>
            </div>

            <Modal
                show=Signal::derive(move || show_form.get())
                on_close=on_form_cancel
                title="Subscription Type"
            >
                <Show when=move || show_form.get()>
                    <SubscriptionForm
                        editing=Signal::derive(move || editing.get())
                        submitting=submitting
                        intervals_resource=intervals_resource
                        on_submit=on_form_submit
                        on_cancel=on_form_cancel
                    />
                </Show>
            </Modal>

            <ConfirmModal
                show=Signal::derive(move || confirm_delete_id.get().is_some())
                on_confirm=Callback::new(move |_| do_delete())
                on_cancel=Callback::new(move |_| confirm_delete_id.set(None))
                title="Delete Subscription Type"
                message="Are you sure you want to delete this subscription type? This action cannot be undone."
                confirm_label="Delete"
                danger=true
            />
        </Layout>
    }
}

#[component]
fn SubscriptionForm(
    #[prop(into)] editing: Signal<Option<SubscriptionType>>,
    intervals_resource: Resource<Result<Vec<RateLimitInterval>, ServerFnError>>,
    submitting: RwSignal<bool>,
    #[prop(into)] on_submit: Callback<()>,
    #[prop(into)] on_cancel: Callback<()>,
) -> impl IntoView {
    let is_editing = move || editing.get().is_some();

    let name = RwSignal::new(
        editing
            .get_untracked()
            .as_ref()
            .map(|s| s.name.clone())
            .unwrap_or_default(),
    );
    let display_name = RwSignal::new(
        editing
            .get_untracked()
            .as_ref()
            .map(|s| s.display_name.clone())
            .unwrap_or_default(),
    );
    let rate_limit_amount = RwSignal::new(
        editing
            .get_untracked()
            .as_ref()
            .map(|s| s.rate_limit_amount.to_string())
            .unwrap_or_else(|| "6000".to_string()),
    );
    let rate_limit_interval_id = RwSignal::new(
        editing
            .get_untracked()
            .as_ref()
            .map(|s| s.rate_limit_interval_id.to_string())
            .unwrap_or_default(),
    );
    let form_error = RwSignal::new(None::<String>);

    let current = editing.get_untracked();
    let editing_id = current.as_ref().map(|s| s.id);
    let current_interval_id = current.as_ref().map(|s| s.rate_limit_interval_id);
    let eligible_intervals = move || {
        intervals_resource.get().map(|result| {
            result.map(|intervals| {
                intervals
                    .into_iter()
                    .filter(|i| i.is_active || Some(i.id) == current_interval_id)
                    .collect::<Vec<_>>()
            })
        })
    };

    let intervals_ready = RwSignal::new(false);
    Effect::new(move |_| {
        intervals_ready
            .set(matches!(eligible_intervals(), Some(Ok(intervals)) if !intervals.is_empty()));
    });

    let handle_submit = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        if submitting.get_untracked() {
            return;
        }

        let name = name.get();
        let display_name = display_name.get();
        let Ok(amount) = rate_limit_amount.get().parse::<f64>() else {
            form_error.set(Some("Enter a valid rate limit amount.".into()));
            return;
        };
        if !amount.is_finite() || amount < 0.0 {
            form_error.set(Some(
                "Enter a finite rate limit amount of zero or more.".into(),
            ));
            return;
        }
        let Ok(interval_id) = rate_limit_interval_id.get().parse::<i32>() else {
            form_error.set(Some("Choose a rate limit interval.".into()));
            return;
        };

        form_error.set(None);
        submitting.set(true);
        leptos::task::spawn_local(async move {
            let result = if let Some(id) = editing_id {
                let req = UpdateSubscriptionTypeRequest {
                    name: Some(name),
                    display_name: Some(display_name),
                    rate_limit_amount: Some(amount),
                    rate_limit_interval_id: Some(interval_id),
                    is_active: None,
                };
                update_subscription_type(id, req).await.map(|_| ())
            } else {
                let req = CreateSubscriptionTypeRequest {
                    name,
                    display_name,
                    rate_limit_amount: amount,
                    rate_limit_interval_id: interval_id,
                };
                create_subscription_type(req).await.map(|_| ())
            };

            if submitting.try_set(false).is_some() {
                return;
            }
            match result {
                Ok(_) => on_submit.run(()),
                Err(e) => {
                    form_error.set(Some(format!("Could not save the subscription type. {e}")))
                }
            }
        });
    };

    view! {
        <form class="management-form" on:submit=handle_submit>
            <Stack>
                <div>
                    <label for="sub-name" class="block text-sm font-medium text-ink-body mb-1">"Name *"</label>
                    <Input id="sub-name" value=name required=true placeholder="e.g. basic" />
                </div>
                <div>
                    <label for="sub-display-name" class="block text-sm font-medium text-ink-body mb-1">"Display Name *"</label>
                    <Input id="sub-display-name" value=display_name required=true placeholder="e.g. Basic" />
                </div>
                <div>
                    <label for="sub-rate-amount" class="block text-sm font-medium text-ink-body mb-1">"Rate Limit Amount *"</label>
                    <Input id="sub-rate-amount" value=rate_limit_amount required=true input_type="number" min="0" step="any" />
                </div>
                <div>
                    <label for="sub-rate-interval" class="block text-sm font-medium text-ink-body mb-1">"Rate Limit Interval *"</label>
                    <Suspense fallback=|| view! { <span class="text-ink-disabled">"Loading intervals…"</span> }>
                        {move || eligible_intervals().map(|result| {
                            match result {
                                Ok(intervals) if intervals.is_empty() => view! {
                                    <p class="management-field-note">
                                        "Add or activate a " <a href="/limits-interval" rel="external">"rate limit interval"</a> "."
                                    </p>
                                }.into_any(),
                                Ok(intervals) => view! {
                                    <Select id="sub-rate-interval" value=rate_limit_interval_id required=true>
                                        <option value="">"Select interval…"</option>
                                        {intervals.into_iter().map(|interval| {
                                            let val = interval.id.to_string();
                                            let label = if interval.is_active {
                                                interval.display_name
                                            } else {
                                                format!("{} (inactive)", interval.display_name)
                                            };
                                            view! {
                                                <option value=val>{label}</option>
                                            }
                                        }).collect::<Vec<_>>()}
                                    </Select>
                                }.into_any(),
                                Err(_) => view! {
                                    <div class="management-field-note" role="alert">
                                        "Could not load rate limit intervals."
                                        <button type="button" on:click=move |_| intervals_resource.refetch()>"Try again"</button>
                                    </div>
                                }.into_any(),
                            }
                        })}
                    </Suspense>
                </div>
                {move || form_error.get().map(|message| view! {
                    <p class="management-error" role="alert">{message}</p>
                })}
                <div class="management-form-actions">
                    <Button
                        variant=ButtonVariant::Secondary
                        disabled=Signal::derive(move || submitting.get())
                        on_click=Callback::new(move |_| on_cancel.run(()))
                    >
                        "Cancel"
                    </Button>
                    <Button
                        variant=ButtonVariant::Primary
                        button_type=ButtonType::Submit
                        disabled=Signal::derive(move || {
                            submitting.get() || !intervals_ready.get()
                        })
                    >
                        {move || if submitting.get() { "Saving…" } else if is_editing() { "Update" } else { "Create" }}
                    </Button>
                </div>
            </Stack>
        </form>
    }
}
