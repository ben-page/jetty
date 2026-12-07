//! Agent adapters for Jetty (ADR-0004): the generic OSC 7501 adapter and the Claude Code adapter.
//!
//! Adapters are pure logic. They never touch the filesystem: a monitor asks the agent host for
//! reads and watches with [`AgentOutput`](jetty_core::agent::AgentOutput) messages and gets the
//! answers back as [`AgentInput`](jetty_core::agent::AgentInput)s.
//!
//! # Host contract
//!
//! - `Read` of a file answers `FileRead` with its bytes; `Read` of a directory answers `FileRead`
//!   with its entry names, one per line (`\n`-separated, one level, no `.`/`..`). A missing path
//!   answers `FileMissing`.
//! - `Watch` of a file that does not exist yet keeps watching: the host delivers its bytes once it
//!   appears (Claude Code writes a new session's transcript only after the first message).
//! - `Tick` arrives every [`TICK_INTERVAL`].

mod claude;
mod generic;

pub use claude::hooks::{hook_settings_json, hooks_present, merge_hooks, reduce_hook_payload};
pub use claude::transcript::TranscriptParser;
pub use claude::{ClaudeCodeAdapter, ClaudeConfig, encode_project_dir};
pub use generic::GenericAdapter;

/// How often the host sends [`AgentInput::Tick`](jetty_core::agent::AgentInput::Tick). The Claude
/// Code monitor re-reads its pidfile on every tick (D8).
pub const TICK_INTERVAL: std::time::Duration = std::time::Duration::from_secs(2);
