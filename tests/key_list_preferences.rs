#![cfg(feature = "ssr")]

mod common;

use actix_web::{dev::ServiceResponse, http::header, test, web, App, HttpResponse};
use chrono::{Duration, Utc};
use koentji::{
    admin_session::{AdminSessionMiddleware, Session},
    models::KeyListResponse,
    server::key_service::{ListKeys, SetHideRevoked},
};
use leptos::server_fn::ServerFn;

fn session_cookie(response: &ServiceResponse) -> &str {
    response
        .headers()
        .get(header::SET_COOKIE)
        .unwrap()
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
}

#[actix_web::test]
async fn hide_revoked_is_saved_per_admin_and_applied_before_pagination() {
    let pool = common::fresh_pool().await;
    for index in 0..19 {
        common::a_key()
            .with_device(format!("key-list-preference-{index}"))
            .insert(&pool)
            .await;
    }
    common::a_key()
        .with_email("key-list-preference@example.test")
        .expires_at(Utc::now() + Duration::days(2))
        .insert(&pool)
        .await;
    common::an_expired_key()
        .with_username("key-list-preference")
        .insert(&pool)
        .await;
    for index in 0..2 {
        common::a_revoked_key()
            .with_device(format!("key-list-preference-revoked-{index}"))
            .insert(&pool)
            .await;
    }
    common::a_revoked_key().insert(&pool).await;
    common::a_key()
        .with_username("key-list-preference")
        .with_subscription("other")
        .insert(&pool)
        .await;

    let app = || {
        App::new()
            .app_data(web::Data::new(pool.clone()))
            .wrap(AdminSessionMiddleware::new(cookie::Key::generate(), false))
            .route(
                "/session/{username}",
                web::post().to(|session: Session, username: web::Path<String>| async move {
                    session.insert("username", username.into_inner()).unwrap();
                    HttpResponse::Ok().finish()
                }),
            )
            .route("/api/{tail:.*}", leptos_actix::handle_server_fns())
    };
    let writer = test::init_service(app()).await;
    let reader = test::init_service(app()).await;
    let admin = format!("key-list-admin-{}", uuid::Uuid::now_v7());
    let other_admin = format!("{admin}-other");
    let login = |username: &str| {
        test::TestRequest::post()
            .uri(&format!("/session/{username}"))
            .to_request()
    };
    let set_hide_revoked = |hide_revoked| {
        test::TestRequest::post()
            .uri(SetHideRevoked::PATH)
            .set_form(SetHideRevoked { hide_revoked })
    };
    let list = |cookie: &str, page, status: &str| {
        test::TestRequest::post()
            .uri(ListKeys::PATH)
            .insert_header((header::COOKIE, cookie))
            .set_form(ListKeys {
                page,
                search: "key-list-preference".into(),
                subscription: "free".into(),
                status: status.into(),
            })
            .to_request()
    };

    let denied = test::call_service(&writer, set_hide_revoked(true).to_request()).await;
    assert!(!denied.status().is_success());
    let writer_session = test::call_service(&writer, login(&admin)).await;
    let writer_cookie = session_cookie(&writer_session);
    let initial: KeyListResponse =
        test::call_and_read_body_json(&writer, list(writer_cookie, 1, "")).await;
    assert!(!initial.hide_revoked);
    assert_eq!(initial.total, 23);
    assert_eq!(initial.keys.len(), 20);
    assert!(initial.keys.iter().any(|key| key.deleted_at.is_some()));

    let saved = test::call_service(
        &writer,
        set_hide_revoked(true)
            .insert_header((header::COOKIE, writer_cookie))
            .to_request(),
    )
    .await;
    assert!(saved.status().is_success());

    let reader_session = test::call_service(&reader, login(&admin)).await;
    let reader_cookie = session_cookie(&reader_session);
    for (page, status, count) in [(1, "", 20), (2, "", 1), (1, "unknown", 20)] {
        let filtered: KeyListResponse =
            test::call_and_read_body_json(&reader, list(reader_cookie, page, status)).await;
        assert!(filtered.hide_revoked);
        assert_eq!(filtered.total, 21);
        assert_eq!(filtered.keys.len(), count);
        assert!(filtered.keys.iter().all(|key| key.deleted_at.is_none()));
    }

    let revoked: KeyListResponse =
        test::call_and_read_body_json(&reader, list(reader_cookie, 1, "revoked")).await;
    assert!(revoked.hide_revoked);
    assert_eq!(revoked.total, 2);
    assert_eq!(revoked.keys.len(), 2);
    assert!(revoked.keys.iter().all(|key| key.deleted_at.is_some()));

    for (status, total) in [("active", 20), ("expiring", 1), ("expired", 1)] {
        let filtered: KeyListResponse =
            test::call_and_read_body_json(&reader, list(reader_cookie, 1, status)).await;
        assert!(filtered.hide_revoked);
        assert_eq!(filtered.total, total);
    }

    let other_session = test::call_service(&reader, login(&other_admin)).await;
    let other: KeyListResponse =
        test::call_and_read_body_json(&reader, list(session_cookie(&other_session), 1, "")).await;
    assert!(!other.hide_revoked);
    assert_eq!(other.total, 23);

    let saved = test::call_service(
        &reader,
        set_hide_revoked(false)
            .insert_header((header::COOKIE, reader_cookie))
            .to_request(),
    )
    .await;
    assert!(saved.status().is_success());
    let restored: KeyListResponse =
        test::call_and_read_body_json(&writer, list(writer_cookie, 1, "")).await;
    assert!(!restored.hide_revoked);
    assert_eq!(restored.total, 23);

    sqlx::query("DELETE FROM admin_key_preferences WHERE admin_username = $1")
        .bind(&admin)
        .execute(&pool)
        .await
        .unwrap();
}
