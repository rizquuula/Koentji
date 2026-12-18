//! Actix handler for `POST /v1/auth`.
//!
//! A thin adapter — parses the request, converts the strings into
//! domain value objects, calls `AuthenticateApiKey`, then renders the
//! `AuthOutcome` back into the legacy envelope using
//! `interface::http::i18n`.
//!
//! The request/response DTOs are `utoipa::ToSchema` so the existing
//! Swagger page keeps working. They live here now instead of
//! `src/main.rs`, where they lived before the extraction.
//!
//! The wire envelope is frozen: `rate_limit_remaining` stays an integer
//! (ceil shim). The *request* field, however, is `f64` so callers may
//! consume fractional units — existing integer clients are unaffected
//! because JSON `1` deserialises straight into `1.0`. Every request also
//! emits an `AuthEvent` to the `AuthEventSink` for ClickHouse analytics
//! (fire-and-forget; drops on buffer full, never blocks the caller).

use std::sync::Arc;

use actix_web::http::StatusCode;
use actix_web::{web, HttpMessage, HttpRequest, HttpResponse};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use tracing::Instrument;
use utoipa::ToSchema;

use crate::application::{AuthOutcome, AuthenticateApiKey};
use crate::domain::authentication::{
    AuthEvent, AuthEventDecision, AuthEventSink, AuthKey, AuthVersion, DenialReason, DeviceId,
    RateLimitUsage,
};
use crate::infrastructure::telemetry::RequestId;
use crate::interface::http::i18n::{status_code, DenialEnvelope};

#[derive(ToSchema, Deserialize)]
pub struct AuthRequest {
    /// The API key to authenticate
    pub auth_key: String,
    /// The device ID associated with the key
    pub auth_device: String,
    /// Number of rate limit units to consume (default: 1.0, fractional allowed)
    #[serde(default = "default_rate_limit_usage")]
    #[schema(default = 1.0, example = 1.0)]
    pub rate_limit_usage: f64,
}

fn default_rate_limit_usage() -> f64 {
    1.0
}

#[derive(ToSchema, Serialize)]
pub struct AuthResponse {
    pub status: String,
    pub data: AuthResponseData,
}

#[derive(ToSchema, Serialize)]
pub struct AuthResponseData {
    pub key: String,
    pub device: String,
    pub subscription: Option<String>,
    pub username: Option<String>,
    pub email: Option<String>,
    pub valid_until: Option<String>,
    pub rate_limit_remaining: i32,
}

#[derive(ToSchema, Serialize)]
pub struct AuthError {
    pub error: serde_json::Value,
    pub message: String,
}

#[utoipa::path(
    post,
    path = "/v1/auth",
    tag = "Authentication",
    summary = "Authenticate an API key and device ID",
    request_body = AuthRequest,
    responses(
        (status = 200, description = "Authentication successful", body = AuthResponse),
        (status = 400, description = "Invalid JSON request or content type", body = String, content_type = "text/plain"),
        (status = 401, description = "Key invalid, device mismatch, key revoked or expired, or free trial ended", body = AuthError),
        (status = 413, description = "JSON request body too large", body = String, content_type = "text/plain"),
        (status = 429, description = "Business quota exceeded", body = AuthError),
        (status = 500, description = "Internal server error", body = ref("#/components/schemas/AuthServerError")),
    )
)]
#[actix_web::post("/v1/auth")]
pub async fn auth_endpoint(
    req: HttpRequest,
    body: web::Json<AuthRequest>,
    handler: web::Data<Arc<AuthenticateApiKey>>,
    sink: web::Data<dyn AuthEventSink>,
) -> HttpResponse {
    run_auth_request(req, body, handler, sink, AuthVersion::V1).await
}

/// Compatibility alias for clients that still use the v2 route.
#[utoipa::path(
    post,
    path = "/v2/auth",
    tag = "Authentication",
    summary = "Compatibility alias for POST /v1/auth",
    request_body = AuthRequest,
    responses(
        (status = 200, description = "Authentication successful", body = AuthResponse),
        (status = 400, description = "Invalid JSON request or content type", body = String, content_type = "text/plain"),
        (status = 401, description = "Key invalid, device mismatch, key revoked or expired, or free trial ended", body = AuthError),
        (status = 413, description = "JSON request body too large", body = String, content_type = "text/plain"),
        (status = 429, description = "Business quota exceeded", body = AuthError),
        (status = 500, description = "Internal server error", body = ref("#/components/schemas/AuthServerError")),
    )
)]
#[actix_web::post("/v2/auth")]
pub async fn auth_endpoint_v2(
    req: HttpRequest,
    body: web::Json<AuthRequest>,
    handler: web::Data<Arc<AuthenticateApiKey>>,
    sink: web::Data<dyn AuthEventSink>,
) -> HttpResponse {
    run_auth_request(req, body, handler, sink, AuthVersion::V2).await
}

async fn run_auth_request(
    req: HttpRequest,
    body: web::Json<AuthRequest>,
    handler: web::Data<Arc<AuthenticateApiKey>>,
    sink: web::Data<dyn AuthEventSink>,
    version: AuthVersion,
) -> HttpResponse {
    // Pull the request id the middleware stashed in extensions and open a
    // span for the whole use case. Every log line emitted while this future
    // is polled — including the `log::error!`/`tracing::error!` calls down in
    // the application layer — inherits `request_id`, so a failed `/v1/auth`
    // in the access log joins straight to its cause.
    let request_id = req
        .extensions()
        .get::<RequestId>()
        .map(|r| r.as_str().to_owned())
        .unwrap_or_else(|| "-".to_string());
    let span = tracing::info_span!("auth", request_id = %request_id);
    run_auth(body, handler, sink, version)
        .instrument(span)
        .await
}

async fn run_auth(
    body: web::Json<AuthRequest>,
    handler: web::Data<Arc<AuthenticateApiKey>>,
    sink: web::Data<dyn AuthEventSink>,
    version: AuthVersion,
) -> HttpResponse {
    tracing::debug!("auth request received");

    let start = std::time::Instant::now();
    let now = Utc::now();

    // Coerce raw request usage to a finite positive `f64`. NaN, infinite,
    // zero, and negative values collapse to `1.0`. Several client SDKs
    // (Kotlin/Java/Swift/Go) serialise unset numeric fields as `0`; the
    // domain treats `usage == 0` as a no-op consume, which silently stops
    // decrementing the ledger while still stamping
    // `rate_limit_updated_at`. Normalising at the edge keeps the domain's
    // zero-is-a-no-op invariant intact without exposing the footgun on
    // the public envelope.
    let usage_f = coerce_usage(body.rate_limit_usage);

    let key = match AuthKey::parse(body.auth_key.clone()) {
        Ok(k) => k,
        Err(_) => {
            tracing::warn!(reason = "malformed_key", "auth denied before lookup");
            emit_denied(
                sink.get_ref(),
                now,
                0,
                usage_f,
                Some("UnknownKey"),
                elapsed_us(start),
            );
            return unknown_key_response();
        }
    };
    let device = match DeviceId::parse(body.auth_device.clone()) {
        Ok(d) => d,
        Err(_) => {
            tracing::warn!(reason = "malformed_device", "auth denied before lookup");
            emit_denied(
                sink.get_ref(),
                now,
                0,
                usage_f,
                Some("UnknownKey"),
                elapsed_us(start),
            );
            return unknown_key_response();
        }
    };

    let usage = RateLimitUsage::new(usage_f).expect("coerced to a finite positive value");

    let outcome = handler
        .execute_for_version(key, device, usage, now, Some(version))
        .await;
    match outcome {
        AuthOutcome::Success { key, remaining } => {
            tracing::info!(
                auth_key_id = key.id.value(),
                remaining = remaining.value(),
                "auth success"
            );
            sink.record(AuthEvent {
                occurred_at: now,
                auth_key_id: key.id.value() as i64,
                usage: usage_f,
                remaining_after: remaining.value(),
                decision: AuthEventDecision::Allowed,
                denial_reason: None,
                latency_us: elapsed_us(start),
            });
            HttpResponse::Ok().json(AuthResponse {
                status: "success".into(),
                data: AuthResponseData {
                    key: key.key.as_str().to_string(),
                    device: key.device_id.as_str().to_string(),
                    subscription: key.subscription.as_ref().map(|s| s.as_str().to_string()),
                    username: key.username.clone(),
                    email: key.email.clone(),
                    valid_until: key.expired_at.map(|d| d.to_rfc3339()),
                    // v1 envelope: `rate_limit_remaining` is integer JSON.
                    // Ceil shim — fractional remainders should not round
                    // down to 0 and signal "exhausted" while quota remains.
                    rate_limit_remaining: remaining.value().ceil() as i32,
                },
            })
        }
        AuthOutcome::Denied { reason } => {
            let env = DenialEnvelope::from_reason(&reason);
            let status = StatusCode::from_u16(status_code(&reason))
                .unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
            tracing::info!(
                reason = reason_str(&reason),
                status = status.as_u16(),
                "auth denied"
            );
            emit_denied(
                sink.get_ref(),
                now,
                0,
                usage_f,
                Some(reason_str(&reason)),
                elapsed_us(start),
            );
            HttpResponse::build(status).json(serde_json::json!({
                "error": { "en": env.en, "id": env.id },
                "message": env.en,
            }))
        }
        AuthOutcome::BackendError => {
            emit_denied(
                sink.get_ref(),
                now,
                0,
                usage_f,
                Some("BackendError"),
                elapsed_us(start),
            );
            internal_error_response()
        }
    }
}

/// Coerce raw request usage to a finite positive `f64`.
///
/// NaN, infinite, zero, and negative values collapse to `1.0`. Clients
/// shipping `0`, `-1`, or `NaN` for an unset field would otherwise
/// silently no-op the consume or get rejected by `RateLimitUsage::new`.
fn coerce_usage(raw: f64) -> f64 {
    if raw.is_nan() || raw.is_infinite() || raw <= 0.0 {
        1.0
    } else {
        raw
    }
}

fn elapsed_us(start: std::time::Instant) -> u32 {
    let micros = start.elapsed().as_micros();
    if micros > u32::MAX as u128 {
        u32::MAX
    } else {
        micros as u32
    }
}

fn emit_denied(
    sink: &dyn AuthEventSink,
    now: chrono::DateTime<Utc>,
    auth_key_id: i64,
    usage: f64,
    denial_reason: Option<&'static str>,
    latency_us: u32,
) {
    sink.record(AuthEvent {
        occurred_at: now,
        auth_key_id,
        usage,
        remaining_after: 0.0,
        decision: AuthEventDecision::Denied,
        denial_reason,
        latency_us,
    });
}

fn reason_str(reason: &DenialReason) -> &'static str {
    match reason {
        DenialReason::UnknownKey => "UnknownKey",
        DenialReason::Revoked { .. } => "Revoked",
        DenialReason::Expired { .. } => "Expired",
        DenialReason::FreeTrialEnded { .. } => "FreeTrialEnded",
        DenialReason::RateLimitExceeded => "RateLimitExceeded",
    }
}

fn unknown_key_response() -> HttpResponse {
    let env = DenialEnvelope::from_reason(&DenialReason::UnknownKey);
    HttpResponse::build(StatusCode::UNAUTHORIZED).json(serde_json::json!({
        "error": { "en": env.en, "id": env.id },
        "message": env.en,
    }))
}

fn internal_error_response() -> HttpResponse {
    HttpResponse::InternalServerError().json(serde_json::json!({
        "error": { "en": "Internal server error." },
        "message": "Internal server error."
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn coerce_usage_collapses_non_positive_and_non_finite_to_one() {
        assert_eq!(coerce_usage(f64::NAN), 1.0);
        assert_eq!(coerce_usage(f64::INFINITY), 1.0);
        assert_eq!(coerce_usage(f64::NEG_INFINITY), 1.0);
        assert_eq!(coerce_usage(0.0), 1.0);
        assert_eq!(coerce_usage(-0.0), 1.0);
        assert_eq!(coerce_usage(-1.0), 1.0);
        assert_eq!(coerce_usage(-0.5), 1.0);
    }

    #[test]
    fn coerce_usage_passes_through_finite_positive() {
        assert_eq!(coerce_usage(1.0), 1.0);
        assert_eq!(coerce_usage(0.5), 0.5);
        assert_eq!(coerce_usage(2.75), 2.75);
        assert_eq!(coerce_usage(f64::MIN_POSITIVE), f64::MIN_POSITIVE);
        assert_eq!(coerce_usage(f64::MAX), f64::MAX);
    }

    #[test]
    fn reason_str_maps_every_variant() {
        assert_eq!(reason_str(&DenialReason::UnknownKey), "UnknownKey");
        let at = Utc.with_ymd_and_hms(2026, 1, 1, 0, 0, 0).unwrap();
        assert_eq!(reason_str(&DenialReason::Revoked { at }), "Revoked");
        assert_eq!(reason_str(&DenialReason::Expired { at }), "Expired");
        assert_eq!(
            reason_str(&DenialReason::FreeTrialEnded { at }),
            "FreeTrialEnded"
        );
        assert_eq!(
            reason_str(&DenialReason::RateLimitExceeded),
            "RateLimitExceeded"
        );
    }
}
