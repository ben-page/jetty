//! The PTY-backed [`TerminalIo`]: spawning, the reader/parser thread and the
//! writer thread.
//!
//! Threads per terminal:
//! - `jetty-pty-read-<id>` polls the master, then reads output in batches of
//!   up to 1 MiB, parsing each read under the emulator lock before the next
//!   read, and notifies the sink once per batch (`feed`). It never writes to
//!   the PTY (a write can block on a full input buffer while the program waits
//!   for us to drain its output: deadlock).
//! - `jetty-pty-write-<id>` drains an unbounded channel into the PTY. When a
//!   write would block (the program is not reading its input), it waits for the
//!   master to become writable or for its waker. The handle's drop wakes it
//!   (after `kill`), and so does the reader once it has reported `exited`: a
//!   program that never reads, with its slave held open by a process that
//!   outlived the shell, would otherwise keep the writer, its fd and the PTY for
//!   the server's lifetime. Woken while a write waits, the writer drops the rest
//!   of its queue and ends; otherwise it ends when the channel closes or a write
//!   fails.
//!
//! The master is non-blocking (`O_NONBLOCK` belongs to the open file
//! description, which the master and both threads' duplicates share). The
//! reader reads only after `poll` says output is readable; a read after a raced
//! readiness reports `WouldBlock`, which ends the batch and goes back to
//! waiting.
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
use jetty_platform::{
    PidFd, Signal, Waker, Writable, dup_master_fd, poll_pty_and_child, poll_readable,
    poll_writable_or_woken, proc_cwd, set_nonblocking,
};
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
/// `exited` and ends. The writer thread ends when the channel closes, or, if a
/// write is waiting on a program that does not read its input, when the drop
/// (or the reader, once it has reported `exited`) wakes it.
pub struct TerminalHandle {
    id: TerminalId,
    state: Arc<Mutex<TermState>>,
    writer_tx: Sender<WriterMsg>,
    master: Mutex<Box<dyn MasterPty + Send>>,
    pidfd: Arc<PidFd>,
    kill_started: AtomicBool,
    pending_reply: Arc<AtomicUsize>,
    child_pid: u32,
    /// Wakes the writer out of a write waiting on a full tty input queue.
    waker: Arc<Waker>,
    writer_thread: Mutex<Option<thread::JoinHandle<()>>>,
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
        let write_fd =
            File::from(dup_master_fd(&*master).map_err(|e| io_err(id, "dup master fd", e))?);
        // Shared by the master and both duplicates (it belongs to the open file description):
        // the writer needs it to wait for "writable or woken" instead of blocking in a write.
        set_nonblocking(&write_fd).map_err(|e| io_err(id, "set the master non-blocking", e))?;
        let waker = Arc::new(Waker::new().map_err(|e| io_err(id, "create the writer's waker", e))?);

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

        let writer_thread = thread::Builder::new()
            .name(format!("jetty-pty-write-{}", id.get()))
            .spawn({
                let pending = Arc::clone(&pending_reply);
                let waker = Arc::clone(&waker);
                move || write_loop(write_fd, &writer_rx, &pending, &waker)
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
        let reader_waker = Arc::clone(&waker);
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
                // The child is reaped: input still waiting has no reader we owe it to.
                reader_waker.wake();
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
            waker,
            writer_thread: Mutex::new(Some(writer_thread)),
        })
    }
}

impl TerminalHandle {
    /// Bytes of terminal-generated replies queued for the PTY (test hook).
    #[doc(hidden)]
    pub fn pending_reply_bytes(&self) -> usize {
        self.pending_reply.load(Ordering::Relaxed)
    }

    /// The writer thread, so a test can see it end (test hook; `None` once taken).
    #[doc(hidden)]
    pub fn take_writer_thread(&self) -> Option<thread::JoinHandle<()>> {
        self.writer_thread.lock().take()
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
        // Nothing will send input any more; a write waiting on the program stops.
        self.waker.wake();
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

/// Writes the channel's messages to the non-blocking `pty` in order, until the
/// channel closes, a write fails, or `waker` is woken while a write waits.
/// Every reply leaves `pending` once written or abandoned.
fn write_loop(mut pty: File, rx: &Receiver<WriterMsg>, pending: &AtomicUsize, waker: &Waker) {
    for msg in rx {
        let (bytes, reply) = match msg {
            WriterMsg::Input(b) => (b, false),
            WriterMsg::Reply(b) => (b, true),
        };
        let written = write_all_or_woken(&mut pty, &bytes, waker);
        if reply {
            pending.fetch_sub(bytes.len(), Ordering::Relaxed);
        }
        if !written {
            abandon_queue(rx, pending);
            return;
        }
    }
}

/// Writes all of `bytes` to the non-blocking `pty`. When a write would block it
/// waits until the PTY is writable or `waker` is woken. `false` if it stopped
/// first: woken, or a write or the wait failed.
fn write_all_or_woken(pty: &mut File, mut bytes: &[u8], waker: &Waker) -> bool {
    while !bytes.is_empty() {
        match pty.write(bytes) {
            Ok(0) => return false,
            Ok(n) => bytes = &bytes[n..],
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                match poll_writable_or_woken(&*pty, waker, None) {
                    // Without a timeout the wait does not time out; either way, try again.
                    Ok(Writable::Ready | Writable::TimedOut) => {}
                    Ok(Writable::Woken) | Err(_) => return false,
                }
            }
            Err(_) => return false,
        }
    }
    true
}

/// Takes the replies still queued out of `pending` when the writer stops, so
/// the count stays what is queued for a writer. A reply the reader queues after
/// this drain is dropped with the receiver and stays counted. That is harmless:
/// the count only gates the reader's later sends, which fail now that the
/// receiver is gone (and uncount themselves).
fn abandon_queue(rx: &Receiver<WriterMsg>, pending: &AtomicUsize) {
    for msg in rx.try_iter() {
        if let WriterMsg::Reply(b) = msg {
            pending.fetch_sub(b.len(), Ordering::Relaxed);
        }
    }
}

/// The non-blocking PTY master and the child's pidfd. Readiness comes from
/// `poll`; a read after a raced readiness reports `WouldBlock`, which ends the
/// batch, not the stream (`Feeder::batch`).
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

    /// A pipe standing in for the master: its write end non-blocking, as the master is.
    fn pipe_pty() -> (std::io::PipeReader, File) {
        let (r, w) = std::io::pipe().unwrap();
        let w = File::from(std::os::fd::OwnedFd::from(w));
        set_nonblocking(&w).unwrap();
        (r, w)
    }

    /// Runs `write_loop` on its own thread over `pty`; returns its channel, its
    /// waker, the pending reply count and the thread.
    fn writer(
        pty: File,
    ) -> (
        Sender<WriterMsg>,
        Arc<Waker>,
        Arc<AtomicUsize>,
        thread::JoinHandle<()>,
    ) {
        let (tx, rx) = unbounded();
        let waker = Arc::new(Waker::new().unwrap());
        let pending = Arc::new(AtomicUsize::new(0));
        let thread = thread::spawn({
            let (waker, pending) = (Arc::clone(&waker), Arc::clone(&pending));
            move || write_loop(pty, &rx, &pending, &waker)
        });
        (tx, waker, pending, thread)
    }

    fn reply(tx: &Sender<WriterMsg>, pending: &AtomicUsize, bytes: &[u8]) {
        pending.fetch_add(bytes.len(), Ordering::Relaxed);
        tx.send(WriterMsg::Reply(bytes.to_vec())).unwrap();
    }

    /// Waits up to 5 s for `thread` to end; the bound only catches a hang.
    fn ends(thread: &thread::JoinHandle<()>) -> bool {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !thread.is_finished() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(10));
        }
        thread.is_finished()
    }

    #[test]
    fn messages_are_written_in_order_and_replies_uncounted() {
        let (mut r, w) = pipe_pty();
        let (tx, _waker, pending, thread) = writer(w);
        tx.send(WriterMsg::Input(b"ls".to_vec())).unwrap();
        reply(&tx, &pending, b"\x1b[1;1R");
        tx.send(WriterMsg::Input(b"\r".to_vec())).unwrap();
        drop(tx);
        thread.join().unwrap();
        let mut out = Vec::new();
        io::Read::read_to_end(&mut r, &mut out).unwrap();
        assert_eq!(out, b"ls\x1b[1;1R\r");
        assert_eq!(pending.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn a_write_larger_than_the_pipe_waits_and_completes() {
        let (r, w) = pipe_pty();
        let (tx, _waker, _pending, thread) = writer(w);
        // Far more than a pipe holds (64 KiB): the writer waits for room several times.
        let big: Vec<u8> = (0..1024 * 1024).map(|i: u32| (i % 251) as u8).collect();
        tx.send(WriterMsg::Input(big.clone())).unwrap();
        drop(tx);
        let reading = thread::spawn(move || {
            let mut out = Vec::new();
            io::Read::read_to_end(&mut &r, &mut out).unwrap();
            out
        });
        thread.join().unwrap();
        assert!(reading.join().unwrap() == big, "every byte, in order");
    }

    #[test]
    fn a_blocked_write_ends_when_woken_and_uncounts_every_reply() {
        let (_r, w) = pipe_pty();
        let (tx, waker, pending, thread) = writer(w);
        // Nothing reads the pipe: this reply blocks the writer, the rest stays queued.
        reply(&tx, &pending, &vec![b'r'; 1024 * 1024]);
        tx.send(WriterMsg::Input(b"queued input".to_vec())).unwrap();
        reply(&tx, &pending, b"queued reply");
        // The channel stays open (`tx` lives): only the wake can end the loop.
        waker.wake();
        assert!(ends(&thread), "the woken writer ended");
        assert_eq!(pending.load(Ordering::Relaxed), 0);
        drop(tx);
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
