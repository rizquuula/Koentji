use crate::ui::design::toast::use_toast;
use leptos::prelude::*;
use std::time::Duration;

const COPY_ICON: &str = "M8 16H6a2 2 0 01-2-2V6a2 2 0 012-2h8a2 2 0 012 2v2m-6 12h8a2 2 0 002-2v-8a2 2 0 00-2-2h-8a2 2 0 00-2 2v8a2 2 0 002 2z";
const CHECK_ICON: &str = "M5 13l4 4L19 7";

#[component]
pub fn CopyButton(
    text: String,
    label: &'static str,
    #[prop(optional)] visible_label: Option<&'static str>,
) -> impl IntoView {
    let copied = RwSignal::new(false);
    let reset = StoredValue::new(None::<TimeoutHandle>);
    let toast = use_toast();

    let handle_copy = move |_| {
        // Start the write inside the click handler while user activation is
        // available. The success indicator waits for the browser's result.
        copy_to_clipboard(&text, move |success| {
            reset.try_update_value(|timer| {
                if let Some(handle) = timer.take() {
                    handle.clear();
                }
            });
            if copied.try_set(success).is_some() {
                return;
            }

            if success {
                if let Ok(handle) = set_timeout_with_handle(
                    move || {
                        let _ = copied.try_set(false);
                    },
                    Duration::from_secs(3),
                ) {
                    reset.set_value(Some(handle));
                }
            } else {
                toast.error("Clipboard access failed. Reveal the value to copy it manually.");
            }
        });
    };

    view! {
        <button
            type="button"
            class=if visible_label.is_some() { "keys-button keys-button-secondary" } else { "keys-icon-button" }
            class:keys-copied=move || copied.get()
            aria-label=label
            title=move || if copied.get() { "Copied" } else { label }
            on:click=handle_copy
        >
            <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" aria-hidden="true">
                <path stroke-linecap="round" stroke-linejoin="round" stroke-width="1.7" d=move || if copied.get() { CHECK_ICON } else { COPY_ICON }/>
            </svg>
            {visible_label.map(|label| view! {
                <span aria-hidden="true">{move || if copied.get() { "Copied" } else { label }}</span>
            })}
        </button>
        <span class="sr-only" aria-live="polite">{move || if copied.get() { "Copied to clipboard" } else { "" }}</span>
    }
}

fn copy_to_clipboard(text: &str, on_result: impl FnOnce(bool) + 'static) {
    let Some(window) = web_sys::window() else {
        on_result(false);
        return;
    };
    let navigator = window.navigator();
    let clipboard = js_sys::Reflect::get(navigator.as_ref(), &"clipboard".into());
    if clipboard.is_ok_and(|value| !value.is_null() && !value.is_undefined()) {
        let write = navigator.clipboard().write_text(text);
        leptos::task::spawn_local(async move {
            on_result(js_sys::futures::JsFuture::from(write).await.is_ok());
        });
    } else {
        on_result(copy_via_textarea(&window, text).unwrap_or(false));
    }
}

// Use the browser's legacy clipboard command on plain HTTP, where
// navigator.clipboard is unavailable. Restore focus to the clicked control.
fn copy_via_textarea(window: &web_sys::Window, text: &str) -> Option<bool> {
    use wasm_bindgen::JsCast;

    let document = window.document()?;
    let html_document = document.clone().dyn_into::<web_sys::HtmlDocument>().ok()?;
    let focused = document
        .active_element()
        .and_then(|element| element.dyn_into::<web_sys::HtmlElement>().ok());

    let textarea = document
        .create_element("textarea")
        .ok()?
        .dyn_into::<web_sys::HtmlTextAreaElement>()
        .ok()?;
    textarea.set_value(text);
    textarea
        .set_attribute("style", "position:fixed;top:0;left:-9999px;opacity:0;")
        .ok()?;
    textarea.set_attribute("readonly", "").ok()?;

    let body = document.body()?;
    body.append_child(&textarea).ok()?;
    textarea.select();
    let copied = html_document.exec_command("copy").unwrap_or(false);
    let _ = body.remove_child(&textarea);
    if let Some(element) = focused {
        let _ = element.focus();
    }
    Some(copied)
}
