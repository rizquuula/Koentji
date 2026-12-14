//! Keys bounded context — admin views over issued API keys.

mod clipboard;
pub mod key_form;
pub mod key_row;
pub mod key_table;
pub mod page;

pub(crate) use clipboard::CopyButton;
pub use page::KeysPage;
