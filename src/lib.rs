#![recursion_limit = "256"]
#[cfg(feature = "ssr")]
pub mod admin_session;
pub mod app;
#[cfg(feature = "ssr")]
pub mod application;
pub mod auth;
pub mod auth_contracts;
#[cfg(feature = "ssr")]
pub mod clickhouse_db;
#[cfg(feature = "ssr")]
pub mod db;
pub mod domain;
pub mod error;
#[cfg(feature = "ssr")]
pub mod infrastructure;
pub mod interface;
pub mod models;
#[cfg(feature = "ssr")]
pub mod rate_limit;
pub mod server;
pub mod ui;

#[cfg(feature = "hydrate")]
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn hydrate() {
    use app::*;
    console_error_panic_hook::set_once();
    leptos::mount::hydrate_body(App);
}

#[cfg(feature = "ssr")]
pub mod auth_v3;

// Select the UI's data source at compile time. Server and hydration builds
// always use the real services, including when checking all Cargo features.
#[cfg(all(feature = "mock", not(any(feature = "ssr", feature = "hydrate"))))]
#[path = "mock/mod.rs"]
mod services;

#[cfg(any(not(feature = "mock"), feature = "ssr", feature = "hydrate"))]
mod services {
    pub use crate::auth::{get_current_user, login, logout};
    pub use crate::server::{
        analytics_service::{get_analytics_snapshot, get_rate_limit_usage, search_usage_keys},
        insights_service::get_dashboard_insights,
        key_service::*,
        rate_limit_service::*,
        stats_service::get_dashboard_stats,
        subscription_service::*,
    };
    pub const MOCK: bool = false;
}
