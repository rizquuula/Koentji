//! Data for the standalone browser preview. No server functions or API client.
mod actions;
mod reports;
mod seed;

pub use actions::*;
pub use reports::*;

use crate::models::{AuditEntry, AuthenticationKey, RateLimitInterval, SubscriptionType};
use crate::ui::design::modal::ConfirmModal;
use leptos::prelude::*;
use serde::{Deserialize, Serialize};

pub const MOCK: bool = true;
const STORAGE_KEY: &str = "koentji.preview.v1";

#[wasm_bindgen::prelude::wasm_bindgen(start)]
pub fn start() {
    console_error_panic_hook::set_once();
    leptos::mount::mount_to_body(crate::app::App);
}

#[derive(Serialize, Deserialize)]
struct State {
    keys: Vec<AuthenticationKey>,
    #[serde(default)]
    hide_revoked: bool,
    plans: Vec<SubscriptionType>,
    intervals: Vec<RateLimitInterval>,
    activity: Vec<AuditEntry>,
}

impl State {
    fn record(&mut self, action: &str, key: &AuthenticationKey) {
        self.activity.insert(
            0,
            AuditEntry {
                event_type: action.into(),
                aggregate_id: Some(key.id),
                actor: "Demo".into(),
                summary: format!(
                    "{} · {}",
                    key.masked_key(),
                    key.username.as_deref().unwrap_or("Unassigned")
                ),
                occurred_at: chrono::Utc::now(),
            },
        );
        self.activity.truncate(10);
    }
}

fn storage() -> Result<web_sys::Storage, ServerFnError> {
    window()
        .session_storage()
        .ok()
        .flatten()
        .ok_or_else(|| ServerFnError::new("Allow session storage to edit sample data."))
}

fn load() -> State {
    storage()
        .ok()
        .and_then(|s| s.get_item(STORAGE_KEY).ok().flatten())
        .and_then(|json| serde_json::from_str(&json).ok())
        .unwrap_or_else(|| {
            let state = seed::sample();
            // A storage-restricted tab can still browse the example screens.
            let _ = save(&state);
            state
        })
}

fn save(state: &State) -> Result<(), ServerFnError> {
    let json = serde_json::to_string(state)?;
    storage()?
        .set_item(STORAGE_KEY, &json)
        .map_err(|_| ServerFnError::new("Could not save edits in this tab."))
}

// Direct links open immediately. The sign-in page exercises the form locally.
pub async fn get_current_user() -> Result<Option<String>, ServerFnError> {
    Ok((window().location().pathname().as_deref() != Ok("/login")).then(|| "Demo".into()))
}

pub async fn login(username: String, password: String) -> Result<bool, ServerFnError> {
    Ok(username == "demo" && password == "demo")
}

pub async fn logout() -> Result<(), ServerFnError> {
    Ok(())
}

pub fn preview_controls() -> impl IntoView {
    let confirm = RwSignal::new(false);
    let toast = crate::ui::design::toast::use_toast();
    view! {
        <button type="button" class="preview-reset" aria-label="Reset mock data" title="Reset mock data"
            on:click=move |_| confirm.set(true)>
            "Mock" <span>" · Reset"</span>
            <crate::ui::shell::layout::Icon path="M3 11a9 9 0 1 1 3 8M3 4v7h7"/>
        </button>
        <ConfirmModal
            show=confirm
            title="Reset mock data?"
            message="This will replace your edits in this tab with the original sample data."
            confirm_label="Reset data"
            on_cancel=move |_| confirm.set(false)
            on_confirm=move |_| {
                confirm.set(false);
                if save(&seed::sample()).is_ok() {
                    let _ = window().location().replace("/dashboard");
                } else {
                    toast.error("Could not reset sample data. Allow session storage and try again.");
                }
            }
        />
    }
}
