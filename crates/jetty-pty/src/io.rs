//! The PTY-backed [`TerminalIo`]: spawning, the reader/parser thread and the
//! writer thread.
//!
//! Threads per terminal:
//! - `jetty-pty-read-<id>` polls the master, then reads output in batches of
//!   up to 1 MiB, parsing each read under the emulator lock before the next
//!   read, and notifies the sink once per batch (`feed`). It never writes to
//!   the PTY (a write can block on a full input buffer while the program waits
//!   for us to drain its output: deadlock).
//! - `jetty-pty-write-<id>` drains an unbounded channel into the PTY.
//!
//! A panic on either thread ends only that thread (Rust isolates thread
//! panics); the process is not affected. The reader's body runs under
//! `catch_unwind`: if it panics, the child is killed and waited for, and
//! `exited` is still reported exactly once.

use std::fs::File;
use std::io::{self, Write};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, Sender, unbounded};
use jetty_core::TerminalId;
use jetty_platform::{PidFd, Signal, dup_master_fd, poll_pty_and_child, poll_readable, proc_cwd};
use jetty_term::TermState;
use parking_lot::Mutex;
use portable_pty::{Child, CommandBuilder, MasterPty, PtySize, native_pty_system};

use crate::env::child_env;
use crate::feed::{End, Feeder, Source, Wait, WriterMsg};
use crate::{PtyError, SpawnSpec, TerminalIo, TerminalSink, TerminalSpawner};

/// How long to wait for late output once the child has exited and the PTY
/// reads empty: the kernel moves PTY data to the master asynchronously.
const EXIT_RECHECK: Duration = Duration::from_millis(50);
/// How long after SIGHUP a child may live before it is sent SIGKILL.
pub const KILL_GRACE: Duration = Duration::from_secs(2);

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

/// A running PTY terminal. Dropping it kills the child (SIGHUP, then SIGKILL
/// after 2 s); the reader thread sees the child exit through its pidfd (or
/// EOF/EIO on the PTY), drains what is readable, waits for it, reports
/// `exited` and ends. The writer thread ends when the channel closes.
pub struct TerminalHandle {
    id: TerminalId,
    state: Arc<Mutex<TermState>>,
    writer_tx: Sender<WriterMsg>,
    master: Mutex<Box<dyn MasterPty + Send>>,
    pidfd: Arc<PidFd>,
    kill_started: AtomicBool,
    pending_reply: Arc<AtomicUsize>,
    child_pid: u32,
}

/// The folder a shell starts in: `cwd` if it is a folder, else the home folder
/// if it is one (`None` if there is none or it is not a folder, and
/// portable-pty then picks its own).
fn start_folder(id: TerminalId, cwd: Option<&str>) -> Result<Option<PathBuf>, PtyError> {
    match cwd {
        Some(dir) if Path::new(dir).is_dir() => Ok(Some(PathBuf::from(dir))),
        Some(dir) => Err(PtyError::NotAFolder {
            id,
            path: PathBuf::from(dir),
        }),
        None => Ok(jetty_platform::home_dir().filter(|home| home.is_dir())),
    }
}

fn pty_err(id: TerminalId, op: &'static str, e: &impl std::fmt::Display) -> PtyError {
    PtyError::Pty {
        id,
        op,
        message: e.to_string(),
    }
}

fn io_err(id: TerminalId, op: &'static str, source: io::Error) -> PtyError {
    PtyError::Io { id, op, source }
}

impl TerminalHandle {
    /// Starts `spec.shell` on a new PTY with its reader and writer threads.
    ///
    /// # Errors
    /// The shell command is empty, `cwd` is not a folder, the PTY could not be opened, the program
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
            .ok_or(PtyError::EmptyShell { id })?;
        let cwd = start_folder(id, spec.cwd.as_deref())?;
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
        // `CommandBuilder::new` copies the server's environment; the child gets
        // exactly `child_env`'s, except that portable-pty always sets `SHELL`.
        cmd.env_clear();
        for (k, v) in child_env(std::env::vars_os(), &spec.env) {
            cmd.env(k, v);
        }
        if let Some(cwd) = cwd {
            cmd.cwd(cwd);
        }
        let child = ReapOnDrop {
            id,
            child: Some(
                pair.slave
                    .spawn_command(cmd)
                    .map_err(|e| pty_err(id, "spawn command", &e))?,
            ),
        };
        // The child holds the slave; ours must close so EOF reaches the reader.
        drop(pair.slave);
        let master = pair.master;

        let read_fd =
            File::from(dup_master_fd(&*master).map_err(|e| io_err(id, "dup master fd", e))?);
        let writer = master
            .take_writer()
            .map_err(|e| pty_err(id, "take writer", &e))?;

        let state = Arc::new(Mutex::new(TermState::with_kitty_keyboard(
            spec.cols,
            spec.rows,
            spec.scrollback,
            spec.kitty_keyboard,
        )));
        let (writer_tx, writer_rx) = unbounded::<WriterMsg>();
        let pending_reply = Arc::new(AtomicUsize::new(0));
        let child_pid = child
            .pid()
            .ok_or_else(|| pty_err(id, "get child pid", &"no pid"))?;
        // Opened while the child is unreaped, so it cannot name a recycled pid.
        let pidfd = Arc::new(PidFd::open(child_pid).map_err(|e| io_err(id, "open pidfd", e))?);

        thread::Builder::new()
            .name(format!("jetty-pty-write-{}", id.get()))
            .spawn({
                let pending = Arc::clone(&pending_reply);
                move || write_loop(writer, &writer_rx, &pending)
            })
            .map_err(|e| io_err(id, "spawn writer thread", e))?;
        let reader = Reader {
            fd: read_fd,
            pidfd: Arc::clone(&pidfd),
            feeder: Feeder {
                id,
                state: Arc::clone(&state),
                sink,
                writer_tx: writer_tx.clone(),
                pending_reply: Arc::clone(&pending_reply),
            },
        };
        thread::Builder::new()
            .name(format!("jetty-pty-read-{}", id.get()))
            .spawn(move || {
                // The reader owns the child from here on.
                let child = child.disarm();
                // A panic must not leave a stuck terminal: kill the child, then
                // report the exit as usual.
                let kill = || {
                    let _ = reader.pidfd.send_signal(Signal::Kill);
                };
                if let Ok(end) = catch_unwind(AssertUnwindSafe(|| reader.run())) {
                    end_child(id, &end, kill);
                } else {
                    tracing::error!(terminal = id.get(), "pty reader thread panicked");
                    kill();
                }
                let code = wait_code(id, child);
                reader.feeder.sink.exited(id, code);
            })
            .map_err(|e| io_err(id, "spawn reader thread", e))?;

        Ok(Self {
            id,
            state,
            writer_tx,
            master: Mutex::new(master),
            pidfd,
            kill_started: AtomicBool::new(false),
            pending_reply,
            child_pid,
        })
    }
}

impl TerminalHandle {
    /// Bytes of terminal-generated replies queued for the PTY (test hook).
    #[doc(hidden)]
    pub fn pending_reply_bytes(&self) -> usize {
        self.pending_reply.load(Ordering::Relaxed)
    }
}

impl TerminalIo for TerminalHandle {
    fn state(&self) -> &Arc<Mutex<TermState>> {
        &self.state
    }

    fn write(&self, bytes: Vec<u8>) {
        // Unbounded channel: never blocks. Fails only once the writer is gone.
        let _ = self.writer_tx.send(WriterMsg::Input(bytes));
    }

    fn resize(&self, cols: u16, rows: u16) -> Result<(), PtyError> {
        // The emulator is resized first, and its lock is held until the PTY
        // is resized too: the program redraws on SIGWINCH, and the reader
        // cannot parse that redraw until the lock is released, by which time
        // the emulator already has the new size. (Resizing the PTY first
        // would let the redraw be parsed at the old size and garble the
        // screen.) Lock order: state, then master; nothing takes them the
        // other way round.
        let mut state = self.state.lock();
        state.resize(cols, rows);
        self.master
            .lock()
            .resize(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|e| pty_err(self.id, "resize pty", &e))?;
        drop(state);
        Ok(())
    }

    fn foreground_is_shell(&self) -> bool {
        let leader = self.master.lock().process_group_leader();
        match (leader, i32::try_from(self.child_pid).ok()) {
            (Some(l), Some(p)) => l == p,
            _ => false,
        }
    }

    fn foreground_pid(&self) -> Option<u32> {
        // Once the child has exited the pty has no foreground group worth
        // naming (and its pid may name another process).
        if self.pidfd.has_exited() {
            return None;
        }
        let leader = self.master.lock().process_group_leader()?;
        u32::try_from(leader).ok().filter(|&p| p > 0)
    }

    fn shell_pid(&self) -> u32 {
        self.child_pid
    }

    fn cwd(&self) -> Option<String> {
        // Once the child has exited its pid may name another process.
        if self.pidfd.has_exited() {
            return None;
        }
        proc_cwd(self.child_pid)
    }

    fn kill(&self) {
        // Errors mean the child is already gone, which is the goal.
        let _ = self.pidfd.send_signal(Signal::Hup);
        if self.pidfd.has_exited() || self.kill_started.swap(true, Ordering::AcqRel) {
            return;
        }
        // Escalate: a child that ignores SIGHUP gets SIGKILL after the grace
        // period. The pidfd makes this safe even if the child is reaped.
        let pidfd = Arc::clone(&self.pidfd);
        let spawned = thread::Builder::new()
            .name(format!("jetty-pty-kill-{}", self.id.get()))
            .spawn(move || {
                if !matches!(poll_readable(&*pidfd, Some(KILL_GRACE)), Ok(true)) {
                    let _ = pidfd.send_signal(Signal::Kill);
                }
            });
        if spawned.is_err() {
            let _ = self.pidfd.send_signal(Signal::Kill);
        }
    }
}

impl Drop for TerminalHandle {
    fn drop(&mut self) {
        self.kill();
    }
}

/// Owns a freshly spawned child until the reader thread takes it. If spawning
/// fails after the child started, dropping the armed guard kills the child and
/// waits for it on a short-lived thread, so no zombie is left and the caller
/// (the router) never blocks on the child.
struct ReapOnDrop {
    id: TerminalId,
    child: Option<Box<dyn Child + Send + Sync>>,
}

impl ReapOnDrop {
    /// The child's pid, if it has one.
    fn pid(&self) -> Option<u32> {
        self.child.as_ref().and_then(|c| c.process_id())
    }

    /// Hands the child to its new owner; dropping the guard then does nothing.
    // Invariant: `child` is `Some` until this by-value call or `drop` takes it.
    #[allow(clippy::expect_used)]
    fn disarm(mut self) -> Box<dyn Child + Send + Sync> {
        self.child
            .take()
            .expect("a guard holds its child until disarmed")
    }
}

impl Drop for ReapOnDrop {
    fn drop(&mut self) {
        let Some(child) = self.child.take() else {
            return;
        };
        let id = self.id;
        // `kill` can poll for a quarter second, so it runs on the reap thread
        // with the wait. The child sits in a shared slot so that, if no thread
        // can be had, it is still here to be reaped inline: a zombie would
        // outlive this call for as long as the server runs.
        let slot = Arc::new(Mutex::new(Some(child)));
        let spawned = thread::Builder::new()
            .name(format!("jetty-pty-reap-{}", id.get()))
            .spawn({
                let slot = Arc::clone(&slot);
                move || {
                    let taken = slot.lock().take();
                    if let Some(child) = taken {
                        kill_and_wait(id, child);
                    }
                }
            });
        if let Err(e) = spawned {
            tracing::warn!(terminal = id.get(), error = %e, "could not start reap thread; reaping inline");
            let taken = slot.lock().take();
            if let Some(child) = taken {
                kill_and_wait(id, child);
            }
        }
    }
}

fn kill_and_wait(id: TerminalId, mut child: Box<dyn Child + Send + Sync>) {
    if let Err(e) = child.kill() {
        tracing::debug!(terminal = id.get(), error = %e, "killing the child failed");
    }
    let _ = child.wait();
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

fn write_loop(mut writer: Box<dyn Write + Send>, rx: &Receiver<WriterMsg>, pending: &AtomicUsize) {
    for msg in rx {
        let (bytes, reply) = match msg {
            WriterMsg::Input(b) => (b, false),
            WriterMsg::Reply(b) => (b, true),
        };
        let ok = writer
            .write_all(&bytes)
            .and_then(|()| writer.flush())
            .is_ok();
        if reply {
            pending.fetch_sub(bytes.len(), Ordering::Relaxed);
        }
        if !ok {
            return;
        }
    }
}

/// The PTY master and the child's pidfd, read without `O_NONBLOCK` (R3):
/// readiness comes from `poll`.
struct PtySource<'a> {
    pty: &'a File,
    child: &'a PidFd,
}

impl Source for PtySource<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        io::Read::read(&mut &*self.pty, buf)
    }

    fn ready(&mut self) -> bool {
        matches!(poll_readable(self.pty, Some(Duration::ZERO)), Ok(true))
    }

    fn wait(&mut self, timeout: Option<Duration>) -> Wait {
        // `poll_pty_and_child` retries EINTR with the remaining time.
        match poll_pty_and_child(self.pty, self.child, timeout) {
            Ok(r) if r.pty || r.child => Wait::Ready {
                pty: r.pty,
                child: r.child,
            },
            Ok(_) => Wait::TimedOut,
            Err(e) => Wait::Failed(e),
        }
    }

    fn now(&self) -> Instant {
        Instant::now()
    }

    fn recheck(&mut self) -> bool {
        matches!(poll_readable(self.pty, Some(EXIT_RECHECK)), Ok(true))
    }
}

struct Reader {
    fd: File,
    pidfd: Arc<PidFd>,
    feeder: Feeder,
}

impl Reader {
    /// Reads until EOF, the child's exit or a failed wait (`Feeder::run`).
    fn run(&self) -> End {
        let mut src = PtySource {
            pty: &self.fd,
            child: &self.pidfd,
        };
        self.feeder.run(&mut src)
    }
}

/// Ends the child after the reader stopped: only a failed wait leaves it
/// running, so only that kills it (with `kill`, which must tolerate a child
/// that already exited) and is logged above debug. Returns whether it killed.
fn end_child(id: TerminalId, end: &End, kill: impl FnOnce()) -> bool {
    let End::WaitFailed(e) = end else {
        return false;
    };
    tracing::warn!(terminal = id.get(), error = %e, "waiting on the terminal failed; killing the child");
    kill();
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use portable_pty::{ChildKiller, ExitStatus};
    use std::sync::mpsc;

    /// A child that records `kill` and `wait`; `wait` signals `reaped`.
    #[derive(Debug)]
    struct FakeChild {
        killed: Arc<AtomicBool>,
        waited: Arc<AtomicBool>,
        reaped: mpsc::SyncSender<()>,
    }

    impl ChildKiller for FakeChild {
        fn kill(&mut self) -> io::Result<()> {
            self.killed.store(true, Ordering::SeqCst);
            Ok(())
        }

        fn clone_killer(&self) -> Box<dyn ChildKiller + Send + Sync> {
            unreachable!("not used")
        }
    }

    impl Child for FakeChild {
        fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
            Ok(None)
        }

        fn wait(&mut self) -> io::Result<ExitStatus> {
            self.waited.store(true, Ordering::SeqCst);
            let _ = self.reaped.send(());
            Ok(ExitStatus::with_exit_code(0))
        }

        fn process_id(&self) -> Option<u32> {
            None
        }
    }

    type Fake = (
        Box<dyn Child + Send + Sync>,
        Arc<AtomicBool>,
        Arc<AtomicBool>,
        mpsc::Receiver<()>,
    );

    fn fake_child() -> Fake {
        let killed = Arc::new(AtomicBool::new(false));
        let waited = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::sync_channel(1);
        let child = FakeChild {
            killed: Arc::clone(&killed),
            waited: Arc::clone(&waited),
            reaped: tx,
        };
        (Box::new(child), killed, waited, rx)
    }

    #[test]
    fn armed_guard_kills_and_reaps_on_drop() {
        let (child, killed, waited, reaped) = fake_child();
        drop(ReapOnDrop {
            id: TerminalId::from(7),
            child: Some(child),
        });
        reaped.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(killed.load(Ordering::SeqCst) && waited.load(Ordering::SeqCst));
    }

    #[test]
    fn disarmed_guard_leaves_the_child_alone() {
        let (child, killed, waited, reaped) = fake_child();
        let guard = ReapOnDrop {
            id: TerminalId::from(7),
            child: Some(child),
        };
        let child = guard.disarm();
        assert!(reaped.recv_timeout(Duration::from_millis(100)).is_err());
        assert!(!killed.load(Ordering::SeqCst) && !waited.load(Ordering::SeqCst));
        drop(child);
    }

    #[test]
    fn only_a_failed_wait_kills_the_child() {
        let id = TerminalId::from(7);
        let ends = [
            (End::Eof, false),
            (End::ChildExited, false),
            (End::WaitFailed(io::Error::other("poll")), true),
        ];
        for (end, kills) in ends {
            let (mut child, killed, _waited, _reaped) = fake_child();
            let did = end_child(id, &end, || {
                let _ = child.kill();
            });
            assert_eq!(did, kills, "{end:?}");
            assert_eq!(killed.load(Ordering::SeqCst), kills, "{end:?}");
        }
    }

    #[test]
    fn a_failed_wait_calls_kill_once() {
        // Once, even if the child already exited: the kill is a pidfd signal, and ESRCH on an
        // exited child is ignored.
        let end = End::WaitFailed(io::Error::other("poll"));
        let mut attempts = 0;
        assert!(end_child(TerminalId::from(7), &end, || attempts += 1));
        assert_eq!(attempts, 1);
    }
}
