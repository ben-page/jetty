//! Adapts the `jetty-vt` engine to Jetty: engine policy, event policies, wire rows and line numbers.
//!
//! [`TermState`] owns one emulated terminal. The server keeps it behind a mutex: the PTY reader
//! [`TermState::feed`]s bytes under the lock, and a session thread takes damage and
//! [`TermState::snapshot_rows`] under the lock, then runs [`encode_rows`] outside it.
//! No threads, PTYs or sockets live here.
#![forbid(unsafe_code)]

mod decode;
mod encode;
mod events;
mod input;
mod lines;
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

pub use encode::{RawRows, encode_rows};
pub use events::sanitize_title;
pub use lines::LineBase;
pub use query::{Chunk, QueryError, Search, SearchError};
pub use term::{DamageKind, TermEvent, TermState};
