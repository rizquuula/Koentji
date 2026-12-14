use leptos::prelude::*;

use crate::models::*;
use crate::server::rate_limit_service::*;
use crate::ui::design::modal::{ConfirmModal, Modal};
use crate::ui::design::toast::use_toast;
use crate::ui::design::{
    Badge, BadgeTone, Button, ButtonType, ButtonVariant, Input, PageHeader, Stack,
};
use crate::ui::shell::layout::Layout;

#[component]
pub fn LimitsIntervalPage() -> impl IntoView {
    let toast = use_toast();
    let refresh_trigger = RwSignal::new(0u32);

    let intervals_resource = Resource::new(
        move || refresh_trigger.get(),
        |_| list_all_rate_limit_intervals(),
    );

    let confirm_delete_id = RwSignal::new(None::<i32>);

    let show_form = RwSignal::new(false);
    let submitting = RwSignal::new(false);
    let editing = RwSignal::new(None::<RateLimitInterval>);

    let open_create = move |_| {
        editing.set(None);
        show_form.set(true);
    };

    let open_edit = move |interval: RateLimitInterval| {
        editing.set(Some(interval));
        show_form.set(true);
    };

    let on_form_submit = Callback::new(move |_: ()| {
        show_form.set(false);
        editing.set(None);
        refresh_trigger.update(|v| *v += 1);
        toast.success("Rate limit interval saved successfully.");
    });

    let on_form_cancel = Callback::new(move |_: ()| {
        if !submitting.get_untracked() {
            show_form.set(false);
            editing.set(None);
        }
    });

    let handle_toggle_active = move |id: i32, current_active: bool| {
        leptos::task::spawn_local(async move {
            let req = UpdateRateLimitIntervalRequest {
                name: None,
                display_name: None,
                duration_seconds: None,
                is_active: Some(!current_active),
            };
            match update_rate_limit_interval(id, req).await {
                Ok(_) => {
                    refresh_trigger.update(|v| *v += 1);
                    toast.success(if current_active {
                        "Interval deactivated."
                    } else {
                        "Interval activated."
                    });
                }
                Err(e) => toast.error(&format!("Could not change interval status. {e}")),
            }
        });
    };

    let do_delete = move || {
        if let Some(id) = confirm_delete_id.get_untracked() {
            confirm_delete_id.set(None);
            leptos::task::spawn_local(async move {
                match delete_rate_limit_interval(id).await {
                    Ok(_) => {
                        refresh_trigger.update(|v| *v += 1);
                        toast.success("Interval deleted.");
                    }
                    Err(e) => toast.error(&format!("Could not delete the interval. {e}")),
                }
            });
        }
    };

    view! {
        <Layout active_tab="limits_interval">
            <div class="management-page">
                <div class="management-header">
                    <PageHeader
                        title="Rate Limit Intervals"
                        subtitle="Define how often subscription quotas reset."
                    />
                    <Button
                        variant=ButtonVariant::Primary
                        on_click=Callback::new(open_create)
                    >
                        <span class="management-primary-label">
                            <svg class="w-4 h-4" aria-hidden="true" fill="none" stroke="currentColor" viewBox="0 0 24 24">
                                <path stroke-linecap="round" stroke-linejoin="round" stroke-width="2" d="M12 4v16m8-8H4"/>
                            </svg>
                            <span>"Add Interval"</span>
                        </span>
                    </Button>
                </div>

                <Transition fallback=|| view! {
                    <div class="management-state management-card" role="status">
                        "Loading rate limit intervals…"
                    </div>
                }>
                    {move || intervals_resource.get().map(|result| {
                        match result {
                            Ok(intervals) if intervals.is_empty() => view! {
                                <div class="management-state management-card">
                                    <h2>"No rate limit intervals yet"</h2>
                                    <p>"Add an interval to set how often a subscription quota resets."</p>
                                </div>
                            }.into_any(),
                            Ok(intervals) => {
                                view! {
                                    <div class="management-card management-table-wrap">
                                        <table class="management-table management-catalog" role="table" aria-label="Rate limit intervals">
                                            <thead role="rowgroup">
                                                <tr role="row">
                                                    <th role="columnheader" scope="col">"Display Name"</th>
                                                    <th role="columnheader" scope="col">"Name"</th>
                                                    <th role="columnheader" scope="col">"Duration"</th>
                                                    <th role="columnheader" scope="col">"Status"</th>
                                                    <th role="columnheader" scope="col">"Actions"</th>
                                                </tr>
                                            </thead>
                                            <tbody role="rowgroup">
                                                {intervals.into_iter().map(|interval| {
                                                    let id = interval.id;
                                                    let is_active = interval.is_active;
                                                    view! {
                                                        <tr role="row">
                                                            <td role="cell" data-label="Display Name" class="management-display">{interval.display_name.clone()}</td>
                                                            <td role="cell" data-label="Name" class="management-code font-mono">{interval.name.clone()}</td>
                                                            <td role="cell" data-label="Duration" class="management-number">{format_duration(interval.duration_seconds)}</td>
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
                                                                        on:click=move |_| open_edit(interval.clone())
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
                                    <h2>"Could not load rate limit intervals"</h2>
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
                title="Rate Limit Interval"
            >
                <Show when=move || show_form.get()>
                    <RateLimitIntervalForm
                        editing=Signal::derive(move || editing.get())
                        submitting=submitting
                        on_submit=on_form_submit
                        on_cancel=on_form_cancel
                    />
                </Show>
            </Modal>

            <ConfirmModal
                show=Signal::derive(move || confirm_delete_id.get().is_some())
                on_confirm=Callback::new(move |_| do_delete())
                on_cancel=Callback::new(move |_| confirm_delete_id.set(None))
                title="Delete Interval"
                message="Are you sure you want to delete this rate limit interval? This action cannot be undone."
                confirm_label="Delete"
                danger=true
            />
        </Layout>
    }
}

fn format_duration(seconds: i64) -> String {
    for (unit_seconds, unit) in [
        (31_536_000, "year"),
        (2_592_000, "month"),
        (604_800, "week"),
        (86_400, "day"),
        (3_600, "hour"),
        (60, "minute"),
    ] {
        if seconds >= unit_seconds && seconds % unit_seconds == 0 {
            let amount = seconds / unit_seconds;
            let plural = if amount == 1 { "" } else { "s" };
            return format!("{amount} {unit}{plural}");
        }
    }
    let plural = if seconds == 1 { "" } else { "s" };
    format!("{seconds} second{plural}")
}

#[component]
fn RateLimitIntervalForm(
    #[prop(into)] editing: Signal<Option<RateLimitInterval>>,
    submitting: RwSignal<bool>,
    #[prop(into)] on_submit: Callback<()>,
    #[prop(into)] on_cancel: Callback<()>,
) -> impl IntoView {
    let is_editing = move || editing.get().is_some();

    let name = RwSignal::new(
        editing
            .get_untracked()
            .as_ref()
            .map(|i| i.name.clone())
            .unwrap_or_default(),
    );
    let display_name = RwSignal::new(
        editing
            .get_untracked()
            .as_ref()
            .map(|i| i.display_name.clone())
            .unwrap_or_default(),
    );
    let duration_seconds = RwSignal::new(
        editing
            .get_untracked()
            .as_ref()
            .map(|i| i.duration_seconds.to_string())
            .unwrap_or_default(),
    );
    let form_error = RwSignal::new(None::<String>);

    let editing_id = editing.get_untracked().as_ref().map(|i| i.id);

    let handle_submit = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        if submitting.get_untracked() {
            return;
        }

        let name = name.get();
        let display_name = display_name.get();
        let Some(duration_seconds) = duration_seconds
            .get()
            .parse::<i64>()
            .ok()
            .filter(|value| *value > 0)
        else {
            form_error.set(Some("Enter a positive whole number of seconds.".into()));
            return;
        };

        form_error.set(None);
        submitting.set(true);
        leptos::task::spawn_local(async move {
            let result = if let Some(id) = editing_id {
                let req = UpdateRateLimitIntervalRequest {
                    name: Some(name),
                    display_name: Some(display_name),
                    duration_seconds: Some(duration_seconds),
                    is_active: None,
                };
                update_rate_limit_interval(id, req).await.map(|_| ())
            } else {
                let req = CreateRateLimitIntervalRequest {
                    name,
                    display_name,
                    duration_seconds,
                };
                create_rate_limit_interval(req).await.map(|_| ())
            };

            if submitting.try_set(false).is_some() {
                return;
            }
            match result {
                Ok(_) => on_submit.run(()),
                Err(e) => {
                    form_error.set(Some(format!("Could not save the rate limit interval. {e}")))
                }
            }
        });
    };

    view! {
        <form class="management-form" on:submit=handle_submit>
            <Stack>
                <div>
                    <label for="interval-name" class="block text-sm font-medium text-ink-body mb-1">"Name *"</label>
                    <Input id="interval-name" value=name required=true placeholder="e.g. 3_hourly" />
                </div>
                <div>
                    <label for="interval-display-name" class="block text-sm font-medium text-ink-body mb-1">"Display Name *"</label>
                    <Input id="interval-display-name" value=display_name required=true placeholder="e.g. 3 Hourly" />
                </div>
                <div>
                    <label for="interval-duration" class="block text-sm font-medium text-ink-body mb-1">"Duration (seconds) *"</label>
                    <Input
                        id="interval-duration"
                        value=duration_seconds
                        required=true
                        input_type="number"
                        min="1"
                        placeholder="e.g. 10800"
                    />
                    {move || duration_seconds.get().parse::<i64>().ok().filter(|seconds| *seconds >= 60).map(|seconds| view! {
                        <p class="management-field-note">{format_duration(seconds)}</p>
                    })}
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
                        disabled=Signal::derive(move || submitting.get())
                    >
                        {move || if submitting.get() { "Saving…" } else if is_editing() { "Update" } else { "Create" }}
                    </Button>
                </div>
            </Stack>
        </form>
    }
}
