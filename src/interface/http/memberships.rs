//! A separate, opt-in membership listener. These routes are never registered on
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
use openssl::ssl::{SslAcceptor, SslAcceptorBuilder, SslFiletype, SslMethod};
use serde::{Deserialize, Serialize};
use subtle::ConstantTimeEq;

use crate::application::memberships::{Error, Memberships};
use crate::domain::authentication::{AuthCachePort, SubscriptionName};
use crate::infrastructure::postgres::memberships::MembershipStore;

enum Mode {
    Sandbox,
    Production {
        database: String,
        tls: SslAcceptorBuilder,
    },
}

fn sandbox_database(name: &str) -> bool {
    name.ends_with("_sandbox") || name.ends_with("_test")
}

pub struct MembershipApi {
    mode: Mode,
    address: SocketAddr,
    token: String,
    apps: BTreeMap<String, String>,
}

impl MembershipApi {
    pub fn from_environment() -> io::Result<Option<Self>> {
        let value = |name| std::env::var(name).unwrap_or_default();
        Self::parse(
            &value("KOENTJI_MEMBERSHIP_SANDBOX"),
            &value("KOENTJI_MEMBERSHIP_PRODUCTION_DATABASE"),
            &value("KOENTJI_MEMBERSHIP_ADDR"),
            &value("KOENTJI_MEMBERSHIP_TOKEN"),
            &value("KOENTJI_MEMBERSHIP_APPS"),
            &value("KOENTJI_MEMBERSHIP_TLS_CERT"),
            &value("KOENTJI_MEMBERSHIP_TLS_KEY"),
        )
    }

    pub fn parse(
        sandbox: &str,
        database: &str,
        addr: &str,
        token: &str,
        apps: &str,
        tls_cert: &str,
        tls_key: &str,
    ) -> io::Result<Option<Self>> {
        if matches!(sandbox, "" | "false")
            && [database, addr, token, apps, tls_cert, tls_key]
                .iter()
                .all(|s| s.is_empty())
        {
            return Ok(None);
        }
        let invalid = || io::Error::other("Invalid membership listener configuration");
        let mode = match (sandbox, database, tls_cert, tls_key) {
            ("true", "", "", "") => Mode::Sandbox,
            ("" | "false", db, cert, key)
                if !db.is_empty()
                    && db.trim() == db
                    && !sandbox_database(&db.to_ascii_lowercase())
                    && !cert.is_empty()
                    && !key.is_empty() =>
            {
                let mut tls = SslAcceptor::mozilla_intermediate_v5(SslMethod::tls_server())?;
                tls.set_certificate_chain_file(cert)
                    .map_err(|_| invalid())?;
                tls.set_private_key_file(key, SslFiletype::PEM)
                    .map_err(|_| invalid())?;
                tls.check_private_key().map_err(|_| invalid())?;
                Mode::Production {
                    database: db.to_owned(),
                    tls,
                }
            }
            _ => return Err(invalid()),
        };
        let address = addr.parse().map_err(|_| invalid())?;
        let apps: BTreeMap<String, String> = serde_json::from_str(apps).map_err(|_| invalid())?;
        let mut types = HashSet::new();
        if token.len() < 32
            || !token.bytes().all(|b| b.is_ascii_graphic())
            || (matches!(mode, Mode::Sandbox) && apps.is_empty())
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
            mode,
            address,
            token: token.to_string(),
            apps,
        }))
    }

    pub fn is_production(&self) -> bool {
        matches!(self.mode, Mode::Production { .. })
    }

    pub async fn verify_database(&self, pool: &sqlx::PgPool) -> io::Result<()> {
        let database: String = sqlx::query_scalar("SELECT current_database()")
            .fetch_one(pool)
            .await
            .map_err(|_| io::Error::other("Cannot verify membership database"))?;
        match &self.mode {
            Mode::Sandbox if !sandbox_database(&database) => Err(io::Error::other(
                "Sandbox memberships require a dedicated _sandbox or _test database",
            )),
            Mode::Production {
                database: expected, ..
            } if expected != &database => Err(io::Error::other(
                "Unexpected production membership database",
            )),
            _ => Ok(()),
        }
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
        self.verify_database(&pool).await?;
        let state = web::Data::new(State {
            mode: match self.mode {
                Mode::Sandbox => "sandbox",
                Mode::Production { .. } => "production",
            },
            authorization: format!("Bearer {}", self.token),
            service: Memberships {
                store: MembershipStore(pool),
                apps: self.apps,
                cache,
            },
        });
        let server = HttpServer::new(move || {
            App::new()
                .app_data(state.clone())
                .app_data(web::PayloadConfig::new(4096))
                .route("/internal/v1/memberships/list", web::post().to(list))
                .route("/internal/v1/memberships/grant", web::post().to(grant))
        })
        .workers(1);
        let server = match self.mode {
            Mode::Sandbox => server.listen(listener)?,
            Mode::Production { tls, .. } => server.listen_openssl(listener, tls)?,
        };
        Ok(server.run())
    }
}

struct State {
    mode: &'static str,
    authorization: String,
    service: Memberships,
}

impl State {
    fn body<T: serde::de::DeserializeOwned>(
        &self,
        request: &HttpRequest,
        bytes: &[u8],
    ) -> Result<T, StatusCode> {
        let mut auth = request.headers().get_all(header::AUTHORIZATION);
        let bearer = auth
            .next()
            .map(|value| value.as_bytes())
            .unwrap_or_default();
        if auth.next().is_some() || !bool::from(bearer.ct_eq(self.authorization.as_bytes())) {
            return Err(StatusCode::UNAUTHORIZED);
        }
        let mut mode = request.headers().get_all("x-koentji-membership-mode");
        if mode.next().map(|v| v.as_bytes()) != Some(self.mode.as_bytes()) || mode.next().is_some()
        {
            return Err(StatusCode::FORBIDDEN);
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
