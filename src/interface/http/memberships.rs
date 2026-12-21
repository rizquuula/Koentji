//! A separate, opt-in sandbox listener. These routes are never registered on
//! the public application and do not accept administrator sessions.
use std::{
    collections::{BTreeMap, HashSet},
    io,
    net::{SocketAddr, TcpListener},
    sync::Arc,
};

use actix_web::{
    dev::Server,
    http::{header, StatusCode},
    web, App, HttpRequest, HttpResponse, HttpServer,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use subtle::ConstantTimeEq;

use crate::application::memberships::{Error, Memberships};
use crate::domain::authentication::{AuthCachePort, SubscriptionName};
use crate::infrastructure::postgres::memberships::MembershipStore;

pub struct MembershipApi {
    address: SocketAddr,
    token: String,
    apps: BTreeMap<String, String>,
}

impl MembershipApi {
    pub fn from_environment() -> io::Result<Option<Self>> {
        let value = |name| std::env::var(name).unwrap_or_default();
        Self::parse(
            &value("KOENTJI_MEMBERSHIP_SANDBOX"),
            &value("KOENTJI_MEMBERSHIP_ADDR"),
            &value("KOENTJI_MEMBERSHIP_TOKEN"),
            &value("KOENTJI_MEMBERSHIP_APPS"),
        )
    }

    pub fn parse(sandbox: &str, addr: &str, token: &str, apps: &str) -> io::Result<Option<Self>> {
        if matches!(sandbox, "" | "false") && addr.is_empty() && token.is_empty() && apps.is_empty()
        {
            return Ok(None);
        }
        let invalid = || io::Error::other("Invalid sandbox membership listener configuration");
        let address = addr.parse().map_err(|_| invalid())?;
        let apps: BTreeMap<String, String> = serde_json::from_str(apps).map_err(|_| invalid())?;
        let mut types = HashSet::new();
        if sandbox != "true"
            || token.len() < 32
            || !token.bytes().all(|b| b.is_ascii_graphic())
            || apps.is_empty()
            || apps.iter().any(|(app, name)| {
                app.is_empty()
                    || !app.bytes().all(|b| {
                        b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_')
                    })
                    || name.trim() != name
                    || SubscriptionName::parse(name.as_str()).is_err()
                    || !types.insert(name)
            })
        {
            return Err(invalid());
        }
        Ok(Some(Self {
            address,
            token: token.to_string(),
            apps,
        }))
    }

    pub async fn verify_database(pool: &sqlx::PgPool) -> io::Result<()> {
        let database: String = sqlx::query_scalar("SELECT current_database()")
            .fetch_one(pool)
            .await
            .map_err(|_| io::Error::other("Cannot verify sandbox database"))?;
        if !database.ends_with("_sandbox") && !database.ends_with("_test") {
            return Err(io::Error::other(
                "Memberships require a dedicated _sandbox or _test database",
            ));
        }
        Ok(())
    }

    pub async fn start(
        self,
        pool: sqlx::PgPool,
        cache: Arc<dyn AuthCachePort>,
    ) -> io::Result<Server> {
        let listener = TcpListener::bind(self.address)?;
        self.serve(listener, pool, cache).await
    }

    pub async fn serve(
        self,
        listener: TcpListener,
        pool: sqlx::PgPool,
        cache: Arc<dyn AuthCachePort>,
    ) -> io::Result<Server> {
        Self::verify_database(&pool).await?;
        let state = web::Data::new(State {
            authorization: format!("Bearer {}", self.token),
            service: Memberships {
                store: MembershipStore(pool),
                apps: self.apps,
                cache,
            },
        });
        Ok(HttpServer::new(move || {
            App::new()
                .app_data(state.clone())
                .app_data(web::PayloadConfig::new(4096))
                .route("/internal/v1/memberships/list", web::post().to(list))
                .route("/internal/v1/memberships/grant", web::post().to(grant))
        })
        .workers(1)
        .listen(listener)?
        .run())
    }
}

struct State {
    authorization: String,
    service: Memberships,
}

impl State {
    fn body<T: serde::de::DeserializeOwned>(
        &self,
        request: &HttpRequest,
        bytes: &[u8],
    ) -> Result<T, StatusCode> {
        let auth = request
            .headers()
            .get(header::AUTHORIZATION)
            .map(|value| value.as_bytes())
            .unwrap_or_default();
        if !bool::from(auth.ct_eq(self.authorization.as_bytes())) {
            return Err(StatusCode::UNAUTHORIZED);
        }
        serde_json::from_slice(bytes).map_err(|_| StatusCode::BAD_REQUEST)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Lookup {
    email: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Grant {
    email: String,
    app: String,
    operation_id: String,
    months: u32,
}

#[derive(Serialize)]
struct Membership {
    app: String,
    status: &'static str,
    expires_at: Option<DateTime<Utc>>,
}

fn failure(error: Error) -> HttpResponse {
    match error {
        Error::Invalid => HttpResponse::BadRequest(),
        Error::Conflict => HttpResponse::Conflict(),
        Error::Unavailable => HttpResponse::ServiceUnavailable(),
    }
    .finish()
}

async fn list(state: web::Data<State>, request: HttpRequest, bytes: web::Bytes) -> HttpResponse {
    let input = match state.body::<Lookup>(&request, &bytes) {
        Ok(input) => input,
        Err(err) => return HttpResponse::build(err).finish(),
    };
    let (apps, rows) = match state.service.list(&input.email).await {
        Ok(result) => result,
        Err(err) => return failure(err),
    };
    let now = Utc::now();
    let memberships: Vec<_> = rows
        .into_iter()
        .map(|(app, item)| Membership {
            app,
            status: item.status(now),
            expires_at: item.expires_at,
        })
        .collect();
    HttpResponse::Ok()
        .insert_header((header::CACHE_CONTROL, "no-store"))
        .json(serde_json::json!({"apps":apps,"memberships":memberships}))
}

async fn grant(state: web::Data<State>, request: HttpRequest, bytes: web::Bytes) -> HttpResponse {
    let input = match state.body::<Grant>(&request, &bytes) {
        Ok(input) => input,
        Err(err) => return HttpResponse::build(err).finish(),
    };
    match state
        .service
        .grant(&input.email, &input.app, input.months, &input.operation_id)
        .await
    {
        Ok(expiry) => HttpResponse::Ok()
            .insert_header((header::CACHE_CONTROL, "no-store"))
            .json(Membership {
                app: input.app,
                status: "active",
                expires_at: Some(expiry),
            }),
        Err(err) => failure(err),
    }
}
