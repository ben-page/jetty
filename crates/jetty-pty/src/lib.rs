//! PTY adapter: spawns a shell in a pseudo-terminal and runs one reader/parser
//! thread and one writer thread per terminal.
//!
//! The server depends on the [`TerminalSpawner`] / [`TerminalIo`] /
//! [`TerminalSink`] traits and wires [`PtySpawner`] at its composition root, so
//! tests can substitute fakes.
//!
//! It also ships the shell integration scripts ([`install_shell_integration`],
//! [`prepare_shell`]).
#![forbid(unsafe_code)]

mod env;
mod feed;
mod integration;
mod io;
mod spawn;

pub use integration::{
    Injected, IntegrationDir, ShellKind, install_shell_integration, prepare_shell, wrap_in_shell,
};
// Public only so the integration tests (`tests/pty.rs`) can wait out the grace period.
#[doc(hidden)]
pub use io::KILL_GRACE;
pub use io::{PtySpawner, TerminalHandle};
pub use spawn::{PtyError, SpawnSpec, TerminalIo, TerminalSink, TerminalSpawner};
