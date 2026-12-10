//! The spawn-side contract: specs, errors and the traits the server uses.

use std::sync::Arc;

use jetty_core::TerminalId;
use jetty_term::{TermEvent, TermState};
use parking_lot::Mutex;

/// What to start in a new terminal.
///
/// The child's environment is the server's, less the variables that name an
/// outer terminal and the one-shot ones, plus `env`, plus `TERM`, `COLORTERM`,
/// `TERM_PROGRAM=jetty` and `TERM_PROGRAM_VERSION`, which `env` cannot override
/// (ADR-NNNN).
#[derive(Clone, Debug)]
pub struct SpawnSpec {
    /// Program and arguments. Must not be empty.
    pub shell: Vec<String>,
    /// Working directory: the user's home folder if `None`. A folder that is
    /// missing or not a directory is a [`PtyError::NotAFolder`], before the PTY
    /// is opened.
    pub cwd: Option<String>,
    /// Initial width in cells.
    pub cols: u16,
    /// Initial height in cells.
    pub rows: u16,
    /// Scrollback lines kept by the emulator.
    pub scrollback: usize,
    /// Whether the terminal speaks the kitty keyboard protocol (the `[keyboard]`
    /// setting). `Default` is on, like the setting; the server's specs set it
    /// from its config.
    pub kitty_keyboard: bool,
    /// Environment variables for the child, applied over the server's (a name
    /// listed here survives the removals).
    pub env: Vec<(String, String)>,
}

impl Default for SpawnSpec {
    fn default() -> Self {
        Self {
            shell: Vec::new(),
            cwd: None,
            cols: 0,
            rows: 0,
            scrollback: 0,
            kitty_keyboard: true,
            env: Vec::new(),
        }
    }
}

/// Errors from starting or controlling a terminal's PTY.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum PtyError {
    /// `SpawnSpec::shell` was empty.
    #[error("terminal {}: empty shell command", id.get())]
    EmptyShell {
        /// The terminal being spawned.
        id: TerminalId,
    },
    /// `SpawnSpec::cwd` names a folder that is missing or is not a directory.
    #[error("terminal {}: {} is not a folder", id.get(), path.display())]
    NotAFolder {
        /// The terminal being spawned.
        id: TerminalId,
        /// The path asked for.
        path: std::path::PathBuf,
    },
    /// A `portable-pty` operation failed.
    #[error("terminal {}: {op} failed: {message}", id.get())]
    Pty {
        /// The terminal concerned.
        id: TerminalId,
        /// What was being attempted.
        op: &'static str,
        /// The underlying error, rendered.
        message: String,
    },
    /// An OS I/O operation failed.
    #[error("terminal {}: {op} failed", id.get())]
    Io {
        /// The terminal concerned.
        id: TerminalId,
        /// What was being attempted.
        op: &'static str,
        /// The underlying error.
        #[source]
        source: std::io::Error,
    },
    /// The shell integration scripts could not be installed.
    #[error("installing shell integration: {op} {path} failed")]
    Install {
        /// What was being attempted.
        op: &'static str,
        /// The file or directory concerned.
        path: std::path::PathBuf,
        /// The underlying error.
        #[source]
        source: std::io::Error,
    },
}

/// Receives notifications from a terminal's reader thread.
///
/// Called from that terminal's reader thread only, so calls for one terminal
/// are serialised and ordered. Implementations must not block for long (they
/// stall PTY draining) and must not call back into the terminal's
/// [`TerminalIo::write`] synchronously on a path that could wait on the
/// reader. No terminal lock is held during a call.
///
/// Ordering: `exited` is called exactly once per terminal, after the last
/// `damaged` / `events` call for it.
pub trait TerminalSink: Send + Sync {
    /// The terminal's screen changed. Called at most once per batch of PTY
    /// output (up to 1 MiB) and after a synchronized-update flush; the sink is
    /// expected to coalesce.
    fn damaged(&self, t: TerminalId);
    /// The events of one batch of PTY output: title or title reset, working
    /// directory, bell, shell marks, program status reports and notifications,
    /// within the bounds of a [`jetty_term::EventBatch`] and in the byte order
    /// of what caused them. Never empty. Query replies are not events: the
    /// reader writes them to the PTY.
    fn events(&self, t: TerminalId, ev: Vec<TermEvent>);
    /// The child exited and its output is fully drained. `None` if it was
    /// terminated by a signal (or its status could not be read).
    fn exited(&self, t: TerminalId, code: Option<i32>);
}

/// A running terminal: shared emulator state plus control of its PTY.
///
/// All methods may be called from any thread.
pub trait TerminalIo: Send + Sync {
    /// The emulator state, locked by the reader thread while it feeds output.
    /// Hold the lock briefly.
    fn state(&self) -> &Arc<Mutex<TermState>>;
    /// Queues `bytes` for the PTY. Never blocks the caller; the terminal's
    /// writer thread performs the (possibly blocking) write. Dropped silently
    /// if the terminal has ended.
    fn write(&self, bytes: Vec<u8>);
    /// Resizes the emulator state and the PTY, in that order and atomically
    /// with respect to the reader: output the program writes in response
    /// (its SIGWINCH redraw) is always parsed at the new size.
    ///
    /// # Errors
    /// The PTY resize failed.
    fn resize(&self, cols: u16, rows: u16) -> Result<(), PtyError>;
    /// True when the shell itself (not a child it launched) owns the
    /// foreground process group of the terminal.
    fn foreground_is_shell(&self) -> bool;
    /// The pid of the terminal's foreground process group leader: the shell
    /// itself, or the program it launched. `None` once the child has exited
    /// or the OS does not say. Cheap (a pidfd exit check plus one ioctl, no file read); does
    /// not block on the terminal.
    fn foreground_pid(&self) -> Option<u32>;
    /// The pid of the process the terminal started (the shell, or the
    /// launched program). Stored at spawn: no system call. The shell owns the
    /// foreground when [`foreground_pid`](Self::foreground_pid) equals it.
    fn shell_pid(&self) -> u32;
    /// The shell's current working folder as the OS reports it, for when the
    /// shell does not report it itself (OSC 7). `None` if unknown: the
    /// process has exited, the OS does not say, or the path is not UTF-8.
    /// Cheap (one system call); does not block on the terminal.
    fn cwd(&self) -> Option<String>;
    /// Asks the child to terminate: sends SIGHUP now and, if it has not exited
    /// 2 s later, SIGKILL (via a pidfd, so a reaped child is never signalled).
    /// Idempotent and harmless after the child has exited. `exited` is
    /// reported by the reader once the child is gone.
    fn kill(&self);
}

/// Creates terminals. The server holds an `Arc<dyn TerminalSpawner>`.
pub trait TerminalSpawner: Send + Sync {
    /// Starts `spec.shell` in a new PTY and its reader and writer threads.
    /// `sink` is notified from the reader thread.
    ///
    /// # Errors
    /// The PTY could not be opened or the program could not be started.
    fn spawn(
        &self,
        id: TerminalId,
        spec: SpawnSpec,
        sink: Arc<dyn TerminalSink>,
    ) -> Result<Box<dyn TerminalIo>, PtyError>;
}
