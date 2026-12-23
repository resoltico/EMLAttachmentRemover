//! Shared human wording with explicit locale and typed data.
mod format;
mod messages;
mod outcomes;
pub use format::format_bytes;
pub use messages::{Locale, Message, Plural, removed_reason};
pub use outcomes::*;
