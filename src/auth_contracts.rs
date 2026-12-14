//! Authentication models shared by the offline reference and the OpenAPI document.
//! These describe the public contract. HTTP parsing and validation stay in the handlers.
use serde_json::{json, Value};

#[path = "v3_contracts.rs"]
mod v3;

pub fn schemas(is_v3: bool) -> Value {
    if is_v3 {
        return v3::schemas();
    }
    let nullable = json!(["string", "null"]);
    json!({
        "AuthRequest": {
            "type": "object", "description": "JSON request body for both legacy authentication routes.",
            "required": ["auth_key", "auth_device"],
            "properties": {
                "auth_key": {"type":"string", "minLength":1, "maxLength":255, "example":"klab_example",
                    "description":"Issued credential, 1–255 UTF-8 bytes. Whitespace is significant."},
                "auth_device": {"type":"string", "minLength":1, "maxLength":255, "example":"device-01",
                    "description":"Device identifier, 1–255 UTF-8 bytes. Must match the key binding once claimed."},
                "rate_limit_usage": {"type":"number", "format":"double", "default":1.0, "example":0.5,
                    "description":"Units charged on success. Fractions are allowed. Omitted or nonpositive values count as 1."}
            }
        },
        "AuthResponse": {
            "type":"object", "description":"HTTP 200. The key and device passed validation.",
            "required":["status","data"],
            "properties":{
                "status":{"type":"string","enum":["success"],"description":"Always success for HTTP 200."},
                "data":{"$ref":"#/components/schemas/AuthResponseData"}
            }
        },
        "AuthResponseData": {
            "type":"object", "description":"The data object in a successful response. All fields are present, including null values.",
            "required":["key","device","subscription","username","email","valid_until","rate_limit_remaining"],
            "properties":{
                "key":{"type":"string","description":"The original credential. Treat it as sensitive."},
                "device":{"type":"string","description":"Device ID associated with the key."},
                "subscription":{"type":nullable,"description":"Subscription label, or null when unassigned."},
                "username":{"type":nullable,"description":"Account username, or null when unset."},
                "email":{"type":nullable,"description":"Account email, or null when unset."},
                "valid_until":{"type":nullable,"format":"date-time","description":"RFC 3339 expiration timestamp, or null for no expiry."},
                "rate_limit_remaining":{"type":"integer","format":"int32","description":"Remaining units after this charge, rounded up."}
            }
        },
        "AuthError": {
            "type":"object","description":"HTTP 401 for key or device denial, or 429 for insufficient quota.",
            "required":["error","message"],
            "properties":{
                "error":{"$ref":"#/components/schemas/AuthErrorMessages"},
                "message":{"type":"string","description":"English fallback identical to error.en."}
            }
        },
        "AuthErrorMessages": {
            "type":"object","description":"Localized denial messages for HTTP 401 and 429.",
            "required":["en","id"],
            "properties":{
                "en":{"type":"string","description":"English denial message."},
                "id":{"type":"string","description":"Indonesian denial message."}
            }
        },
        "AuthServerError": {
            "type":"object","description":"HTTP 500. A backend failure prevented validation.",
            "required":["error","message"],
            "properties":{
                "error":{"$ref":"#/components/schemas/AuthServerMessage"},
                "message":{"type":"string","enum":["Internal server error."],"description":"English fallback identical to error.en."}
            }
        },
        "AuthServerMessage": {
            "type":"object","description":"Server failures include only the English message.",
            "required":["en"],"additionalProperties":false,
            "properties":{"en":{"type":"string","enum":["Internal server error."],"description":"Generic internal error."}}
        }
    })
}

#[cfg(feature = "ssr")]
pub struct AuthModels;

#[cfg(feature = "ssr")]
impl utoipa::Modify for AuthModels {
    fn modify(&self, api: &mut utoipa::openapi::OpenApi) {
        use utoipa::openapi::{RefOr, Schema};
        let models = &mut api.components.get_or_insert_default().schemas;
        for contracts in [schemas(false), schemas(true)] {
            let definitions: std::collections::BTreeMap<String, RefOr<Schema>> =
                serde_json::from_value(contracts).expect("valid authentication schemas");
            models.extend(definitions);
        }
    }
}

#[cfg(all(test, feature = "ssr"))]
mod tests {
    use super::*;
    use crate::interface::http::auth_endpoint::{AuthRequest, AuthResponse, AuthResponseData};
    use utoipa::PartialSchema;

    #[test]
    fn legacy_fields_match_the_http_dtos() {
        let models = schemas(false);
        for (name, schema) in [
            ("AuthRequest", AuthRequest::schema()),
            ("AuthResponse", AuthResponse::schema()),
            ("AuthResponseData", AuthResponseData::schema()),
        ] {
            let derived = serde_json::to_value(schema).unwrap();
            let properties = derived["properties"].as_object().unwrap();
            let documented = &models[name];
            assert_eq!(
                properties.len(),
                documented["properties"].as_object().unwrap().len()
            );
            for (key, field) in properties {
                let expected = &documented["properties"][key];
                assert_eq!(field["type"], expected["type"], "{name}.{key}");
                assert_eq!(field["$ref"], expected["$ref"], "{name}.{key}");
                // Serde serializes all response fields, even when an Option is None.
                let required = name != "AuthRequest"
                    || derived["required"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|k| k == key);
                assert_eq!(
                    required,
                    documented["required"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|k| k == key)
                );
            }
        }
    }
}
