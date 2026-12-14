use crate::services::{get_current_user, logout};
use crate::ui::design::toast::{use_toast, ToastContainer};
use leptos::prelude::*;
use leptos_meta::Title;

#[component]
pub fn Brand() -> impl IntoView {
    view! {
        <a class="wordmark" href="/" rel="external" aria-label="Koentji home">
            <img src="/assets/koentji.svg" width="34" height="34" alt=""/>
            <span>"Koentji"</span>
        </a>
    }
}

#[component]
pub fn Icon(path: &'static str) -> impl IntoView {
    view! {
        <svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor"
            stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
            <path d=path/>
        </svg>
    }
}

#[component]
pub fn ThemeSwitch() -> impl IntoView {
    view! {
        <button class="icon-button theme-switch" type="button" data-theme-switch="">
            <span class="when-light">
                <Icon path="M20.7 13.2A9 9 0 0 1 10.8 3.3a9 9 0 1 0 9.9 9.9Z"/>
                <span class="sr-only">"Use dark theme"</span>
            </span>
            <span class="when-dark">
                <Icon path="M17 12a5 5 0 1 1-10 0 5 5 0 1 1 10 0ZM12 2v2m0 16v2M2 12h2m16 0h2M5 5l1.4 1.4m11.2 11.2L19 19M5 19l1.4-1.4M17.6 6.4 19 5"/>
                <span class="sr-only">"Use light theme"</span>
            </span>
        </button>
    }
}

const WORKSPACE: [(&str, &str, &str); 5] = [
    (
        "dashboard",
        "Dashboard",
        "M3 3h7v8H3zM14 3h7v5h-7zM3 15h7v6H3zM14 12h7v9h-7z",
    ),
    (
        "keys",
        "Keys",
        "M21 8a5.5 5.5 0 0 1-7 5.3L10 17H7v3H3v-4l7.2-7A5.5 5.5 0 1 1 21 8ZM16 7h.1",
    ),
    ("analytics", "Analytics", "M4 20V10m8 10V4m8 16v-6"),
    (
        "subscriptions",
        "Subscriptions",
        "m12 3 10 5-10 5L2 8l10-5Zm-10 9 10 5 10-5M2 16l10 5 10-5",
    ),
    (
        "limits-interval",
        "Rate Limits",
        "M21 13a9 9 0 1 1-18 0 9 9 0 1 1 18 0ZM12 8v5l3 2M9 2h6",
    ),
];
const RESOURCES: [(&str, &str, &str); 3] = [
    (
        "quickstart",
        "Quickstart",
        "M12 6Q7 3 2 5v14q5-2 10 1 5-3 10-1V5q-5-2-10 1v14",
    ),
    ("docs", "API Docs", "m7 7-5 5 5 5m10-10 5 5-5 5M14 4l-4 16"),
    (
        "about",
        "About",
        "M22 12a10 10 0 1 1-20 0 10 10 0 1 1 20 0ZM12 11v5m0-9v.2",
    ),
];

fn nav_link(
    (route, label, path): (&'static str, &'static str, &'static str),
    active: &str,
) -> impl IntoView + use<> {
    let external = route == "docs";
    view! {
        <a class="nav-link" href=format!("/{route}") rel="external noopener"
            title=label aria-label=label aria-current=(active == route).then_some("page")
            target=external.then_some("_blank")>
            <Icon path=path/><span>{label}</span>
            {external.then(|| view! { <span class="outbound"><Icon path="M6 18 18 6M7 6h11v11"/></span> })}
        </a>
    }
}

#[component]
pub fn Layout(
    #[prop(into)] active_tab: String,
    #[prop(default = true)] require_auth: bool,
    children: Children,
) -> impl IntoView {
    #[cfg(all(feature = "mock", not(any(feature = "ssr", feature = "hydrate"))))]
    let preview = crate::services::preview_controls();
    #[cfg(any(not(feature = "mock"), feature = "ssr", feature = "hydrate"))]
    let preview = ();
    let user = Resource::new(|| (), |_| get_current_user());
    let logged_in = move || matches!(user.get(), Some(Ok(Some(_))));
    let toast = use_toast();
    if require_auth {
        Effect::new(move |_| {
            if let Some(Ok(None)) = user.get() {
                let _ = window().location().replace("/login");
            }
        });
    }
    let sign_out = Action::new(move |_: &()| async move {
        if logout().await.is_ok() {
            let _ = window().location().replace("/login");
        } else {
            toast.error("Could not sign out. Please try again.");
        }
    });
    let active = active_tab.replace('_', "-");
    let section = WORKSPACE
        .iter()
        .chain(RESOURCES.iter())
        .find(|(slug, _, _)| *slug == active)
        .map(|(_, label, _)| *label)
        .unwrap_or(if active == "terms" {
            "Terms"
        } else {
            "Privacy"
        });
    let workspace_active = active.clone();
    let resources = RESOURCES
        .into_iter()
        .map(|entry| nav_link(entry, &active))
        .collect_view();

    view! {
        <Title text=format!("{section} · Koentji")/>
        <div class=if require_auth { "app-frame" } else { "docs-frame" }>
            <a class="skip" href="#content">"Skip to content"</a>
            <nav class="navigation" id="navigation" aria-label="Main">
                <div class="nav-head">
                    <Brand/>
                    <button type="button" class="icon-button mobile-only" data-close-nav="" aria-label="Close menu">
                        <Icon path="M6 6l12 12M18 6 6 18"/>
                    </button>
                </div>
                <Suspense fallback=|| ()>
                    <Show when=logged_in>
                        <div class="nav-group workspace">
                            <p>"Workspace"</p>
                            {WORKSPACE.into_iter().map(|entry| nav_link(entry, &workspace_active)).collect_view()}
                        </div>
                    </Show>
                </Suspense>
                <div class="nav-group resources">
                    <p>"Resources"</p>
                    {resources}
                </div>
                <div class="nav-account">
                    <Suspense fallback=|| ()>
                        {move || user.get().map(|result| match result {
                            Ok(Some(username)) => {
                                let initial = username.chars().next().unwrap_or('A').to_uppercase().to_string();
                                view! {
                                    <div class="identity">
                                        <span class="avatar" aria-hidden="true">{initial}</span>
                                        <div><strong>{username}</strong><small>"Administrator"</small></div>
                                    </div>
                                    <button class="icon-button" type="button" title="Logout" aria-label="Logout"
                                        disabled=move || sign_out.pending().get()
                                        on:click=move |_| { sign_out.dispatch(()); }>
                                        <Icon path="M10 4H4v16h6m-1-8h12m-5-5 5 5-5 5"/>
                                    </button>
                                }.into_any()
                            }
                            _ => view! { <a class="action-link" rel="external" href="/login">"Login"</a> }.into_any(),
                        })}
                    </Suspense>
                </div>
            </nav>
            <div class="nav-backdrop" aria-hidden="true" data-close-nav=""></div>
            <div class="page">
                <header class="toolbar">
                    <button type="button" class="icon-button mobile-only" aria-label="Open menu" aria-controls="navigation" aria-expanded="false" data-open-nav="">
                        <Icon path="M3 6h18M3 12h18M3 18h18"/>
                    </button>
                    <div class="mobile-only"><Brand/></div>
                    <button class="icon-button rail-switch" data-rail-switch="" type="button" title="Toggle sidebar" aria-label="Toggle sidebar">
                        <Icon path="M3 5a1 1 0 0 1 1-1h16a1 1 0 0 1 1 1v14a1 1 0 0 1-1 1H4a1 1 0 0 1-1-1ZM9 4v16"/>
                    </button>
                    <div class="crumbs"><span>{if require_auth { "Workspace" } else { "Resources" }}</span><Icon path="m9 6 6 6-6 6"/>{section}</div>
                    {preview}
                    <ThemeSwitch/>
                </header>
                <main id="content" tabindex="-1">{children()}</main>
            </div>
        </div>
        <ToastContainer/>
    }
}
