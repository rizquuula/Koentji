//! Real middleware checks for the patched encrypted admin-cookie adapter.
#![cfg(feature = "ssr")]

use actix_web::{
    http::{header, StatusCode},
    test, web, App, HttpResponse,
};
use base64::{engine::general_purpose::STANDARD, Engine};
use cookie::{Cookie, CookieJar, Key, SameSite};
use koentji::admin_session::{
    AdminSessionMiddleware, Session, SessionError, COOKIE_NAME, MAX_COOKIE_BYTES,
};
use serde::{Serialize, Serializer};
use serde_json::{json, Value};

fn key() -> Key {
    // Public test material, also used by the isolated cookie-0.16 fixture.
    Key::from(&[66u8; 64])
}

async fn login(session: Session) -> Result<HttpResponse, SessionError> {
    session.insert("username", "admin")?;
    session.insert("count", 7_u32)?;
    Ok(HttpResponse::Ok().finish())
}

async fn who(session: Session) -> Result<HttpResponse, SessionError> {
    Ok(HttpResponse::Ok().json(json!({
        "username": session.get::<String>("username")?,
        "count": session.get::<u32>("count")?,
    })))
}

async fn logout(session: Session) -> HttpResponse {
    session.purge();
    HttpResponse::Ok().finish()
}

fn routes(config: &mut web::ServiceConfig) {
    config
        .route("/login", web::post().to(login))
        .route("/who", web::get().to(who))
        .route("/logout", web::post().to(logout));
}

fn pair(header: &header::HeaderValue) -> String {
    header
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_string()
}

fn private_cookie(payload: &str) -> String {
    let mut jar = CookieJar::new();
    jar.private_mut(&key())
        .add(Cookie::new(COOKIE_NAME, payload.to_owned()));
    jar.delta().next().unwrap().encoded().to_string()
}

#[actix_web::test]
async fn writes_round_trip_and_reads_do_not_refresh_the_browser_lifetime() {
    let app = test::init_service(
        App::new()
            .wrap(AdminSessionMiddleware::new(key(), true))
            .configure(routes),
    )
    .await;
    let response =
        test::call_service(&app, test::TestRequest::post().uri("/login").to_request()).await;
    assert_eq!(response.status(), StatusCode::OK);
    let header = response.headers().get(header::SET_COOKIE).unwrap();
    assert!(header.as_bytes().len() <= MAX_COOKIE_BYTES);
    let cookie = Cookie::parse_encoded(header.to_str().unwrap()).unwrap();
    assert_eq!(cookie.name(), COOKIE_NAME);
    assert_eq!(cookie.path(), Some("/"));
    assert_eq!(cookie.secure(), Some(true));
    assert_eq!(cookie.http_only(), Some(true));
    assert_eq!(cookie.same_site(), Some(SameSite::Lax));
    assert_eq!(cookie.max_age().unwrap().whole_seconds(), 86_400);
    assert!(cookie.domain().is_none());
    let first_pair = pair(header);
    let first_ciphertext = STANDARD.decode(cookie.value()).unwrap();

    let response = test::call_service(
        &app,
        test::TestRequest::get()
            .uri("/who")
            .insert_header((header::COOKIE, first_pair.clone()))
            .to_request(),
    )
    .await;
    assert!(response.headers().get(header::SET_COOKIE).is_none());
    let body: Value = test::read_body_json(response).await;
    assert_eq!(body, json!({"username":"admin", "count":7}));

    // A state write refreshes Max-Age, even when values do not change.
    let response = test::call_service(
        &app,
        test::TestRequest::post()
            .uri("/login")
            .insert_header((header::COOKIE, first_pair.clone()))
            .to_request(),
    )
    .await;
    let header = response.headers().get(header::SET_COOKIE).unwrap();
    let second_pair = pair(header);
    let cookie = Cookie::parse_encoded(header.to_str().unwrap()).unwrap();
    let second_ciphertext = STANDARD.decode(cookie.value()).unwrap();
    assert_eq!(cookie.max_age().unwrap().whole_seconds(), 86_400);
    assert_ne!(first_pair, second_pair);
    assert_ne!(
        &first_ciphertext[..12],
        &second_ciphertext[..12],
        "the library must generate a fresh encryption nonce for each write"
    );
}

#[actix_web::test]
async fn logout_removes_the_cookie_with_the_same_scope_and_security_flags() {
    let app = test::init_service(
        App::new()
            .wrap(AdminSessionMiddleware::new(key(), true))
            .configure(routes),
    )
    .await;
    let response =
        test::call_service(&app, test::TestRequest::post().uri("/login").to_request()).await;
    let session_cookie = pair(response.headers().get(header::SET_COOKIE).unwrap());
    let response = test::call_service(
        &app,
        test::TestRequest::post()
            .uri("/logout")
            .insert_header((header::COOKIE, session_cookie))
            .to_request(),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let cookie = Cookie::parse(
        response
            .headers()
            .get(header::SET_COOKIE)
            .unwrap()
            .to_str()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(cookie.value(), "");
    assert_eq!(cookie.path(), Some("/"));
    assert_eq!(cookie.secure(), Some(true));
    assert_eq!(cookie.http_only(), Some(true));
    assert_eq!(cookie.same_site(), Some(SameSite::Lax));
    assert_eq!(cookie.max_age().unwrap().whole_seconds(), 0);
    assert!(cookie.expires_datetime().unwrap() < cookie::time::OffsetDateTime::now_utc());

    let response =
        test::call_service(&app, test::TestRequest::get().uri("/who").to_request()).await;
    assert!(response.headers().get(header::SET_COOKIE).is_none());
    let body: Value = test::read_body_json(response).await;
    assert_eq!(body["username"], Value::Null);
}

#[actix_web::test]
async fn invalid_unknown_duplicate_and_oversized_cookies_cannot_authenticate() {
    let app = test::init_service(
        App::new()
            .wrap(AdminSessionMiddleware::new(key(), false))
            .configure(routes),
    )
    .await;
    let valid = private_cookie(r#"{"username":"\"admin\""}"#);
    let cookie = Cookie::parse_encoded(valid.clone()).unwrap();
    let mut ciphertext = STANDARD.decode(cookie.value()).unwrap();
    ciphertext[20] ^= 1;
    let tampered = Cookie::new(COOKIE_NAME, STANDARD.encode(ciphertext))
        .encoded()
        .to_string();
    let oversized = private_cookie(
        &json!({"username":serde_json::to_string(&"x".repeat(3100)).unwrap()}).to_string(),
    );
    assert!(oversized.len() > MAX_COOKIE_BYTES);
    let candidates = [
        "unrelated=one".to_owned(),
        format!("{COOKIE_NAME}=not-an-encrypted-cookie"),
        tampered,
        format!("{valid}; {valid}"),
        private_cookie(r#"{"username":7}"#),
        oversized,
    ];
    for candidate in candidates {
        let response = test::call_service(
            &app,
            test::TestRequest::get()
                .uri("/who")
                .insert_header((header::COOKIE, candidate))
                .to_request(),
        )
        .await;
        assert_eq!(response.status(), StatusCode::OK);
        assert!(response.headers().get(header::SET_COOKIE).is_none());
        let body: Value = test::read_body_json(response).await;
        assert_eq!(body["username"], Value::Null);
    }
}

#[actix_web::test]
async fn dev_cookies_keep_http_only_same_site_and_expiry_without_secure() {
    let app = test::init_service(
        App::new()
            .wrap(AdminSessionMiddleware::new(key(), false))
            .configure(routes),
    )
    .await;
    let response =
        test::call_service(&app, test::TestRequest::post().uri("/login").to_request()).await;
    let header = response.headers().get(header::SET_COOKIE).unwrap();
    let cookie = Cookie::parse_encoded(header.to_str().unwrap()).unwrap();
    assert_ne!(cookie.secure(), Some(true));
    assert_eq!(cookie.http_only(), Some(true));
    assert_eq!(cookie.same_site(), Some(SameSite::Lax));
    assert_eq!(cookie.max_age().unwrap().whole_seconds(), 86_400);
}

struct BrokenSerialization;

impl Serialize for BrokenSerialization {
    fn serialize<S>(&self, _: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        Err(serde::ser::Error::custom("synthetic serialization failure"))
    }
}

#[actix_web::test]
async fn serialization_and_final_cookie_size_failures_cannot_report_login_success() {
    let app = test::init_service(
        App::new()
            .wrap(AdminSessionMiddleware::new(key(), false))
            .route(
                "/ignored-error",
                web::get().to(|session: Session| async move {
                    session.insert("username", "partial-admin").unwrap();
                    // Middleware must fail closed even if a handler ignores it.
                    let _ = session.insert("broken", BrokenSerialization);
                    HttpResponse::Ok().finish()
                }),
            )
            .route(
                "/oversize",
                web::get().to(|session: Session| async move {
                    session.insert("username", "x".repeat(3100))?;
                    Ok::<_, SessionError>(HttpResponse::Ok().finish())
                }),
            )
            .route(
                "/oversize-plaintext",
                web::get().to(|session: Session| async move {
                    session.insert("username", "x".repeat(MAX_COOKIE_BYTES + 1))?;
                    Ok::<_, SessionError>(HttpResponse::Ok().finish())
                }),
            )
            .configure(routes),
    )
    .await;
    for path in ["/ignored-error", "/oversize", "/oversize-plaintext"] {
        let response =
            test::call_service(&app, test::TestRequest::get().uri(path).to_request()).await;
        assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
        assert!(response.headers().get(header::SET_COOKIE).is_none());
    }
    let invalid_value = private_cookie(r#"{"username":"not-json"}"#);
    let response = test::call_service(
        &app,
        test::TestRequest::get()
            .uri("/who")
            .insert_header((header::COOKIE, invalid_value))
            .to_request(),
    )
    .await;
    assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
    assert!(response.headers().get(header::SET_COOKIE).is_none());
}

#[actix_web::test]
async fn an_uninstalled_session_middleware_fails_closed() {
    let app = test::init_service(App::new().configure(routes)).await;
    let response =
        test::call_service(&app, test::TestRequest::get().uri("/who").to_request()).await;
    assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
}

#[actix_web::test]
async fn an_existing_cookie_016_actix_session_remains_readable() {
    let fixture: Value = serde_json::from_str(include_str!(
        "fixtures/admin_session/cookie_016_private.json"
    ))
    .unwrap();
    let cookie = fixture["set_cookie"]
        .as_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap();
    let app = test::init_service(
        App::new()
            .wrap(AdminSessionMiddleware::new(key(), true))
            .configure(routes),
    )
    .await;
    let response = test::call_service(
        &app,
        test::TestRequest::get()
            .uri("/who")
            .insert_header((header::COOKIE, cookie))
            .to_request(),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert!(response.headers().get(header::SET_COOKIE).is_none());
    let body: Value = test::read_body_json(response).await;
    assert_eq!(body, json!({"username":"legacy-admin", "count":7}));
}
