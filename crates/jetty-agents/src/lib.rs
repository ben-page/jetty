//! Agent adapters for Jetty (ADR-0004), the generic OSC 7501 adapter and the Claude Code
//! adapter, and the agent host that runs them.
//!
//! Adapters are pure logic. They never touch the filesystem: a monitor asks the agent host for
//! reads and watches with [`AgentOutput`](jetty_core::agent::AgentOutput) messages and gets the
//! answers back as [`AgentInput`](jetty_core::agent::AgentInput)s. The [`AgentHost`] is the one
//! thread that does that I/O, takes hook events from the hook socket, and writes an adapter's
//! global integration after the user's consent. The server sees it as an [`AgentService`] and
//! hears from it through an [`AgentSink`]. This crate depends on `jetty-core` and
//! `jetty-platform` only, never on the server, protocol or UI.
//!
//! # Host contract
//!
//! - `Read` of a file answers `FileRead` with its bytes (at most 64 MiB); `Read` of a directory
//!   answers `FileRead` with its UTF-8 entry names, sorted, one per line (`\n`-separated, one
//!   level, no `.`/`..`). A missing or unreadable path, a symlink, and anything but a regular
//!   file or folder answer `FileMissing`: reads never follow a symlink in the last component nor
//!   wait on a FIFO (the path is opened once, `O_NOFOLLOW | O_NONBLOCK`, and checked by `fstat`).
//! - Reads and watches are confined to the adapter's `file_roots` (read once at start, compared
//!   lexically by component): outside them a `Read` answers `FileMissing` and a `Watch` is not
//!   started.
//! - `Watch` of a file that does not exist yet keeps watching: the host delivers its bytes once it
//!   appears (Claude Code writes a new session's transcript only after the first message).
//!   Watched files are opened without following a symlink and checked every
//!   [`POLL_INTERVAL`]: growth arrives as `FileAppended` (new bytes only), a shrink or a
//!   replacement as `FileReset` followed by the bytes from the start.
//! - `Tick` arrives every [`TICK_INTERVAL`].

mod claude;
mod files;
mod generic;
mod hook_listener;
mod host;
mod paths;
mod service;
mod settings_write;

pub use claude::hooks::{hook_settings_json, hooks_present, merge_hooks};
pub use claude::transcript::TranscriptParser;
pub use claude::{ClaudeCodeAdapter, ClaudeConfig, encode_project_dir};
pub use generic::GenericAdapter;
pub use host::{
    AgentHost, AgentHostConfig, AgentsError, POLL_INTERVAL, ProcessLookup, SystemProcesses,
};
pub use service::{AgentCmd, AgentEvent, AgentService, AgentSink};

/// How often the host sends [`AgentInput::Tick`](jetty_core::agent::AgentInput::Tick). The Claude
/// Code monitor re-reads its pidfile on every tick (D8).
pub const TICK_INTERVAL: std::time::Duration = std::time::Duration::from_secs(2);
