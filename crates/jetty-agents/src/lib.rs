//! Agent adapters for Jetty (ADR-0019), the generic OSC 7501 adapter and the Claude Code
//! adapter, and the agent host that runs them.
//!
//! Adapters are pure logic. They never touch the filesystem: a monitor asks the agent host for
//! reads and watches with [`AgentOutput`](jetty_core::AgentOutput) messages and gets the
//! answers back as [`AgentInput`](jetty_core::AgentInput)s. The [`AgentHost`] is the one
//! thread that does that I/O, takes hook events from the hook socket, and writes an adapter's
//! global integration after the user's consent. The server sees it as an [`AgentService`] and
//! hears from it through an [`AgentSink`]. This crate depends on `jetty-core` and
//! `jetty-platform` only, never on the server, protocol or UI.
//!
//! # Host contract
//!
//! - `Read` of a file answers `FileRead` with its bytes; a file larger than the read's `max_bytes`
//!   or than 64 MiB answers `FileMissing`. `Read` of a directory answers `FileRead` with its
//!   UTF-8 entry names, sorted, one per line (`\n`-separated, one level, no `.`/`..`; the last
//!   names are dropped past the cap). A missing or unreadable path, a symlink, and anything but a
//!   regular file or folder answer `FileMissing`: reads never follow a symlink in the last
//!   component nor wait on a FIFO (the path is opened once, `O_NOFOLLOW | O_NONBLOCK`, and
//!   checked by `fstat`).
//! - Reads and watches are confined to the adapter's `file_roots` (read and normalised once at
//!   registration, compared lexically by component): outside them a `Read` answers `FileMissing`
//!   and a `Watch` is not started.
//! - `Watch` of a file that does not exist yet keeps watching: the host delivers its bytes once it
//!   appears (Claude Code writes a new session's transcript only after the first message).
//!   Watched files are opened without following a symlink and checked every poll interval
//!   ([`AgentHostConfig`], 250 ms by default): growth arrives as `FileAppended` (new bytes
//!   only), a shrink or a replacement as `FileReset` followed by the bytes from the start.
//! - Agent text is cut before the sink: a title to [`MAX_TITLE_CHARS`], command text to
//!   [`MAX_COMMAND_TEXT_CHARS`], command output to [`MAX_OUTPUT_BYTES`], on a character boundary.
//! - `Tick` arrives every tick interval ([`AgentHostConfig`], 2 s by default).

mod claude;
mod files;
mod generic;
mod guard;
mod hook_listener;
mod host;
mod paths;
mod service;
mod settings_write;

pub use claude::{CLAUDE_CODE_ID, ClaudeCodeAdapter, ClaudeConfig};
pub use generic::GenericAdapter;
pub use hook_listener::{MAX_LINE as HOOK_LINE_MAX, hook_line};
pub use host::{AgentHost, AgentHostConfig, AgentHostError, ProcessLookup};
pub use service::{AgentCmd, AgentEvent, AgentService, AgentSink};

/// How often the host sends [`AgentInput::Tick`](jetty_core::AgentInput::Tick) by default
/// ([`AgentHostConfig`]). The Claude Code monitor re-reads its pidfile on every tick.
pub(crate) const TICK_INTERVAL: std::time::Duration = std::time::Duration::from_secs(2);

/// Longest title the host passes on, in characters. Larger than the router's own cut
/// (`MAX_TITLE`), so the router's cut still happens.
pub const MAX_TITLE_CHARS: usize = 1024;
/// Longest command text the host passes on, in characters. Larger than the activity log's cut
/// (`MAX_COMMAND_CHARS` in `jetty-core`).
pub const MAX_COMMAND_TEXT_CHARS: usize = 16 * 1024;
/// Longest command output the host passes on, in bytes. Larger than the activity log's per-entry
/// cap and the wire's `MAX_ACTIVITY_OUTPUT`, so the router's cut and its `truncated` flag still
/// happen.
pub const MAX_OUTPUT_BYTES: usize = 4 * 1024 * 1024;
