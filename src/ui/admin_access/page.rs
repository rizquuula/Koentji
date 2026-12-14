use crate::services::{get_current_user, login};
use crate::ui::design::{Button, ButtonType, Input, Stack};
use crate::ui::shell::layout::{Brand, ThemeSwitch};
use leptos::prelude::*;
use leptos_meta::Title;

#[component]
pub fn LoginPage() -> impl IntoView {
    let user_resource = Resource::new(|| (), |_| get_current_user());

    Effect::new(move |_| {
        if let Some(Ok(Some(_))) = user_resource.get() {
            leptos::prelude::window()
                .location()
                .set_href("/dashboard")
                .ok();
        }
    });

    let initial = if crate::services::MOCK { "demo" } else { "" };
    let username = RwSignal::new(initial.to_owned());
    let password = RwSignal::new(initial.to_owned());
    let error = RwSignal::new(None::<String>);
    let loading = RwSignal::new(false);

    let handle_submit = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        loading.set(true);
        error.set(None);

        let user = username.get();
        let pass = password.get();

        leptos::task::spawn_local(async move {
            match login(user, pass).await {
                Ok(true) => {
                    leptos::prelude::window()
                        .location()
                        .set_href("/dashboard")
                        .ok();
                }
                Ok(false) => {
                    error.set(Some("Invalid username or password".to_string()));
                    loading.set(false);
                }
                Err(_) => {
                    error.set(Some(
                        "Could not sign in. Check your connection and try again.".into(),
                    ));
                    loading.set(false);
                }
            }
        });
    };

    view! {
        <Title text="Sign in · Koentji"/>
        <div class="signin">
            <header class="public-bar"><Brand/><ThemeSwitch/></header>
            <main>
                <div class="signin-panel">
                    <h1>"Sign in to Koentji"</h1>
                    <p>{if crate::services::MOCK {
                        "Local preview. Use the sample account below."
                    } else {
                        "Enter your administrator credentials."
                    }}</p>
                    <form method="post" on:submit=handle_submit>
                        <Stack gap=crate::ui::design::StackGap::Loose>
                            <Show when=move || error.get().is_some()>
                                <div
                                    role="alert"
                                    class="bg-surface-muted border border-surface-strong text-ink-heading px-4 py-3 rounded-control text-sm"
                                >
                                    {move || error.get().unwrap_or_default()}
                                </div>
                            </Show>

                            <div>
                                <label for="login-username" class="block text-sm font-medium text-ink-body mb-1">"Username"</label>
                                <Input id="login-username" value=username readonly=Signal::derive(|| crate::services::MOCK) autocomplete="username" required=true placeholder="Enter your username" />
                            </div>

                            <div>
                                <label for="login-password" class="block text-sm font-medium text-ink-body mb-1">"Password"</label>
                                <Input
                                    id="login-password"
                                    value=password
                                    readonly=Signal::derive(|| crate::services::MOCK)
                                    input_type="password"
                                    autocomplete="current-password"
                                    required=true
                                    placeholder="Enter your password"
                                />
                            </div>

                            <Button
                                button_type=ButtonType::Submit
                                full_width=true
                                disabled=Signal::derive(move || loading.get())
                            >
                                {move || if loading.get() { "Signing in..." } else { "Sign In" }}
                            </Button>
                        </Stack>
                    </form>
                </div>
                <a href="/quickstart" rel="external">"Read the quickstart guide"</a>
            </main>
        </div>
    }
}
