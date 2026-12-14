use super::clipboard::CopyButton;
use crate::domain::authentication::device_id::UNCLAIMED_SENTINEL;
use crate::models::AuthenticationKey;
use leptos::prelude::*;

const RESET_ICON: &str = "M3 12a9 9 0 1 1 3 6.7M3 12v-5m0 5h5m4-5v5l3 2";
const EDIT_ICON: &str = "M11 5H6a2 2 0 00-2 2v11a2 2 0 002 2h11a2 2 0 002-2v-5m-1.414-9.414a2 2 0 112.828 2.828L11.828 15H9v-2.828l8.586-8.586z";
const RESTORE_ICON: &str = "M3 10h10a8 8 0 018 8v2M3 10l6 6m-6-6l6-6";
const REVOKE_ICON: &str = "M18.364 18.364A9 9 0 005.636 5.636m12.728 12.728A9 9 0 015.636 5.636m12.728 12.728L5.636 5.636";

/// Round the displayed quota to two decimals and hide float drift.
fn fmt_amount(value: f64) -> String {
    let s = format!("{value:.2}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

#[component]
pub fn KeyRow(
    key: AuthenticationKey,
    #[prop(into)] on_edit: Callback<AuthenticationKey>,
    #[prop(into)] on_revoke: Callback<(i32, String)>,
    #[prop(into)] on_unrevoke: Callback<(i32, String)>,
    #[prop(into)] on_reset: Callback<(i32, String)>,
) -> impl IntoView {
    let key_id = key.id;
    let offset = crate::ui::tz::use_tz_offset();
    let created_at = key.created_at;
    let expired_at = key.expired_at;
    let masked_key = key.masked_key();
    let masked_device = key.masked_device_id();
    let device_id = key.device_id.clone();
    let device_label = if device_id == UNCLAIMED_SENTINEL {
        "Unclaimed".to_string()
    } else {
        device_id.clone()
    };
    let target = (key_id, masked_key.clone());
    let rate_display = format!(
        "{}/{}",
        fmt_amount(key.rate_limit_remaining),
        fmt_amount(key.rate_limit_daily),
    );
    let rate_total = key.rate_limit_daily.max(0.0);
    let rate_remaining = key.rate_limit_remaining.clamp(0.0, rate_total);
    let remaining_pct = if rate_total > 0.0 {
        100.0 * rate_remaining / rate_total
    } else {
        0.0
    };
    let quota_class = if remaining_pct <= 10.0 {
        "keys-quota-track keys-quota-low"
    } else if remaining_pct <= 30.0 {
        "keys-quota-track keys-quota-warning"
    } else {
        "keys-quota-track"
    };

    let status = key.status().to_owned();
    let (status_label, status_color) = match status.as_str() {
        "active" => ("Active", "keys-badge keys-badge-active"),
        "expired" => ("Expired", "keys-badge keys-badge-expired"),
        _ => ("Revoked", "keys-badge keys-badge-revoked"),
    };
    let (access_label, access_text, access_icon, access_danger, access_callback) =
        if key.deleted_at.is_some() {
            ("Unrevoke key", "Unrevoke", RESTORE_ICON, false, on_unrevoke)
        } else {
            ("Revoke key", "Revoke", REVOKE_ICON, true, on_revoke)
        };
    let reset_target = target.clone();
    let unassigned = key.username.is_none() && key.email.is_none();
    let edit_key = key.clone();

    view! {
        <tr class="keys-row" role="row">
            <td role="cell" class="keys-key-cell">
                <span class="keys-cell-label" aria-hidden="true">"API key"</span>
                <KeyValue
                    full=key.key
                    masked=masked_key
                    reveal_label="Reveal full key"
                    hide_label="Hide full key"
                    copy_label="Copy key to clipboard"
                />
            </td>
            <td role="cell" aria-label=device_label class="keys-device-cell">
                <span class="keys-cell-label" aria-hidden="true">"Device ID"</span>
                {if device_id == UNCLAIMED_SENTINEL {
                    view! { <span class="keys-secondary-text">"Unclaimed"</span> }.into_any()
                } else {
                    view! {
                        <span class="sr-only">{device_id.clone()}</span>
                        <KeyValue
                            full=device_id
                            masked=masked_device
                            reveal_label="Reveal full device ID"
                            hide_label="Hide full device ID"
                            copy_label="Copy device ID to clipboard"
                            visual_only=true
                        />
                    }.into_any()
                }}
            </td>
            <td role="cell" class="keys-user-cell">
                <span class="keys-cell-label" aria-hidden="true">"User"</span>
                {key.username.map(|username| view! {
                    <span class="keys-owner-name">{username}</span>
                })}
                {key.email.map(|email| view! {
                    <span class="keys-secondary-text keys-owner-email">{email}</span>
                })}
                {unassigned.then(|| view! {
                    <span class="keys-secondary-text">"Unassigned"</span>
                })}
            </td>
            <td role="cell" class="keys-subscription-cell">
                <span class="keys-cell-label" aria-hidden="true">"Subscription"</span>
                <span class="keys-badge keys-badge-neutral">{key.subscription.unwrap_or_else(|| "None".to_string())}</span>
            </td>
            <td role="cell" class="keys-status-cell">
                <span class="keys-cell-label" aria-hidden="true">"Status"</span>
                <span class=status_color aria-label=status_label>{status}</span>
                {expired_at.map(|expiry| view! {
                    <time class="keys-secondary-text keys-status-expiry" datetime=expiry.to_rfc3339()>
                        <span class="sr-only">"Expiration date "</span>
                        {move || crate::ui::tz::to_local(expiry, offset.get()).format("%b %d, %Y").to_string()}
                    </time>
                })}
            </td>
            <td role="cell" class="keys-quota-cell">
                <span class="keys-cell-label" aria-hidden="true">"Quota remaining"</span>
                <div
                    class=quota_class
                    role="meter"
                    aria-label="Quota remaining"
                    aria-valuemin="0"
                    aria-valuemax=rate_total.to_string()
                    aria-valuenow=rate_remaining.to_string()
                    aria-valuetext=format!("{} of {} remaining", fmt_amount(key.rate_limit_remaining), fmt_amount(key.rate_limit_daily))
                >
                    <span style=format!("width: {remaining_pct}%")></span>
                </div>
                <span class="keys-secondary-text keys-quota-amount">{rate_display}</span>
            </td>
            <td role="cell" class="keys-created-cell">
                <span class="keys-cell-label" aria-hidden="true">"Created"</span>
                <time datetime=created_at.to_rfc3339()>
                    <span>{move || crate::ui::tz::to_local(created_at, offset.get()).format("%b %d, %Y").to_string()}</span>
                    <span class="keys-secondary-text">{move || crate::ui::tz::to_local(created_at, offset.get()).format("%H:%M").to_string()}</span>
                </time>
            </td>
            <td role="cell" class="keys-actions-cell">
                <span class="keys-cell-label" aria-hidden="true">"Actions"</span>
                <div class="keys-row-actions">
                    <RowAction
                        label="Edit key"
                        text="Edit"
                        icon=EDIT_ICON
                        on_click=Callback::new(move |_| on_edit.run(edit_key.clone()))
                    />
                    <RowAction
                        label="Reset rate limit"
                        text="Reset quota"
                        icon=RESET_ICON
                        on_click=Callback::new(move |_| on_reset.run(reset_target.clone()))
                    />
                    <RowAction
                        label=access_label
                        text=access_text
                        icon=access_icon
                        danger=access_danger
                        on_click=Callback::new(move |_| access_callback.run(target.clone()))
                    />
                </div>
            </td>
        </tr>
    }
}

#[component]
fn KeyValue(
    full: String,
    masked: String,
    reveal_label: &'static str,
    hide_label: &'static str,
    copy_label: &'static str,
    #[prop(default = false)] visual_only: bool,
) -> impl IntoView {
    let revealed = RwSignal::new(false);
    let clipboard_text = full.clone();
    view! {
        <div class="keys-value">
            <code aria-hidden=visual_only>
                {move || if revealed.get() { full.clone() } else { masked.clone() }}
            </code>
            <div class="keys-value-actions">
                <button
                    type="button"
                    class="keys-icon-button"
                    aria-label=move || if revealed.get() { hide_label } else { reveal_label }
                    title=move || if revealed.get() { hide_label } else { reveal_label }
                    on:click=move |_| revealed.update(|shown| *shown = !*shown)
                >
                    <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" aria-hidden="true">
                        <path stroke-linecap="round" stroke-linejoin="round" stroke-width="1.7" d="M15 12a3 3 0 11-6 0 3 3 0 016 0z"/>
                        <path stroke-linecap="round" stroke-linejoin="round" stroke-width="1.7" d="M2.458 12C3.732 7.943 7.523 5 12 5c4.478 0 8.268 2.943 9.542 7-1.274 4.057-5.064 7-9.542 7-4.477 0-8.268-2.943-9.542-7z"/>
                        <path stroke-linecap="round" stroke-width="1.7" d="M3 3l18 18" style:display=move || if revealed.get() { "inline" } else { "none" }/>
                    </svg>
                </button>
                <CopyButton text=clipboard_text label=copy_label/>
            </div>
        </div>
    }
}

#[component]
fn RowAction(
    label: &'static str,
    text: &'static str,
    icon: &'static str,
    on_click: Callback<()>,
    #[prop(default = false)] danger: bool,
) -> impl IntoView {
    view! {
        <button
            type="button"
            class="keys-icon-button keys-row-action"
            class:keys-danger=danger
            aria-label=label
            title=label
            on:click=move |_| on_click.run(())
        >
            <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" aria-hidden="true">
                <path stroke-linecap="round" stroke-linejoin="round" stroke-width="1.7" d=icon/>
            </svg>
            <span aria-hidden="true">{text}</span>
        </button>
    }
}

#[cfg(test)]
mod tests {
    use super::fmt_amount;

    #[test]
    fn fmt_amount_hides_float_noise() {
        assert_eq!(fmt_amount(5377.899999999991), "5377.9");
    }

    #[test]
    fn fmt_amount_drops_trailing_zeros() {
        assert_eq!(fmt_amount(6000.0), "6000");
        assert_eq!(fmt_amount(12.5), "12.5");
        assert_eq!(fmt_amount(0.0), "0");
    }

    #[test]
    fn fmt_amount_rounds_to_two_decimals() {
        assert_eq!(fmt_amount(1234.567), "1234.57");
    }
}
