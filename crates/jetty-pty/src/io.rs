//! The PTY-backed [`TerminalIo`]: spawning, the reader/parser thread and the
//! writer thread.
//!
//! Threads per terminal:
//! - `jetty-pty-read-<id>` polls the master, reads output in batches of up to
//!   1 MiB, feeds the emulator under one lock hold per batch and notifies the
//!   sink. It never writes to the PTY (a write can block on a full input
//!   buffer while the program waits for us to drain its output: deadlock).
//! - `jetty-pty-write-<id>` drains an unbounded channel into the PTY.
//!
//! A panic on either thread ends only that thread (Rust isolates thread
//! panics); the process is not affected. If the reader panics, `exited` is not
//! reported for that terminal.

use std::fs::File;
use std::io::{self, Read, Write};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, Sender, unbounded};
use jetty_core::TerminalId;
use jetty_platform::{dup_raw_fd, poll_readable};
use jetty_term::{TermEvent, TermState};
use parking_lot::Mutex;
use portable_pty::{Child, ChildKiller, CommandBuilder, MasterPty, PtySize, native_pty_system};

use crate::{PtyError, SpawnSpec, TerminalIo, TerminalSink, TerminalSpawner};

/// Most bytes read and parsed per lock hold.
const BATCH: usize = 1024 * 1024;

/// Spawns real PTY-backed terminals.
#[derive(Clone, Copy, Debug, Default)]
pub struct PtySpawner;

impl TerminalSpawner for PtySpawner {
    fn spawn(
        &self,
        id: TerminalId,
        spec: SpawnSpec,
        sink: Arc<dyn TerminalSink>,
    ) -> Result<Box<dyn TerminalIo>, PtyError> {
        Ok(Box::new(TerminalHandle::spawn(id, spec, sink)?))
    }
}

/// A running PTY terminal. Dropping it kills the child; the reader thread then
/// sees EOF, reports `exited` and ends, and the writer thread ends when the
/// channel closes.
pub struct TerminalHandle {
    id: TerminalId,
    state: Arc<Mutex<TermState>>,
    writer_tx: Sender<Vec<u8>>,
    master: Mutex<Box<dyn MasterPty + Send>>,
    killer: Mutex<Box<dyn ChildKiller + Send + Sync>>,
    child_pid: Option<u32>,
}

fn pty_err(id: TerminalId, op: &'static str, e: &impl std::fmt::Display) -> PtyError {
    PtyError::Pty {
        id: id.get(),
        op,
        message: e.to_string(),
    }
}

fn io_err(id: TerminalId, op: &'static str, source: io::Error) -> PtyError {
    PtyError::Io {
        id: id.get(),
        op,
        source,
    }
}

impl TerminalHandle {
    /// Starts `spec.shell` on a new PTY with its reader and writer threads.
    ///
    /// # Errors
    /// The shell command is empty, the PTY could not be opened, the program
    /// could not be started, or a thread could not be spawned.
    #[allow(clippy::needless_pass_by_value)] // the spec is part of the by-value spawn contract
    pub fn spawn(
        id: TerminalId,
        spec: SpawnSpec,
        sink: Arc<dyn TerminalSink>,
    ) -> Result<Self, PtyError> {
        let (program, args) = spec
            .shell
            .split_first()
            .ok_or(PtyError::EmptyShell { id: id.get() })?;
        let pair = native_pty_system()
            .openpty(PtySize {
                rows: spec.rows,
                cols: spec.cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|e| pty_err(id, "open pty", &e))?;
        let mut cmd = CommandBuilder::new(program);
        cmd.args(args);
        for (k, v) in &spec.env {
            cmd.env(k, v);
        }
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");
        if let Some(cwd) = &spec.cwd {
            cmd.cwd(cwd);
        }
        let child = pair
            .slave
            .spawn_command(cmd)
            .map_err(|e| pty_err(id, "spawn command", &e))?;
        // The child holds the slave; ours must close so EOF reaches the reader.
        drop(pair.slave);
        let master = pair.master;

        let raw = master
            .as_raw_fd()
            .ok_or_else(|| pty_err(id, "get master fd", &"no raw fd"))?;
        let read_fd = File::from(dup_raw_fd(raw).map_err(|e| io_err(id, "dup master fd", e))?);
        let writer = master
            .take_writer()
            .map_err(|e| pty_err(id, "take writer", &e))?;

        let state = Arc::new(Mutex::new(TermState::new(
            spec.cols,
            spec.rows,
            spec.scrollback,
        )));
        let (writer_tx, writer_rx) = unbounded::<Vec<u8>>();
        let killer = Mutex::new(child.clone_killer());
        let child_pid = child.process_id();

        thread::Builder::new()
            .name(format!("jetty-pty-write-{}", id.get()))
            .spawn(move || write_loop(writer, &writer_rx))
            .map_err(|e| io_err(id, "spawn writer thread", e))?;
        let reader = Reader {
            id,
            fd: read_fd,
            state: Arc::clone(&state),
            sink,
            writer_tx: writer_tx.clone(),
        };
        thread::Builder::new()
            .name(format!("jetty-pty-read-{}", id.get()))
            .spawn(move || {
                reader.run();
                let code = wait_code(id, child);
                reader.sink.exited(id, code);
            })
            .map_err(|e| io_err(id, "spawn reader thread", e))?;

        Ok(Self {
            id,
            state,
            writer_tx,
            master: Mutex::new(master),
            killer,
            child_pid,
        })
    }
}

impl TerminalIo for TerminalHandle {
    fn state(&self) -> &Arc<Mutex<TermState>> {
        &self.state
    }

    fn write(&self, bytes: Vec<u8>) {
        // Unbounded channel: never blocks. Fails only once the writer is gone.
        let _ = self.writer_tx.send(bytes);
    }

    fn resize(&self, cols: u16, rows: u16) -> Result<(), PtyError> {
        self.master
            .lock()
            .resize(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|e| pty_err(self.id, "resize pty", &e))?;
        self.state.lock().resize(cols, rows);
        Ok(())
    }

    fn foreground_is_shell(&self) -> bool {
        let leader = self.master.lock().process_group_leader();
        match (leader, self.child_pid.and_then(|p| i32::try_from(p).ok())) {
            (Some(l), Some(p)) => l == p,
            _ => false,
        }
    }

    fn kill(&self) {
        // Errors mean the child is already gone, which is the goal.
        let _ = self.killer.lock().kill();
    }
}

impl Drop for TerminalHandle {
    fn drop(&mut self) {
        self.kill();
    }
}

/// Maps the child's exit status to the code reported to the sink: the exit
/// code, or `None` if it was terminated by a signal or could not be waited on.
fn wait_code(id: TerminalId, mut child: Box<dyn Child + Send + Sync>) -> Option<i32> {
    match child.wait() {
        Ok(status) if status.signal().is_none() => i32::try_from(status.exit_code()).ok(),
        Ok(_) => None,
        Err(e) => {
            tracing::debug!(terminal = id.get(), error = %e, "waiting for child failed");
            None
        }
    }
}

fn write_loop(mut writer: Box<dyn Write + Send>, rx: &Receiver<Vec<u8>>) {
    for bytes in rx {
        if writer
            .write_all(&bytes)
            .and_then(|()| writer.flush())
            .is_err()
        {
            return;
        }
    }
}

struct Reader {
    id: TerminalId,
    fd: File,
    state: Arc<Mutex<TermState>>,
    sink: Arc<dyn TerminalSink>,
    writer_tx: Sender<Vec<u8>>,
}

impl Reader {
    /// Reads until EOF or a fatal error. Never writes to the PTY itself.
    fn run(&self) {
        let mut buf = vec![0u8; BATCH];
        let mut events: Vec<TermEvent> = Vec::new();
        // Pending synchronized-update deadline, read under the same lock that fed.
        let mut deadline: Option<Instant> = self.state.lock().sync_deadline();
        loop {
            let timeout = deadline.map(|d| d.saturating_duration_since(Instant::now()));
            match poll_readable(&self.fd, timeout) {
                Ok(true) => {}
                Ok(false) => {
                    {
                        let mut s = self.state.lock();
                        s.flush_sync();
                        deadline = s.sync_deadline();
                    }
                    self.sink.damaged(self.id);
                    continue;
                }
                Err(e) => {
                    tracing::debug!(terminal = self.id.get(), error = %e, "poll failed");
                    return;
                }
            }
            let (total, eof) = self.read_batch(&mut buf);
            if total > 0 {
                deadline = self.feed(&buf[..total], &mut events);
            }
            if eof {
                return;
            }
        }
    }

    /// One blocking read (the fd is readable), then more while data is
    /// immediately available, up to [`BATCH`]. Returns bytes read and whether
    /// the stream ended (EOF, or EIO once the slave closed).
    fn read_batch(&self, buf: &mut [u8]) -> (usize, bool) {
        let mut total = 0;
        while total < buf.len() {
            if total > 0 && !matches!(poll_readable(&self.fd, Some(Duration::ZERO)), Ok(true)) {
                break;
            }
            match (&self.fd).read(&mut buf[total..]) {
                Ok(0) => return (total, true),
                Ok(n) => total += n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => {
                    // EIO is the normal "slave closed" signal on Linux.
                    tracing::debug!(terminal = self.id.get(), error = %e, "pty read ended");
                    return (total, true);
                }
            }
        }
        (total, false)
    }

    /// Feeds one batch under a single lock hold, then routes events and
    /// signals damage. Returns the pending sync deadline.
    fn feed(&self, bytes: &[u8], events: &mut Vec<TermEvent>) -> Option<Instant> {
        events.clear();
        let deadline = {
            let mut s = self.state.lock();
            s.feed(bytes, events);
            s.sync_deadline()
        };
        let mut others: Vec<TermEvent> = Vec::new();
        for ev in events.drain(..) {
            match ev {
                TermEvent::PtyWrite(b) => {
                    let _ = self.writer_tx.send(b);
                }
                other => others.push(other),
            }
        }
        if !others.is_empty() {
            self.sink.events(self.id, others);
        }
        self.sink.damaged(self.id);
        deadline
    }
}
