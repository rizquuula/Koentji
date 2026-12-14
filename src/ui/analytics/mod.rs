//! Analytics bounded context — admin-only ClickHouse-backed dashboards.

pub mod page;
pub mod panels;
pub mod summary_cards;
pub mod tables;
mod usage_filter;

pub use page::AnalyticsPage;
