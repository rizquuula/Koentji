use crate::ui::shell::layout::{Brand, Icon, ThemeSwitch};
use leptos::prelude::*;
use leptos_meta::Title;

#[component]
pub fn LandingPage() -> impl IntoView {
    view! {
        <Title text="Koentji · API key management"/>
        <div class="landing">
            <header class="public-bar">
                <Brand/>
                <nav aria-label="Resources">
                    <a href="/quickstart" rel="external">"Quickstart"</a>
                    <a href="/docs/" target="_blank" rel="noopener">"API Docs"</a>
                    <a href="/about" rel="external">"About"</a>
                </nav>
                <ThemeSwitch/>
                <a class="signin-link" href="/login" rel="external">"Sign In"<Icon path="M4 12h16m-6-6 6 6-6 6"/></a>
            </header>

            <main>
                <section class="hero">
                    <div class="hero-copy">
                        <p class="eyebrow"><span></span>"Open source · Self-hosted"</p>
                        <h1><span class="sr-only">"Koentji — "</span>"API keys, "<br/><em>"in your control."</em></h1>
                        <p>"Issue keys, set usage limits, and see which devices have access. Connect your app with a single API call."</p>
                        <div class="hero-actions">
                            <a class="action-link" href="/quickstart" rel="external">"View Quickstart"<Icon path="M4 12h16m-6-6 6 6-6 6"/></a>
                            <a href="https://github.com/rizquuula/Koentji" target="_blank" rel="noopener noreferrer">
                                "GitHub"<Icon path="M6 18 18 6M7 6h11v11"/>
                            </a>
                        </div>
                    </div>
                    <KeyExample/>
                </section>

                <section class="capabilities" aria-label="Features">
                    <div>
                        <Icon path="M21 8a5.5 5.5 0 0 1-7 5.3L10 17H7v3H3v-4l7.2-7A5.5 5.5 0 1 1 21 8ZM16 7h.1"/>
                        <h2>"Device access"</h2>
                        <p>"Assign a device now or let the first device claim its key. Revoke access when needed."</p>
                    </div>
                    <div>
                        <Icon path="m12 3 10 5-10 5L2 8l10-5Zm-10 9 10 5 10-5M2 16l10 5 10-5"/>
                        <h2>"Subscription tiers"</h2>
                        <p>"Set a quota and reset interval for each plan, with expiration dates for time-limited access."</p>
                    </div>
                    <div>
                        <Icon path="M4 20V10m8 10V4m8 16v-6"/>
                        <h2>"Usage analytics"</h2>
                        <p>"Track request volume, denied requests, and response times to spot problems early."</p>
                    </div>
                </section>
            </main>
            <footer class="public-footer">
                <Brand/>
                <a href="/quickstart" rel="external">"Quickstart"</a>
                <a href="/docs/" target="_blank" rel="noopener">"API Docs"</a>
                <a href="/about" rel="external">"About"</a>
                <a href="/terms" rel="external">"Terms"</a>
                <a href="/privacy" rel="external">"Privacy"</a>
            </footer>
        </div>
    }
}

/// An isolated local example. No API requests or credentials are involved.
#[component]
fn KeyExample() -> impl IntoView {
    let enabled = RwSignal::new(true);
    view! {
        <div class="example-scene">
            <section class="key-example" aria-label="Interactive example">
                <div class="example-heading">
                    <span class="example-icon"><Icon path="M4 4h16a1 1 0 0 1 1 1v11H3V5a1 1 0 0 1 1-1ZM2 20h20"/></span>
                    <div><h2>"Studio laptop"</h2><small>"Example device"</small></div>
                    <button type="button" role="switch" aria-label="Allow example device access"
                        aria-checked=move || enabled.get().to_string()
                        on:click=move |_| enabled.update(|value| *value = !*value)><span></span></button>
                </div>
                <div class="example-key"><Icon path="M21 8a5.5 5.5 0 0 1-7 5.3L10 17H7v3H3v-4l7.2-7A5.5 5.5 0 1 1 21 8ZM16 7h.1"/>
                    <code>"klab_••••••••••e92a"</code>
                </div>
                <div class="quota-label"><span>"Daily usage"</span><strong>"6,240 / 10,000"</strong></div>
                <div class="quota-bar" aria-hidden="true"></div>
                <div class="example-response" role="status" class:denied=move || !enabled.get()>
                    <code>"POST /v1/auth"</code>
                    <span>{move || if enabled.get() { "200 OK" } else { "401 Unauthorized" }}</span>
                </div>
            </section>
        </div>
    }
}
