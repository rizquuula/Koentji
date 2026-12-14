//! The Quickstart renders the same models that the server exposes under OpenAPI components.
use crate::{auth_contracts, ui::keys::CopyButton};
use leptos::prelude::*;
use serde_json::Value;
use std::fmt::Write;

type Group = (&'static str, &'static str, &'static [&'static str]);

const LEGACY: &[Group] = &[
    ("Request", "Send application/json. Malformed bodies and oversized requests may return plain text with HTTP 400 or 413.", &["AuthRequest"]),
    ("Success", "HTTP 200 · application/json", &["AuthResponse", "AuthResponseData"]),
    ("Errors", "HTTP 401, 429 or 500 · application/json", &["AuthError", "AuthErrorMessages", "AuthServerError", "AuthServerMessage"]),
];

const V3: &[Group] = &[
    ("Keys", "GET /v3/keys · No request body. HTTP 200 returns a root-signed manifest as a compact JWS.", &["V3Manifest", "V3ManifestKey", "V3PublicJwk"]),
    ("Challenge", "POST /v3/challenge · Send JSON. HTTP 200 returns a compact JWS valid for up to 60 seconds.", &["ChallengeInput", "V3Challenge"]),
    ("Activate", "POST /v3/activate · Use an activate challenge. HTTP 200 includes the first lease in the enrollment.", &["V3Activate", "V3PublicJwk", "V3Enrollment", "V3Lease"]),
    ("Recover", "POST /v3/activate · Use a recover challenge. HTTP 200 restores the installation ID. Request a new lease separately.", &["V3Recover", "V3PublicJwk", "V3Recovery"]),
    ("Renew", "POST /v3/auth · Use an auth challenge. HTTP 200 returns a lease valid for up to five minutes, capped by license expiry.", &["V3Auth", "V3Lease"]),
    ("Errors", "Only a verified JOSE denial on HTTP 401 carries a license decision. Generic failures use JSON for 400, 401, 409, 415, 429 and 503. Oversized requests can return plain text with HTTP 413.", &["V3Denial", "V3ErrorResponse"]),
    ("JOSE", "Use application/jose for compact tokens. Activation, recovery, and renewal wrap a signed JWS inside a JWE in both directions. Each layer is limited to 32 KiB.", &["V3JwsHeader", "V3JweHeader", "V3PublicJwk"]),
];

// OpenAPI distinguishes a missing property from a required property whose value may be null.
fn required(model: &Value, name: &str) -> bool {
    model["required"]
        .as_array()
        .is_some_and(|fields| fields.iter().any(|key| key == name))
}

fn field_type(field: &Value, ts: bool) -> String {
    if let Some(reference) = field["$ref"].as_str() {
        return reference.rsplit('/').next().unwrap().to_owned();
    }
    if let Some(values) = field["enum"].as_array() {
        return values
            .iter()
            .map(Value::to_string)
            .collect::<Vec<_>>()
            .join(" | ");
    }
    if field["type"] == "array" {
        return format!("{}[]", field_type(&field["items"], ts));
    }
    let kind = |value: &Value| match value.as_str().expect("field type") {
        "integer" if ts => "number".to_owned(),
        name => name.to_owned(),
    };
    match field["type"].as_array() {
        Some(kinds) => kinds.iter().map(kind).collect::<Vec<_>>().join(" | "),
        None => kind(&field["type"]),
    }
}

fn constraints(field: &Value) -> String {
    let mut parts = Vec::new();
    for (attribute, label) in [
        ("format", "Format"),
        ("minimum", "Minimum"),
        ("minItems", "Min items"),
        ("maxItems", "Max items"),
        ("minLength", "Min length"),
        ("maxLength", "Max length"),
        ("pattern", "Pattern"),
        ("default", "Default"),
    ] {
        if let Some(value) = field.get(attribute) {
            let value = value
                .as_str()
                .map(str::to_owned)
                .unwrap_or_else(|| value.to_string());
            parts.push(format!("{label} {value}"));
        }
    }
    parts.join(" · ")
}

fn typescript(models: &Value) -> String {
    let mut out = String::new();
    for (name, model) in models.as_object().unwrap() {
        writeln!(out, "/** {} */", model["description"].as_str().unwrap()).unwrap();
        writeln!(out, "export interface {name} {{").unwrap();
        for (key, field) in model["properties"].as_object().unwrap() {
            let optional = if required(model, key) { "" } else { "?" };
            writeln!(out, "  {key}{optional}: {};", field_type(field, true)).unwrap();
        }
        out.push_str("}\n\n");
    }
    out
}

fn model_view(name: &'static str, models: &Value) -> impl IntoView + use<> {
    let model = &models[name];
    let fields = model["properties"].as_object().unwrap();
    let rows = fields.iter().map(|(key, field)| {
        let mandatory = required(model, key);
        let rules = constraints(field);
        let description = field["description"].as_str().unwrap_or_else(|| {
            let nested = field_type(field, false);
            models[&nested]["description"].as_str().unwrap_or_default()
        });
        view! {
            <div>
                <dt>
                    <code>{key.clone()}</code>
                    <span class:optional=!mandatory>{if mandatory { "Required" } else { "Optional" }}</span>
                </dt>
                <dd>
                    <code>{field_type(field, false)}</code>
                    <span>{description.to_owned()}</span>
                    {(!rules.is_empty()).then(|| view! { <small>{rules}</small> })}
                </dd>
            </div>
        }
    }).collect_view();
    view! {
        <article class="dto-model">
            <h3><code>{name}</code><small>{if fields.len() == 1 { "1 field".to_owned() } else { format!("{} fields", fields.len()) }}</small></h3>
            <p>{model["description"].as_str().unwrap().to_owned()}</p>
            <dl>{rows}</dl>
        </article>
    }
}

#[component]
pub(super) fn DtoReference(version: &'static str) -> impl IntoView {
    let v3 = version == "v3";
    let groups = if v3 { V3 } else { LEGACY };
    let models = auth_contracts::schemas(v3);
    let ts = typescript(&models);
    let selected = RwSignal::new(0usize);
    let title = if v3 {
        "V3 payloads".to_owned()
    } else {
        format!("POST /{version}/auth")
    };
    view! {
        <section class="dto-reference">
            <div class="dto-heading">
                <h2>{title}</h2>
                <CopyButton text=ts.clone() label="Copy all TypeScript DTOs" visible_label="Copy TypeScript"/>
            </div>
            <p>{if v3 {
                "Trial only. Production returns 503 while disabled. These are decoded fields. Sign and encrypt activation, recovery, and renewal requests before sending them."
            } else {
                "V1 and v2 share these DTOs. Required fields are always present, even when their type allows null."
            }}</p>
            <details class="dto-types">
                <summary>{format!("View all {} TypeScript interfaces", models.as_object().unwrap().len())}</summary>
                <pre tabindex="0" aria-label="TypeScript definitions"><code>{ts}</code></pre>
            </details>
            <div class="dto-filters" role="group" aria-label="DTO group">
                {groups.iter().enumerate().map(|(index, (label, _, _))| view! {
                    <button type="button" aria-pressed=move || (selected.get() == index).to_string()
                        on:click=move |_| selected.set(index)>{*label}</button>
                }).collect_view()}
            </div>
            {move || {
                let (_, note, names) = groups[selected.get()];
                view! {
                    <p class="dto-note" aria-live="polite">{note}</p>
                    {names.iter().map(|name| model_view(name, &models)).collect_view()}
                }
            }}
        </section>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_dtos_are_reachable_and_resolve_nested_types() {
        for (v3, groups) in [(true, V3), (false, LEGACY)] {
            let models = auth_contracts::schemas(v3);
            let schemas = models.as_object().unwrap();
            for (_, _, names) in groups {
                for name in *names {
                    assert!(schemas.contains_key(*name), "Unknown DTO {name}");
                }
            }
            for (name, model) in schemas {
                assert!(
                    groups.iter().any(|g| g.2.contains(&name.as_str())),
                    "Hidden DTO {name}"
                );
                let fields = model["properties"].as_object().unwrap();
                for key in model["required"].as_array().unwrap() {
                    assert!(fields.contains_key(key.as_str().unwrap()));
                }
                for field in fields.values() {
                    for item in [field, &field["items"]] {
                        if item["$ref"].is_string() {
                            assert!(schemas.contains_key(&field_type(item, false)));
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn typescript_preserves_optional_nullable_and_nested_fields() {
        let legacy = typescript(&auth_contracts::schemas(false));
        assert!(legacy.contains("rate_limit_usage?: number;"));
        assert!(legacy.contains("valid_until: string | null;"));
        assert!(legacy.contains("data: AuthResponseData;"));
        let v3 = typescript(&auth_contracts::schemas(true));
        assert!(v3.contains("lease: V3Lease;"));
        assert!(v3.contains("signing_keys: V3ManifestKey[];"));
        assert!(v3.contains("features: string[];"));
    }
}
