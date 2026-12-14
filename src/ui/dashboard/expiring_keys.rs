use crate::models::{DashboardInsights, ExpiringKey};
use crate::ui::design::{Badge, BadgeTone};
use crate::ui::tz::{to_local, use_tz_offset};
use leptos::prelude::*;

/// Truncate a long API key for display: first 8 chars + "…" + last 4. Short
/// keys (≤ 13 chars) pass through unchanged.
fn truncate_key(key: &str) -> String {
    let chars: Vec<char> = key.chars().collect();
    if chars.len() <= 13 {
        return key.to_string();
    }
    let head: String = chars.iter().take(8).collect();
    let tail: String = chars.iter().skip(chars.len() - 4).collect();
    format!("{head}…{tail}")
}

/// The Owner column: prefer a human name, fall back to email, then to the
/// bound device. A pre-issued key with none of those still shows its sentinel
/// device rather than an empty cell.
fn owner_label(row: &ExpiringKey) -> String {
    if let Some(username) = row.username.as_ref().filter(|s| !s.is_empty()) {
        return username.clone();
    }
    if let Some(email) = row.email.as_ref().filter(|s| !s.is_empty()) {
        return email.clone();
    }
    row.device_id.clone()
}

/// Days-left badge tone: red inside the one-week danger zone, amber beyond.
fn days_left_tone(days_left: i64) -> BadgeTone {
    if days_left <= 7 {
        return BadgeTone::Danger;
    }
    BadgeTone::Warning
}

fn days_left_label(days_left: i64) -> String {
    if days_left == 1 {
        return "1 day".to_string();
    }
    format!("{days_left} days")
}

/// "Expiring Soon" early-warning panel: the soonest-lapsing active keys in
/// the next 90 days. Independent of the date-range picker — it always shows
/// the live picture. The heading is a real `<h2>` so e2e can target the panel
/// by role.
#[component]
pub fn ExpiringKeys(#[prop(into)] insights: Signal<Option<DashboardInsights>>) -> impl IntoView {
    let rows = Signal::derive(move || insights.get().map(|i| i.expiring_keys).unwrap_or_default());
    // Local-timezone offset for the "Expires" date, read reactively.
    let tz = use_tz_offset();

    view! {
        <div class="dashboard-panel dashboard-expiring">
            <div class="dashboard-panel-header">
                <span class="dashboard-icon" data-tone="expired">
                    <svg aria-hidden="true" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.65" stroke-linecap="round" stroke-linejoin="round">
                        <path d="M10.3 4.9 3 18a1.6 1.6 0 0 0 1.4 2.4h15.2A1.6 1.6 0 0 0 21 18L13.7 4.9a2 2 0 0 0-3.4 0ZM12 9v4.5m0 3.5h.01"/>
                    </svg>
                </span>
                <div>
                    <h2>"Expiring Soon"</h2>
                    <p>"Active keys due in the next 90 days."</p>
                </div>
                <a class="dashboard-panel-link" href="/keys?status=expiring" aria-label="View expiring keys">
                    "View keys"
                    <svg aria-hidden="true" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round">
                        <path d="M5 12h14m-5-5 5 5-5 5"/>
                    </svg>
                </a>
            </div>
            <Show
                when=move || !rows.get().is_empty()
                fallback=|| view! {
                    <div class="dashboard-empty dashboard-expiring-empty">
                        <svg aria-hidden="true" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.65" stroke-linecap="round" stroke-linejoin="round">
                            <path d="M12 21a9 9 0 1 0 0-18 9 9 0 0 0 0 18Zm-4-9 2.5 2.5L16 9"/>
                        </svg>
                        <p>"No keys expiring in the next 90 days"</p>
                    </div>
                }
            >
                <ul class="dashboard-expiry-list" role="list" aria-label="Upcoming expirations" tabindex="0">
                    <For
                        each=move || rows.get()
                        key=|r| r.key.clone()
                        let:row
                    >
                        {
                            let short_key = truncate_key(&row.key);
                            let owner = owner_label(&row);
                            let expired_at = row.expired_at;
                            let iso_date = expired_at.to_rfc3339();
                            let expires =
                                move || to_local(expired_at, tz.get()).format("%d %b %Y").to_string();
                            let tone = days_left_tone(row.days_left);
                            let label = days_left_label(row.days_left);
                            view! {
                                <li class="dashboard-expiry-row">
                                    <div>
                                        <code>{short_key}</code>
                                        <span>{owner}</span>
                                    </div>
                                    <div>
                                        <Badge tone=tone>{label}</Badge>
                                        <time datetime=iso_date>{expires}</time>
                                    </div>
                                </li>
                            }
                        }
                    </For>
                </ul>
                <Show when=move || rows.get().len() == 10>
                    <p class="dashboard-list-caption">"Showing the 10 soonest expirations"</p>
                </Show>
            </Show>
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truncate_long_key_keeps_head_and_tail() {
        assert_eq!(truncate_key("klab_ABCDEFGHIJKLMNOP"), "klab_ABC…MNOP");
    }

    #[test]
    fn truncate_short_key_passes_through() {
        assert_eq!(truncate_key("klab_short"), "klab_short");
        assert_eq!(truncate_key("1234567890123"), "1234567890123");
    }

    fn a_row() -> ExpiringKey {
        ExpiringKey {
            key: "klab_owner".to_string(),
            username: None,
            email: None,
            device_id: "device-7".to_string(),
            expired_at: chrono::Utc::now(),
            days_left: 5,
        }
    }

    #[test]
    fn owner_prefers_username_then_email_then_device() {
        let mut row = a_row();
        assert_eq!(owner_label(&row), "device-7");

        row.email = Some("user@example.com".to_string());
        assert_eq!(owner_label(&row), "user@example.com");

        row.username = Some("alice".to_string());
        assert_eq!(owner_label(&row), "alice");
    }

    #[test]
    fn owner_skips_empty_strings() {
        let mut row = a_row();
        row.username = Some(String::new());
        row.email = Some(String::new());
        assert_eq!(owner_label(&row), "device-7");
    }

    #[test]
    fn days_left_danger_within_a_week() {
        assert_eq!(days_left_tone(1), BadgeTone::Danger);
        assert_eq!(days_left_tone(7), BadgeTone::Danger);
        assert_eq!(days_left_tone(8), BadgeTone::Warning);
        assert_eq!(days_left_tone(30), BadgeTone::Warning);
    }

    #[test]
    fn days_left_label_singular_and_plural() {
        assert_eq!(days_left_label(1), "1 day");
        assert_eq!(days_left_label(2), "2 days");
        assert_eq!(days_left_label(30), "30 days");
    }
}
