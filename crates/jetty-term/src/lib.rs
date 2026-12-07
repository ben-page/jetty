//! Terminal emulation wrapper around `alacritty_terminal`.
//!
//! [`TermState`] owns one emulated terminal. The server keeps it behind a mutex: the PTY reader
//! [`TermState::feed`]s bytes under the lock, and a session thread takes damage and
//! [`TermState::snapshot_rows`] under the lock, then runs [`encode_rows`] outside it.
//! No threads, PTYs or sockets live here.
#![forbid(unsafe_code)]

mod encode;
mod lines;
mod modes;
mod notify;
mod osc;
mod program_status;
mod term;

#[cfg(test)]
mod tests;

pub use encode::{RawRows, encode_rows};
pub use lines::LineBase;
pub use osc::sanitize_title;
pub use term::{DamageKind, TermEvent, TermState};
