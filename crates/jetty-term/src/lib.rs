//! Adapts the `jetty-vt` engine to Jetty: engine policy, event policies, wire rows and positions.
//!
//! [`TermState`] owns one emulated terminal. The server keeps it behind a mutex: the PTY reader
//! [`TermState::feed`]s bytes under the lock, and a session thread takes damage and
//! [`TermState::snapshot_rows`] under the lock, then runs [`encode_rows`] outside it.
//! No threads, PTYs or sockets live here.
#![forbid(unsafe_code)]

mod batch;
mod decode;
mod encode;
mod events;
mod input;
mod marks;
mod modes;
mod notify;
mod policy;
mod program_status;
mod query;
mod term;
mod wire;

#[cfg(test)]
mod tests;

pub use batch::{
    EventBatch, MAX_BATCH_EVENTS, MAX_BATCH_NOTIFICATIONS, MAX_BATCH_REPLY_BYTES,
    MAX_BATCH_SHELL_MARKS, MAX_BATCH_STATUS_REPORTS,
};
pub use encode::{RawRows, encode_rows};
pub use events::{is_local_host, sanitize_title};
pub use jetty_vt::LineText;
pub use query::{Chunk, QueryError, RawHit, Search, SearchError};
pub use term::{DamageKind, TermEvent, TermState};
