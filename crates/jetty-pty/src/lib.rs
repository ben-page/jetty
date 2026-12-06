//! PTY adapter: spawns a shell in a pseudo-terminal and runs one reader/parser
//! thread and one writer thread per terminal.
//!
//! The server depends on the [`TerminalSpawner`] / [`TerminalIo`] /
//! [`TerminalSink`] traits and wires [`PtySpawner`] at its composition root, so
//! tests can substitute fakes.
#![forbid(unsafe_code)]

mod feed;
mod io;
mod spawn;

pub use io::{PtySpawner, TerminalHandle};
pub use spawn::{PtyError, SpawnSpec, TerminalIo, TerminalSink, TerminalSpawner};
