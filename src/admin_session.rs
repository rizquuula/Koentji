//! Encrypted admin cookies using the maintained `cookie` implementation.
//!
//! The wire payload and lifecycle match the former Actix cookie store: a JSON
//! map of JSON-encoded strings, a 24-hour browser Max-Age refreshed on writes,
//! and no refresh on reads. Cookie storage cannot revoke copied cookies on
//! logout or enforce a server-side lifetime; those require a separate design.

use std::{
    cell::RefCell,
    collections::HashMap,
    fmt,
    future::{ready, Future, Ready},
    pin::Pin,
    rc::Rc,
    task::{Context, Poll},
};

use actix_web::{
    body::{BoxBody, MessageBody},
    dev::{Payload, Service, ServiceRequest, ServiceResponse, Transform},
    http::header::{HeaderValue, COOKIE, SET_COOKIE},
    Error, FromRequest, HttpMessage, HttpRequest, HttpResponse, ResponseError,
};
use cookie::{time::Duration, Cookie, CookieJar, Key, SameSite};
use serde::{de::DeserializeOwned, Serialize};

pub const COOKIE_NAME: &str = "koentjilab_session";
pub const MAX_COOKIE_BYTES: usize = 4096;
const MAX_COOKIE_HEADER_BYTES: usize = 16 * 1024;

/// A generic error that never exposes cookie contents or serialized values.
#[derive(Debug, Clone, Copy)]
pub struct SessionError;

impl fmt::Display for SessionError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("Session state could not be processed.")
    }
}

impl std::error::Error for SessionError {}

impl ResponseError for SessionError {
    fn error_response(&self) -> HttpResponse<BoxBody> {
        HttpResponse::InternalServerError().body(self.to_string())
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Status {
    #[default]
    Unchanged,
    Changed,
    Purged,
}

#[derive(Default)]
struct State {
    values: HashMap<String, String>,
    status: Status,
    failed: bool,
}

/// Request-local session access. Install [`AdminSessionMiddleware`] first.
#[derive(Clone)]
pub struct Session(Rc<RefCell<State>>);

impl Session {
    pub fn get<T: DeserializeOwned>(&self, key: &str) -> Result<Option<T>, SessionError> {
        let state = self.0.borrow();
        if state.failed {
            return Err(SessionError);
        }
        let value = state
            .values
            .get(key)
            .map(|value| serde_json::from_str(value))
            .transpose();
        drop(state);
        value.map_err(|_| self.fail())
    }

    pub fn insert<T: Serialize>(
        &self,
        key: impl Into<String>,
        value: T,
    ) -> Result<(), SessionError> {
        let mut state = self.0.borrow_mut();
        if state.failed {
            return Err(SessionError);
        }
        if state.status == Status::Purged {
            return Ok(());
        }
        let serialized = serde_json::to_string(&value);
        match serialized {
            Ok(value) if value.len() <= MAX_COOKIE_BYTES => {
                state.values.insert(key.into(), value);
                if serde_json::to_vec(&state.values)
                    .is_ok_and(|values| values.len() <= MAX_COOKIE_BYTES)
                {
                    state.status = Status::Changed;
                    Ok(())
                } else {
                    state.failed = true;
                    state.values.clear();
                    Err(SessionError)
                }
            }
            _ => {
                state.failed = true;
                state.values.clear();
                Err(SessionError)
            }
        }
    }

    /// Delete the browser cookie. A copied cookie remains valid, as it did
    /// with the previous stateless cookie store.
    pub fn purge(&self) {
        let mut state = self.0.borrow_mut();
        state.values.clear();
        state.status = Status::Purged;
    }

    fn fail(&self) -> SessionError {
        let mut state = self.0.borrow_mut();
        state.failed = true;
        state.values.clear();
        SessionError
    }
}

impl FromRequest for Session {
    type Error = Error;
    type Future = Ready<Result<Self, Self::Error>>;

    fn from_request(request: &HttpRequest, _: &mut Payload) -> Self::Future {
        ready(
            request
                .extensions()
                .get::<Session>()
                .cloned()
                .ok_or_else(|| SessionError.into()),
        )
    }
}

#[derive(Clone)]
pub struct AdminSessionMiddleware {
    key: Key,
    secure: bool,
}

impl AdminSessionMiddleware {
    pub fn new(key: Key, cookie_secure: bool) -> Self {
        Self {
            key,
            secure: cookie_secure,
        }
    }
}

impl<S, B> Transform<S, ServiceRequest> for AdminSessionMiddleware
where
    S: Service<ServiceRequest, Response = ServiceResponse<B>, Error = Error> + 'static,
    S::Future: 'static,
    B: MessageBody + 'static,
{
    type Response = ServiceResponse<BoxBody>;
    type Error = Error;
    type Transform = AdminSessionService<S>;
    type InitError = ();
    type Future = Ready<Result<Self::Transform, Self::InitError>>;

    fn new_transform(&self, service: S) -> Self::Future {
        ready(Ok(AdminSessionService {
            service,
            config: self.clone(),
        }))
    }
}

pub struct AdminSessionService<S> {
    service: S,
    config: AdminSessionMiddleware,
}

impl<S, B> Service<ServiceRequest> for AdminSessionService<S>
where
    S: Service<ServiceRequest, Response = ServiceResponse<B>, Error = Error> + 'static,
    S::Future: 'static,
    B: MessageBody + 'static,
{
    type Response = ServiceResponse<BoxBody>;
    type Error = Error;
    type Future = Pin<Box<dyn Future<Output = Result<Self::Response, Self::Error>>>>;

    fn poll_ready(&self, context: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        self.service.poll_ready(context)
    }

    fn call(&self, request: ServiceRequest) -> Self::Future {
        let loaded = load(&request, &self.config.key);
        let had_cookie = loaded.is_some();
        let session = Session(Rc::new(RefCell::new(State {
            values: loaded.unwrap_or_default(),
            ..State::default()
        })));
        request.extensions_mut().insert(session.clone());
        let future = self.service.call(request);
        let config = self.config.clone();

        Box::pin(async move {
            let mut response = future.await?.map_into_boxed_body();
            let header = {
                let state = session.0.borrow();
                if state.failed {
                    Err(SessionError)
                } else if state.status == Status::Purged && had_cookie {
                    removal_cookie(config.secure).map(Some)
                } else if state.status == Status::Changed
                    && (had_cookie || !state.values.is_empty())
                {
                    seal_cookie(&state.values, &config.key, config.secure).map(Some)
                } else {
                    Ok(None)
                }
            };
            match header {
                Ok(Some(header)) => {
                    response.headers_mut().append(SET_COOKIE, header);
                }
                Ok(None) => {}
                Err(_) => return Ok(response.into_response(SessionError.error_response())),
            }
            Ok(response)
        })
    }
}

fn load(request: &ServiceRequest, key: &Key) -> Option<HashMap<String, String>> {
    let mut selected = None;
    let mut total = 0usize;
    for header in request.headers().get_all(COOKIE) {
        total = total.saturating_add(header.as_bytes().len());
        if total > MAX_COOKIE_HEADER_BYTES {
            return None;
        }
        for part in header.to_str().ok()?.split(';') {
            let part = part.trim();
            if part.is_empty() {
                continue;
            }
            let parsed = Cookie::parse_encoded(part).ok()?;
            if parsed.name() == COOKIE_NAME {
                if selected.is_some() || part.len() > MAX_COOKIE_BYTES {
                    return None;
                }
                selected = Some(parsed.into_owned());
            }
        }
    }
    let mut jar = CookieJar::new();
    jar.add_original(selected?);
    let cookie = jar.private(key).get(COOKIE_NAME)?;
    if cookie.value().len() > MAX_COOKIE_BYTES {
        return None;
    }
    serde_json::from_str(cookie.value()).ok()
}

fn base_cookie(value: String, secure: bool) -> Cookie<'static> {
    Cookie::build((COOKIE_NAME, value))
        .path("/")
        .secure(secure)
        .http_only(true)
        .same_site(SameSite::Lax)
        .build()
}

fn seal_cookie(
    values: &HashMap<String, String>,
    key: &Key,
    secure: bool,
) -> Result<HeaderValue, SessionError> {
    let serialized = serde_json::to_string(values).map_err(|_| SessionError)?;
    let mut cookie = base_cookie(serialized, secure);
    cookie.set_max_age(Duration::hours(24));
    let mut jar = CookieJar::new();
    jar.private_mut(key).add(cookie);
    let encoded = jar
        .delta()
        .next()
        .ok_or(SessionError)?
        .encoded()
        .to_string();
    if encoded.len() > MAX_COOKIE_BYTES {
        return Err(SessionError);
    }
    HeaderValue::from_str(&encoded).map_err(|_| SessionError)
}

fn removal_cookie(secure: bool) -> Result<HeaderValue, SessionError> {
    let mut cookie = base_cookie(String::new(), secure);
    cookie.make_removal();
    HeaderValue::from_str(&cookie.to_string()).map_err(|_| SessionError)
}
