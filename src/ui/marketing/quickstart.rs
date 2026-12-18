use super::dto::DtoReference;
use crate::ui::shell::layout::Layout;
use leptos::prelude::*;
use leptos_router::hooks::query_signal;

#[component]
pub fn QuickstartPage() -> impl IntoView {
    let (version, _) = query_signal::<String>("version");
    let (mode, _) = query_signal::<String>("view");
    let reference = move || mode.get().as_deref() == Some("dto");
    let language = RwSignal::new("cURL");
    let selected = move || match version.get().as_deref() {
        Some("v2") => "v2",
        Some("v3") => "v3",
        _ => "v1",
    };
    let versions = [
        ("v1", "Key + device", "JSON · Uses quota"),
        ("v2", "Alias of v1", "JSON · Same quota"),
        ("v3", "Opt-in pilot", "Lease · 1 unit per renewal"),
    ];
    view! {
        <Layout active_tab="quickstart" require_auth=false>
            <div class="auth-guide">
                <h1>"Quickstart"</h1>
                <p>"Choose your authentication version."</p>
                <nav class="guide-versions" aria-label="Authentication version">
                    {versions.into_iter().map(|(id, name, detail)| view! {
                        <a href=move || format!("/quickstart?version={id}{}", if reference() { "&view=dto" } else { "" })
                            aria-current=move || (selected() == id).then_some("page")>
                            <strong>{id}</strong>
                            <span>{name}</span>
                            <small>{detail}</small>
                        </a>
                    }).collect_view()}
                </nav>
                <nav class="guide-modes" aria-label="Documentation">
                    <a href=move || format!("/quickstart?version={}", selected())
                        aria-current=move || (!reference()).then_some("page")>"Guide"</a>
                    <a href=move || format!("/quickstart?version={}&view=dto", selected())
                        aria-current=move || reference().then_some("page")>"DTO reference"</a>
                </nav>
                {move || match (selected(), reference()) {
                    (version, true) => view! { <DtoReference version=version/> }.into_any(),
                    ("v3", false) => view! { <LeaseGuide/> }.into_any(),
                    (version, false) => view! { <KeyGuide version=version language=language/> }.into_any(),
                }}
            </div>
        </Layout>
    }
}

const CURL: &str = r#"curl https://example.com/{version}/auth \
  -H 'Content-Type: application/json' \
  -d '{
    "auth_key": "klab_example",
    "auth_device": "device-01",
    "rate_limit_usage": 1
  }'"#;

const JAVASCRIPT: &str = r#"async function validateKey(key, device, usage = 1) {
  const response = await fetch('https://example.com/{version}/auth', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({
      auth_key: key,
      auth_device: device,
      rate_limit_usage: usage
    })
  });
  if (!response.ok) throw new Error('HTTP ' + response.status);
  return (await response.json()).data;
}"#;

const PYTHON: &str = r#"import requests

def validate_key(key, device, usage=1):
    response = requests.post(
        "https://example.com/{version}/auth",
        json={
            "auth_key": key,
            "auth_device": device,
            "rate_limit_usage": usage,
        },
        timeout=10,
    )
    response.raise_for_status()
    return response.json()["data"]"#;

const SUCCESS: &str = r#"{
  "status": "success",
  "data": {
    "key": "klab_example",
    "device": "device-01",
    "subscription": "pro",
    "username": null,
    "email": null,
    "valid_until": "2027-12-31T00:00:00Z",
    "rate_limit_remaining": 842
  }
}"#;

const DENIED: &str = r#"{
  "error": {
    "en": "Authentication key invalid or not exists in our system.",
    "id": "<Indonesian translation>"
  },
  "message": "Authentication key invalid or not exists in our system."
}"#;

#[component]
fn KeyGuide(version: &'static str, language: RwSignal<&'static str>) -> impl IntoView {
    let example = move || {
        let template = match language.get() {
            "JavaScript" => JAVASCRIPT,
            "Python" => PYTHON,
            _ => CURL,
        };
        template.replace("{version}", version)
    };
    view! {
        <section>
            <h2>{format!("Validate a key with {version}")}</h2>
            <p>"V1 and v2 share the same request, response, and quota. Only the URL changes."</p>
            <p>"Use an existing key or select "<strong>"Create Key"</strong>" on the "<a href="/keys">"Keys"</a>
                " page. Replace "<code>"example.com"</code>" with your Koentji host and supply the key and matching device ID."</p>
            <div class="guide-sample">
                <div class="guide-bar">
                    <code><b>"POST "</b>{format!("/{version}/auth")}</code>
                    <div role="group" aria-label="Request language">
                        {["cURL", "JavaScript", "Python"].into_iter().map(|name| view! {
                            <button type="button" aria-pressed=move || (language.get() == name).to_string()
                                on:click=move |_| language.set(name)>{name}</button>
                        }).collect_view()}
                    </div>
                </div>
                <pre tabindex="0" aria-label="Request example"><code>{example}</code></pre>
            </div>
            <h3>"Request fields"</h3>
            <dl>
                <dt><code>"auth_key"</code></dt>
                <dd>"Required string. The API key issued for this license."</dd>
                <dt><code>"auth_device"</code></dt>
                <dd>"Required string. The device ID bound to the key."</dd>
                <dt><code>"rate_limit_usage"</code></dt>
                <dd>"Optional number. Positive fractions are allowed. Omitted, zero, and negative values count as 1 unit."</dd>
            </dl>
        </section>
        <section>
            <h2>"Read the response"</h2>
            <p>"A successful request deducts usage and returns "<code>"rate_limit_remaining"</code>
                " rounded up to a whole number. The subscription, username, email, and expiry can be null."</p>
            <div class="guide-sample">
                <div class="guide-bar"><code><b>"200 OK"</b></code>"JSON"</div>
                <pre tabindex="0" aria-label="Success response"><code>{SUCCESS}</code></pre>
            </div>
            <p>"Quota resets once the configured interval has elapsed since the last successful use. Administrators manage these settings in "
                <a href="/subscriptions">"Subscriptions"</a>" and "<a href="/limits-interval">"Rate Limits"</a>"."</p>
            <h3>"Errors"</h3>
            <dl>
                <dt>"401 Unauthorized"</dt>
                <dd>"Check the key, device binding, revocation, and license or trial expiry."</dd>
                <dt>"429 Too Many Requests"</dt>
                <dd>"The requested usage exceeds the available quota. Wait for a reset or review the subscription."</dd>
                <dt>"500 Internal Server Error"</dt>
                <dd>"The server could not complete validation. Only the English error is available."</dd>
            </dl>
            <details>
                <summary>"Example denial for an unknown key"</summary>
                <p>"For 401 and 429 responses, use "<code>"error.en"</code>" or "<code>"error.id"</code>
                    ". The fallback "<code>"message"</code>" repeats the English text."</p>
                <pre tabindex="0" aria-label="Example denial"><code>{DENIED}</code></pre>
            </details>
        </section>
    }
}

const CHALLENGE: &str = r#"{
  "v": 3,
  "product": "example-addon",
  "operation": "activate",
  "client_nonce": "<32 random bytes as unpadded base64url>"
}"#;

const RENEWAL: &str = r#"{
  "v": 3,
  "product": "example-addon",
  "aud": "koentji",
  "operation": "auth",
  "method": "POST",
  "path": "/v3/auth",
  "request_id": "<32 random bytes as unpadded base64url>",
  "client_nonce": "<nonce from the challenge request>",
  "challenge_id": "<verified challenge ID>",
  "installation_id": "<enrolled installation ID>"
}"#;

#[component]
fn LeaseGuide() -> impl IntoView {
    view! {
        <section>
            <h2>"Connect an add-on to v3"</h2>
            <p class="guide-notice"><strong>"Live production pilot."</strong>
                " The pilot runs at "<a href="https://koentji.lorongdimensi.com/">"koentji.lorongdimensi.com"</a>
                ". For self-hosted deployments, confirm that the operator has enabled v3."</p>
            <p>"The customer enters a license key on first use. After enrollment, the add-on renews access with its installation keys. Each successful renewal costs one unit of the quota shared with v1 and v2. Challenges, enrollment, recovery and exact retries are free."</p>
            <p>"Replace "<code>"example-addon"</code>" in the examples with your add-on ID. Each license row supports one active installation. Switching add-ons requires an operator reset and fresh keys."</p>
            <p>"Ship the trusted root public key and minimum manifest epoch with your add-on. For the production pilot, use the "
                <a href="https://github.com/rizquuula/Koentji/blob/main/docs/auth-v3-production-trust.json">"public trust bundle in the Koentji repository"</a>
                ". Generate separate P-256 signing and encryption key pairs once per installation. Use protected persistent storage for both private keys."</p>
            <p><a href="/quickstart?version=v3&view=dto">"Browse request and response fields or copy the TypeScript interfaces"</a></p>
            <h3>"From first sign-in to renewal"</h3>
            <ol class="guide-flow">
                <li>
                    <h3><code>"GET /v3/keys"</code></h3>
                    <p>"Verify the manifest signature against the pinned root, then check validity and epoch. The manifest product must match your add-on ID or be "<code>"*"</code>" for all add-ons. Reject an epoch lower than the highest one already accepted. Cache the verified manifest and persist the highest epoch."</p>
                    <p>"Refresh before "<code>"exp"</code>" and when a new server key ID appears. The deployment profile uses a 23-hour manifest lifetime from issuance. Downloading it again does not restart the clock."</p>
                </li>
                <li>
                    <h3><code>"POST /v3/challenge"</code></h3>
                    <p>"Request a fresh challenge for each operation. Verify the signature, operation, nonce and expiry before sending credentials. On every signed challenge and result, both product and audience must match your exact add-on ID. A challenge lasts at most 60 seconds."</p>
                    <div class="guide-sample">
                        <div class="guide-bar">"Activation challenge"<code>"application/json"</code></div>
                        <pre tabindex="0" aria-label="Activation challenge request"><code>{CHALLENGE}</code></pre>
                    </div>
                </li>
                <li>
                    <h3><code>"POST /v3/activate"</code></h3>
                    <p>"Include "<code>"license_key"</code>", "<code>"signing_jwk"</code>", and "<code>"encryption_jwk"</code>
                        " with the challenge and request identifiers. Add "<code>"legacy_device"</code>" if the credential matches multiple devices. Use only public keys in the payload."</p>
                    <p>"Sign the payload as a compact JWS and encrypt it as a compact JWE. Send the envelope as "<code>"application/jose"</code>"."</p>
                    <p>"Decrypt and verify the enrollment response and match it to the request. Save the installation ID and enforce the first lease. Keep credentials, private keys and tokens out of logs."</p>
                </li>
                <li>
                    <h3><code>"POST /v3/auth"</code></h3>
                    <p>"Renew with a fresh "<code>"auth"</code>" challenge and the installation ID. Sign with the registered key and encrypt as above. Omit the original credential, device ID, and public keys."</p>
                    <details>
                        <summary>"Renewal payload before signing and encryption"</summary>
                        <pre tabindex="0" aria-label="Renewal claims"><code>{RENEWAL}</code></pre>
                    </details>
                    <p>"Verify the signed, encrypted lease and request identifiers before accepting it. A lease expires after at most five minutes or at license expiry, whichever comes first."</p>
                </li>
            </ol>
        </section>
        <section>
            <h2>"Handle interruptions"</h2>
            <dl>
                <dt>"Restart"</dt>
                <dd>"Reuse the saved installation ID and key pairs. Refresh the manifest if needed and obtain a fresh verified lease before enabling licensed features."</dd>
                <dt>"Expired manifest"</dt>
                <dd>"Fetch and verify a replacement before sending credentials. If none is valid, pause authentication and retry later. The customer’s API key has its own expiry."</dd>
                <dt>"Retry"</dt>
                <dd>"Retry the exact signed request bytes within ten minutes to replay the stored result. Its original expiry still applies."</dd>
                <dt>"Recover"</dt>
                <dd>"Use a fresh "<code>"recover"</code>" challenge and send the original credential and registered public keys to "<code>"/v3/activate"</code>
                    ". The receipt restores the same installation ID. Call "<code>"/v3/auth"</code>" for a new lease."</dd>
                <dt>"401 Unauthorized"</dt>
                <dd>"Only a verified, signed and encrypted denial establishes a license decision. Generic JSON errors can also return 401."</dd>
                <dt>"409 Conflict"</dt>
                <dd>"If the installation is already enrolled, recover its ID or renew directly. For a stale challenge, get a new challenge and request ID."</dd>
                <dt>"429 Too Many Requests"</dt>
                <dd>"The service is throttling requests or the license has less than one unit available. Back off and retry. Quota refills after the configured interval since the last successful use."</dd>
                <dt>"503 Unavailable"</dt>
                <dd>"Retry with increasing delays and jitter. Never extend a lease locally. Ask the customer to try again when the service is available."</dd>
            </dl>
            <p>"Eligible licenses keep v1 and v2 access after enrollment. Choose the protocol explicitly. Never fall back automatically after a v3 failure."</p>
        </section>
    }
}
