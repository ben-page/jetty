//! The client's connection to the server: a state machine over a
//! [`Transport`], so it can be tested without a socket.
//!
//! # Threads and the send path
//!
//! A [`Connection`] runs two threads. The reader pulls messages with
//! `recv_timeout`, validates them, queues them for the UI and calls the
//! repaint callback. The writer drains an unbounded queue of outgoing
//! messages. [`Connection::send`] only pushes onto that queue, so the UI
//! thread never waits for the socket, even when the server is slow to read.
//! The cost is that a stalled server lets the queue grow; input is small and
//! the server is the user's own process, so this is accepted over dropping
//! keystrokes.
//!
//! Both halves share one [`Transport`] (`&self` methods), which is what lets
//! a send go out while the reader is blocked waiting: with a single `&mut`
//! transport, a send would have to wait for the reader's timeout slice.

use std::io::{self, Read};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, Sender, unbounded};
use jetty_platform::{
    PidFd, PlatformError, Signal, Stream, peer_is_us, peer_pid, process_name, set_read_timeout,
    shutdown_stream,
};
use jetty_protocol::{
    AttachTo, ClientEnv, ClientMsg, FrameReader, LaunchSpec, PROTO_VERSION, SUPPORTED_PROTOS,
    ServerMsg, accepts, validate_server_msg, write_msg,
};

use crate::latency::FrameStamps;

/// Where the connection stands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConnState {
    /// `Hello` sent, no answer yet.
    Connecting,
    /// The server accepted the handshake.
    Ready,
    /// The server speaks another protocol version.
    Incompatible {
        /// The server's version string.
        server_version: String,
        /// The server's protocol version: lower than [`PROTO_VERSION`] means
        /// an older server, which the client may stop and replace.
        server_proto: u32,
    },
    /// The connection ended without the server saying why: it stopped, it
    /// crashed, or it sent something invalid.
    ServerGone,
    /// The server closed this window on purpose (`WindowClosed`); the app
    /// should exit.
    Closed,
    /// The server carried out this launch's request in another window
    /// (`HandedOff`, single window mode); the process exits without a window
    /// of its own.
    HandedOff,
}

/// Errors from setting up a connection.
#[derive(Debug, thiserror::Error)]
pub enum UiError {
    /// No server is listening, even after starting one.
    #[error("could not connect to the Jetty server: {0}")]
    Connect(PlatformError),
    /// Starting the server failed.
    #[error("could not start the Jetty server: {0}")]
    StartServer(io::Error),
    /// The socket's owner is another user.
    #[error("the server socket belongs to another user")]
    UntrustedPeer,
    /// Setting up the connection threads or socket failed.
    #[error("connection setup failed: {0}")]
    Io(io::Error),
    /// Stopping an incompatible server failed.
    #[error("could not stop the old Jetty server: {0}")]
    StopServer(StopError),
}

impl From<io::Error> for UiError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

/// Why [`Connection::stop_server`] did not stop the server.
#[derive(Debug, thiserror::Error)]
pub enum StopError {
    /// The process serving the socket is not named `jetty-server`; it is
    /// never signalled.
    #[error("the socket is not served by jetty-server")]
    NotOurServer,
    /// This connection has no handle on the server's process (another
    /// transport, or the process could not be identified at connect).
    #[error("this connection cannot stop its server")]
    Unsupported,
    /// The server was still running after `SIGTERM`, then `SIGKILL`.
    #[error("the server is still running after SIGKILL")]
    StillRunning,
    /// Signalling or waiting failed.
    #[error("{0}")]
    Io(io::Error),
}

impl From<io::Error> for StopError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

/// How long [`Connection::stop_server`] gives the server to end after
/// `SIGTERM` before it sends `SIGKILL` (ADR-0015).
pub(crate) const STOP_GRACE: Duration = Duration::from_secs(5);
/// How long to wait for the process to go after `SIGKILL`.
const KILL_WAIT: Duration = Duration::from_secs(1);
/// The server's process name, as `/proc/<pid>/comm` shows it.
const SERVER_NAME: &str = "jetty-server";

/// A bidirectional message channel to the server. Both methods take `&self`
/// so one thread can send while another waits to receive.
pub trait Transport: Send + Sync + 'static {
    /// Sends one message.
    ///
    /// # Errors
    /// The connection is broken.
    fn send(&self, m: &ClientMsg) -> io::Result<()>;

    /// Waits up to `d` for the next message. `Ok(None)` means the time ran
    /// out with nothing received. End of stream is
    /// `Err(ErrorKind::UnexpectedEof)`.
    ///
    /// # Errors
    /// End of stream, a broken connection, or an undecodable message.
    fn recv_timeout(&self, d: Duration) -> io::Result<Option<ServerMsg>>;

    /// Ends the connection, waking a blocked `recv_timeout`. Default: nothing.
    fn close(&self) {}

    /// Stops the server process: `SIGTERM`, then `SIGKILL` after `grace`.
    /// Default: [`StopError::Unsupported`].
    ///
    /// # Errors
    /// See [`StopError`].
    fn stop_server(&self, grace: Duration) -> Result<(), StopError> {
        let _ = grace;
        Err(StopError::Unsupported)
    }
}

/// How often the reader wakes to check whether the connection was dropped.
const POLL: Duration = Duration::from_millis(100);

struct Shared {
    state: Mutex<ConnState>,
    stop: AtomicBool,
    /// The version `Welcome` was accepted at; 0 before.
    proto: AtomicU32,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Shared {
    #[cfg(test)]
    fn new() -> Self {
        Self {
            state: Mutex::new(ConnState::Connecting),
            stop: AtomicBool::new(false),
            proto: AtomicU32::new(0),
        }
    }

    /// Whether the connection can still carry messages.
    fn live(&self) -> bool {
        matches!(*lock(&self.state), ConnState::Connecting | ConnState::Ready)
    }

    fn proto(&self) -> Option<u32> {
        Some(self.proto.load(Ordering::SeqCst)).filter(|&p| p != 0)
    }

    /// Sets the state unless the connection already ended for a known
    /// reason (a later EOF must not turn `Closed` into `ServerGone`).
    fn end_with(&self, state: ConnState) {
        let mut cur = lock(&self.state);
        if matches!(*cur, ConnState::Connecting | ConnState::Ready) {
            *cur = state;
        }
    }
}

/// A live connection. Dropping it ends the connection.
pub struct Connection<T: Transport> {
    transport: Arc<T>,
    shared: Arc<Shared>,
    out: Sender<ClientMsg>,
    incoming: Receiver<ServerMsg>,
    repaint: Arc<Repaint>,
    /// What `Attach` asked for.
    attach: AttachTo,
}

impl<T: Transport> Connection<T> {
    /// The negotiated protocol version once `Welcome` was accepted; `None`
    /// before.
    #[must_use]
    pub fn proto(&self) -> Option<u32> {
        self.shared.proto()
    }

    /// What this connection's `Attach` asked for (after
    /// [`connect_or_start_server`] chose it).
    pub(crate) fn attach(&self) -> &AttachTo {
        &self.attach
    }

    /// Starts the reader and writer threads and queues `Hello`, then
    /// `Attach { to: attach, launch, env }` (`launch` starts a workspace the
    /// attach creates; the app passes the default profile; `env` is this client's session variables). `repaint` runs
    /// after each message or state change (the app passes
    /// `ctx.request_repaint`).
    ///
    /// `Attach` is queued right behind `Hello`, which only a client that
    /// speaks one version may do (the server reads `Attach` after it sent
    /// `Welcome`). ADR-0029's rule: a client that speaks more than one version
    /// sends nothing after `Hello` until `Welcome` arrives, since the
    /// negotiated version decides how later messages are encoded.
    ///
    /// # Errors
    /// A thread could not be started.
    pub fn new(
        transport: T,
        attach: AttachTo,
        launch: Option<LaunchSpec>,
        env: ClientEnv,
        repaint: Box<dyn Fn() + Send>,
    ) -> Result<Self, UiError> {
        Self::traced(
            transport,
            attach,
            launch,
            env,
            repaint,
            Arc::new(FrameStamps::new(false)),
        )
    }

    /// [`Self::new`], with the reader stamping each update's arrival in
    /// `trace` (the latency trace, see [`crate::latency`]).
    ///
    /// # Errors
    /// A thread could not be started.
    pub fn traced(
        transport: T,
        attach: AttachTo,
        launch: Option<LaunchSpec>,
        env: ClientEnv,
        repaint: Box<dyn Fn() + Send>,
        trace: Arc<FrameStamps>,
    ) -> Result<Self, UiError> {
        let transport = Arc::new(transport);
        let shared = Arc::new(Shared {
            state: Mutex::new(ConnState::Connecting),
            stop: AtomicBool::new(false),
            proto: AtomicU32::new(0),
        });
        let (out, out_rx) = unbounded::<ClientMsg>();
        let (in_tx, incoming) = unbounded::<ServerMsg>();
        let hello = ClientMsg::Hello {
            proto: PROTO_VERSION,
            client_version: env!("CARGO_PKG_VERSION").to_owned(),
        };
        // Cannot fail: the receiver is alive.
        let _ = out.send(hello);
        let _ = out.send(ClientMsg::Attach {
            to: attach.clone(),
            launch,
            env: Box::new(env),
        });
        let repaint = Arc::new(Repaint(Mutex::new(repaint)));
        {
            let (t, s, r) = (
                Arc::clone(&transport),
                Arc::clone(&shared),
                Arc::clone(&repaint),
            );
            thread::Builder::new()
                .name("jetty-conn-read".into())
                .spawn(move || read_loop(&*t, &s, &in_tx, &r, &trace))?;
        }
        {
            let (t, s) = (Arc::clone(&transport), Arc::clone(&shared));
            thread::Builder::new()
                .name("jetty-conn-write".into())
                .spawn(move || write_loop(&*t, &s, &out_rx))?;
        }
        Ok(Self {
            transport,
            shared,
            out,
            incoming,
            repaint,
            attach,
        })
    }

    /// Replaces the callback run after each message or state change (a
    /// connection made before the window wakes the window once it exists),
    /// and runs it once for what already arrived.
    pub fn set_repaint(&self, repaint: Box<dyn Fn() + Send>) {
        *lock(&self.repaint.0) = repaint;
        self.repaint.call();
    }

    /// Whether messages wait to be taken with [`Self::try_iter`].
    #[must_use]
    pub fn has_pending(&self) -> bool {
        !self.incoming.is_empty()
    }

    /// The current state.
    pub fn state(&self) -> ConnState {
        lock(&self.shared.state).clone()
    }

    /// Queues `msg` for the server. Never blocks; unless the connection is
    /// connecting or ready the message is dropped.
    pub fn send(&self, msg: ClientMsg) {
        if self.shared.live() {
            let _ = self.out.send(msg);
        }
    }

    /// Stops the server this connection reached (used when it is an older,
    /// incompatible one): `SIGTERM`, then `SIGKILL` after `grace`. Returns
    /// once the process is gone. Blocks: call it off the UI thread.
    ///
    /// # Errors
    /// See [`StopError`].
    pub fn stop_server(&self, grace: Duration) -> Result<(), StopError> {
        self.transport.stop_server(grace)
    }

    /// The messages that arrived since the last call, without waiting.
    /// Handshake, `WindowClosed` and `HandedOff` are reported through
    /// [`Self::state`], not here.
    pub fn try_iter(&self) -> impl Iterator<Item = ServerMsg> + '_ {
        self.incoming.try_iter()
    }
}

impl<T: Transport> Drop for Connection<T> {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::SeqCst);
        self.transport.close();
        // The writer ends when `out` is dropped with this struct.
    }
}

/// The repaint callback, shared by the reader and writer threads.
struct Repaint(Mutex<Box<dyn Fn() + Send>>);

impl Repaint {
    fn call(&self) {
        (lock(&self.0))();
    }
}

/// What the reader does after handling one message.
enum Next {
    Continue,
    Stop,
}

/// Reads until the connection ends, however it ends, then closes the
/// transport: the writer stops, and nothing is sent to a dead connection.
fn read_loop<T: Transport>(
    t: &T,
    shared: &Shared,
    incoming: &Sender<ServerMsg>,
    repaint: &Repaint,
    trace: &FrameStamps,
) {
    read_until_end(t, shared, incoming, repaint, trace);
    t.close();
}

fn read_until_end<T: Transport>(
    t: &T,
    shared: &Shared,
    incoming: &Sender<ServerMsg>,
    repaint: &Repaint,
    trace: &FrameStamps,
) {
    while !shared.stop.load(Ordering::SeqCst) {
        match t.recv_timeout(POLL) {
            Ok(None) => {}
            Ok(Some(msg)) => {
                if trace.on()
                    && let ServerMsg::TermUpdate(u) = &msg
                {
                    trace.received(u.seq, jetty_platform::monotonic_ns());
                }
                let next = handle(msg, shared, incoming, SUPPORTED_PROTOS);
                repaint.call();
                if matches!(next, Next::Stop) {
                    return;
                }
            }
            Err(e) => {
                tracing::debug!(error = %e, "connection read ended");
                shared.end_with(ConnState::ServerGone);
                repaint.call();
                return;
            }
        }
    }
}

/// Applies one server message: validation, handshake, `WindowClosed`, or
/// delivery to the UI.
fn handle(
    msg: ServerMsg,
    shared: &Shared,
    incoming: &Sender<ServerMsg>,
    supported: &[u32],
) -> Next {
    if let Err(e) = validate_server_msg(&msg) {
        tracing::warn!(error = %e, "invalid message from server; treating it as gone");
        shared.end_with(ConnState::ServerGone);
        return Next::Stop;
    }
    match msg {
        ServerMsg::Welcome {
            proto,
            server_version,
        } => {
            if accepts(supported, proto) {
                let mut cur = lock(&shared.state);
                if *cur == ConnState::Connecting {
                    shared.proto.store(proto, Ordering::SeqCst);
                    *cur = ConnState::Ready;
                }
                Next::Continue
            } else {
                shared.end_with(ConnState::Incompatible {
                    server_version,
                    server_proto: proto,
                });
                Next::Stop
            }
        }
        ServerMsg::Incompatible {
            server_version,
            server_proto,
        } => {
            shared.end_with(ConnState::Incompatible {
                server_version,
                server_proto,
            });
            Next::Stop
        }
        ServerMsg::WindowClosed => {
            shared.end_with(ConnState::Closed);
            Next::Stop
        }
        ServerMsg::HandedOff => {
            shared.end_with(ConnState::HandedOff);
            Next::Stop
        }
        other => {
            if incoming.send(other).is_err() {
                return Next::Stop;
            }
            Next::Continue
        }
    }
}

/// Writes queued messages until one fails. The writer never classifies the
/// end of the connection: the server may have sent `WindowClosed` or
/// `Incompatible` just before hanging up, and only the reader, which drains
/// those buffered messages and then sees end of stream, can tell. It does
/// not close the transport either, so the reader keeps what is buffered.
/// It stops once the connection is no longer connecting or ready (the reader
/// ended): queued messages are not written. Returning drops the queue's
/// receiver: later sends are discarded.
fn write_loop<T: Transport>(t: &T, shared: &Shared, outgoing: &Receiver<ClientMsg>) {
    for msg in outgoing {
        if !shared.live() {
            return;
        }
        if let Err(e) = t.send(&msg) {
            tracing::debug!(error = %e, "connection write failed");
            return;
        }
    }
}

/// A [`Transport`] over the server's local socket.
pub struct SocketTransport {
    stream: Arc<Stream>,
    reader: Mutex<FrameReader<SharedStream>>,
    /// One writer at a time, so frames never interleave.
    write_lock: Mutex<()>,
    /// The process serving the socket, pinned at connect; `None` if it could
    /// not be identified. Outlives the socket's end, so an incompatible
    /// server can be stopped after it hung up.
    server: Option<ServerProcess>,
}

/// The server's process: its pid (to read its name) and a pidfd (to signal
/// it), opened together right after the connect.
struct ServerProcess {
    pid: u32,
    pidfd: PidFd,
}

impl ServerProcess {
    fn open(pid: u32) -> io::Result<Self> {
        Ok(Self {
            pid,
            pidfd: PidFd::open(pid)?,
        })
    }
}

/// Stops `p` if it is named `expected`: `SIGTERM`, up to `grace` to exit,
/// then `SIGKILL` and up to [`KILL_WAIT`]. Signals go through the pidfd, so
/// they never reach a process that reused the pid; a process already gone
/// counts as stopped.
fn stop_process(p: &ServerProcess, expected: &str, grace: Duration) -> Result<(), StopError> {
    if p.pidfd.has_exited() {
        return Ok(());
    }
    if process_name(p.pid).as_deref() != Some(expected) {
        // The name was unreadable or another's: gone just now (the pid may
        // even name another process by now), or not the server. Nothing is
        // signalled either way.
        return if p.pidfd.has_exited() {
            Ok(())
        } else {
            Err(StopError::NotOurServer)
        };
    }
    tracing::info!(pid = p.pid, "stopping the server: SIGTERM");
    p.pidfd.send_signal(Signal::Term)?;
    if p.pidfd.wait_exit(grace)? {
        return Ok(());
    }
    tracing::warn!(pid = p.pid, "the server ignored SIGTERM; sending SIGKILL");
    p.pidfd.send_signal(Signal::Kill)?;
    if p.pidfd.wait_exit(KILL_WAIT)? {
        Ok(())
    } else {
        Err(StopError::StillRunning)
    }
}

/// `&Stream` is `Read`; this makes the shared stream `Read` by value.
struct SharedStream(Arc<Stream>);

impl Read for SharedStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        (&*self.0).read(buf)
    }
}

impl SocketTransport {
    /// Wraps a connected stream, and pins the process serving it (from the
    /// socket's peer credentials) so [`Transport::stop_server`] can stop it
    /// later without risk of hitting a recycled pid. Call it right after
    /// the connect.
    pub fn new(stream: Stream) -> Self {
        let server = match peer_pid(&stream).map(ServerProcess::open) {
            Some(Ok(p)) => Some(p),
            Some(Err(e)) => {
                tracing::warn!(error = %e, "cannot pin the server's process; it cannot be restarted from here");
                None
            }
            None => {
                tracing::warn!(
                    "the socket names no server process; it cannot be restarted from here"
                );
                None
            }
        };
        let stream = Arc::new(stream);
        Self {
            reader: Mutex::new(FrameReader::new(SharedStream(Arc::clone(&stream)))),
            stream,
            write_lock: Mutex::new(()),
            server,
        }
    }
}

impl Transport for SocketTransport {
    fn send(&self, m: &ClientMsg) -> io::Result<()> {
        let _one_writer = lock(&self.write_lock);
        write_msg(&mut &*self.stream, m)
    }

    fn recv_timeout(&self, d: Duration) -> io::Result<Option<ServerMsg>> {
        // A zero timeout would mean "block forever" to the OS.
        set_read_timeout(&self.stream, Some(d.max(Duration::from_millis(1))))?;
        match lock(&self.reader).read_msg::<ServerMsg>() {
            Ok(Some(m)) => Ok(Some(m)),
            Ok(None) => Err(io::ErrorKind::UnexpectedEof.into()),
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) =>
            {
                Ok(None)
            }
            Err(e) => Err(e),
        }
    }

    fn close(&self) {
        let _ = shutdown_stream(&self.stream);
    }

    fn stop_server(&self, grace: Duration) -> Result<(), StopError> {
        let p = self.server.as_ref().ok_or(StopError::Unsupported)?;
        stop_process(p, SERVER_NAME, grace)
    }
}

/// How long to keep retrying after starting the server.
const START_WAIT: Duration = Duration::from_secs(2);
const BACKOFF_START: Duration = Duration::from_millis(20);
const BACKOFF_MAX: Duration = Duration::from_millis(200);

/// Connects to the server at the default socket path, starting it with
/// `start` first if nobody is listening. `attach`, `launch`, `env`, `repaint` and
/// `trace` are passed to [`Connection::traced`], except that
/// `AttachTo::Overview` attaches as `AttachTo::Default` when the server had
/// to be started.
///
/// # Errors
/// [`UiError`]: no server after [`START_WAIT`], `start` failed, or the
/// socket belongs to another user.
pub fn connect_or_start_server(
    start: impl FnOnce() -> io::Result<()>,
    attach: AttachTo,
    launch: Option<LaunchSpec>,
    env: ClientEnv,
    repaint: Box<dyn Fn() + Send>,
    trace: Arc<FrameStamps>,
) -> Result<Connection<SocketTransport>, UiError> {
    let path = jetty_platform::socket_path().map_err(UiError::Connect)?;
    connect_or_start_at(
        &path, start, START_WAIT, attach, launch, env, repaint, trace,
    )
}

#[expect(
    clippy::too_many_arguments,
    reason = "what `connect_or_start_server` takes, plus the socket path and the wait the tests set"
)]
fn connect_or_start_at(
    path: &Path,
    start: impl FnOnce() -> io::Result<()>,
    wait: Duration,
    attach: AttachTo,
    launch: Option<LaunchSpec>,
    env: ClientEnv,
    repaint: Box<dyn Fn() + Send>,
    trace: Arc<FrameStamps>,
) -> Result<Connection<SocketTransport>, UiError> {
    let (stream, attach) = match jetty_platform::connect_at(path) {
        Ok(s) => (s, attach),
        Err(first) => {
            tracing::info!(error = %first, "no server running; starting one");
            start().map_err(UiError::StartServer)?;
            (retry_connect(path, wait)?, attach_after_start(attach))
        }
    };
    if !peer_is_us(&stream) {
        return Err(UiError::UntrustedPeer);
    }
    Connection::traced(
        SocketTransport::new(stream),
        attach,
        launch,
        env,
        repaint,
        trace,
    )
}

/// The attach for a server this window just started: a window with no
/// workspace attaches as by default instead (R25: only `jetty --overview`
/// on the command line can start the server, as a tray implies a running
/// one), and opens the Overview over its workspace.
fn attach_after_start(attach: AttachTo) -> AttachTo {
    match attach {
        AttachTo::Overview => AttachTo::Default,
        other => other,
    }
}

fn retry_connect(path: &Path, wait: Duration) -> Result<Stream, UiError> {
    let deadline = Instant::now() + wait;
    let mut backoff = BACKOFF_START;
    loop {
        match jetty_platform::connect_at(path) {
            Ok(s) => return Ok(s),
            Err(e) if Instant::now() >= deadline => return Err(UiError::Connect(e)),
            Err(_) => {
                thread::sleep(backoff);
                backoff = (backoff * 2).min(BACKOFF_MAX);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    use std::sync::atomic::AtomicUsize;

    type Script = VecDeque<io::Result<Option<ServerMsg>>>;

    /// A transport that plays back a script and records what is sent.
    struct Fake {
        script: Mutex<Script>,
        sent: Arc<Mutex<Vec<ClientMsg>>>,
        send_delay: Duration,
        /// Every send fails with `BrokenPipe`.
        send_fails: bool,
        /// Wait this long before each receive.
        recv_delay: Duration,
        /// How many times `close` was called.
        closes: AtomicUsize,
        /// Each send waits until the test opens this.
        send_gate: Option<Gate>,
    }

    /// A gate sends wait on until the test opens it.
    #[derive(Default)]
    struct Gate {
        open: Mutex<bool>,
        opened: std::sync::Condvar,
    }

    impl Gate {
        fn wait(&self) {
            let mut open = lock(&self.open);
            while !*open {
                open = self.opened.wait(open).expect("the gate's lock");
            }
        }

        fn open(&self) {
            *lock(&self.open) = true;
            self.opened.notify_all();
        }
    }

    impl Fake {
        fn new(script: Vec<io::Result<Option<ServerMsg>>>) -> (Self, Arc<Mutex<Vec<ClientMsg>>>) {
            let sent = Arc::new(Mutex::new(Vec::new()));
            let fake = Self {
                script: Mutex::new(script.into()),
                sent: Arc::clone(&sent),
                send_delay: Duration::ZERO,
                send_fails: false,
                recv_delay: Duration::ZERO,
                closes: AtomicUsize::new(0),
                send_gate: None,
            };
            (fake, sent)
        }
    }

    impl Transport for Fake {
        fn send(&self, m: &ClientMsg) -> io::Result<()> {
            thread::sleep(self.send_delay);
            if let Some(gate) = &self.send_gate {
                gate.wait();
            }
            if self.send_fails {
                return Err(io::ErrorKind::BrokenPipe.into());
            }
            lock(&self.sent).push(m.clone());
            Ok(())
        }

        fn recv_timeout(&self, d: Duration) -> io::Result<Option<ServerMsg>> {
            thread::sleep(self.recv_delay);
            let next = lock(&self.script).pop_front();
            next.unwrap_or_else(|| {
                thread::sleep(d.min(Duration::from_millis(5)));
                Ok(None)
            })
        }

        fn close(&self) {
            self.closes.fetch_add(1, Ordering::SeqCst);
        }
    }

    /// A fake the test keeps a handle on, to see when the threads let go.
    struct Shared2(Arc<Fake>);

    impl Transport for Shared2 {
        fn send(&self, m: &ClientMsg) -> io::Result<()> {
            self.0.send(m)
        }
        fn recv_timeout(&self, d: Duration) -> io::Result<Option<ServerMsg>> {
            self.0.recv_timeout(d)
        }
        fn close(&self) {
            self.0.close();
        }
    }

    fn welcome() -> ServerMsg {
        ServerMsg::Welcome {
            proto: PROTO_VERSION,
            server_version: "0.1.0".into(),
        }
    }

    fn eof() -> io::Result<Option<ServerMsg>> {
        Err(io::ErrorKind::UnexpectedEof.into())
    }

    fn notice(text: &str) -> ServerMsg {
        ServerMsg::Notice { text: text.into() }
    }

    fn no_repaint() -> Box<dyn Fn() + Send> {
        Box::new(|| {})
    }

    fn no_trace() -> Arc<FrameStamps> {
        Arc::new(FrameStamps::new(false))
    }

    fn wait_for<T: Transport>(c: &Connection<T>, what: &str, ok: impl Fn(&ConnState) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(3);
        while !ok(&c.state()) {
            assert!(
                Instant::now() < deadline,
                "timed out waiting for {what}; state {:?}",
                c.state()
            );
            thread::sleep(Duration::from_millis(2));
        }
    }

    #[test]
    fn hello_goes_first_and_welcome_makes_the_connection_ready() {
        let (fake, sent) = Fake::new(vec![Ok(Some(welcome()))]);
        let c = Connection::new(
            fake,
            AttachTo::Default,
            None,
            ClientEnv::default(),
            no_repaint(),
        )
        .unwrap();
        wait_for(&c, "Ready", |s| *s == ConnState::Ready);
        c.send(ClientMsg::Pace { refresh_hz: 60.0 });
        let deadline = Instant::now() + Duration::from_secs(3);
        while lock(&sent).len() < 3 {
            assert!(Instant::now() < deadline, "messages were not sent");
            thread::sleep(Duration::from_millis(2));
        }
        let sent = lock(&sent);
        assert!(matches!(sent[0], ClientMsg::Hello { proto, .. } if proto == PROTO_VERSION));
        assert!(matches!(sent[1], ClientMsg::Attach { .. }));
        assert!(matches!(sent[2], ClientMsg::Pace { .. }));
    }

    #[test]
    fn welcome_at_a_supported_older_version_is_accepted() {
        let shared = Shared::new();
        let (tx, _rx) = unbounded();
        let older = PROTO_VERSION - 3;
        let msg = ServerMsg::Welcome {
            proto: older,
            server_version: "0.9.0".into(),
        };
        handle(msg, &shared, &tx, &[PROTO_VERSION, older]);
        assert_eq!(*lock(&shared.state), ConnState::Ready);
        assert_eq!(shared.proto(), Some(older));
    }

    #[test]
    fn welcome_at_an_unsupported_version_is_incompatible() {
        let shared = Shared::new();
        let (tx, _rx) = unbounded();
        let msg = ServerMsg::Welcome {
            proto: PROTO_VERSION - 1,
            server_version: "0.9.0".into(),
        };
        handle(msg, &shared, &tx, &[PROTO_VERSION]);
        assert!(matches!(
            *lock(&shared.state),
            ConnState::Incompatible { .. }
        ));
        assert_eq!(shared.proto(), None);
    }

    #[test]
    fn proto_is_none_before_welcome() {
        let (fake, _sent) = Fake::new(vec![]);
        let c = Connection::new(
            fake,
            AttachTo::Default,
            None,
            ClientEnv::default(),
            no_repaint(),
        )
        .unwrap();
        assert_eq!(c.proto(), None);
    }

    #[test]
    fn attach_follows_hello() {
        let to = AttachTo::Workspace(5.into());
        let (fake, sent) = Fake::new(vec![Ok(Some(welcome()))]);
        let c =
            Connection::new(fake, to.clone(), None, ClientEnv::default(), no_repaint()).unwrap();
        wait_for(&c, "Ready", |s| *s == ConnState::Ready);
        let deadline = Instant::now() + Duration::from_secs(3);
        while lock(&sent).len() < 2 {
            assert!(Instant::now() < deadline, "messages were not sent");
            thread::sleep(Duration::from_millis(2));
        }
        let sent = lock(&sent);
        assert!(matches!(sent[0], ClientMsg::Hello { .. }));
        assert_eq!(
            sent[1],
            ClientMsg::Attach {
                to,
                launch: None,
                env: Box::default()
            }
        );
    }

    #[test]
    fn attach_carries_the_launch() {
        let to = AttachTo::NewWorkspace {
            cwd_from: Some(3.into()),
        };
        let mut launch = LaunchSpec::default();
        launch.profile = "Claude Code here".into();
        launch.command = vec!["claude".into()];
        launch.agent = Some("claude-code".into());
        let (fake, sent) = Fake::new(vec![Ok(Some(welcome()))]);
        let c = Connection::new(
            fake,
            to.clone(),
            Some(launch.clone()),
            ClientEnv::default(),
            no_repaint(),
        )
        .unwrap();
        wait_for(&c, "Ready", |s| *s == ConnState::Ready);
        let deadline = Instant::now() + Duration::from_secs(3);
        while lock(&sent).len() < 2 {
            assert!(Instant::now() < deadline, "messages were not sent");
            thread::sleep(Duration::from_millis(2));
        }
        let sent = lock(&sent);
        assert_eq!(
            sent[1],
            ClientMsg::Attach {
                to,
                launch: Some(launch),
                env: Box::default()
            }
        );
    }

    #[test]
    fn attach_carries_the_clients_session_variables() {
        let mut env = ClientEnv::default();
        env.display = Some(":0".into());
        env.wayland_display = Some("wayland-1".into());
        env.ssh_auth_sock = Some("/run/user/1000/ssh-agent.socket".into());
        env.session_bus = Some("unix:path=/run/user/1000/bus".into());
        let (fake, sent) = Fake::new(vec![Ok(Some(welcome()))]);
        let c = Connection::new(fake, AttachTo::Default, None, env.clone(), no_repaint()).unwrap();
        wait_for(&c, "Ready", |s| *s == ConnState::Ready);
        let deadline = Instant::now() + Duration::from_secs(3);
        while lock(&sent).len() < 2 {
            assert!(Instant::now() < deadline, "messages were not sent");
            thread::sleep(Duration::from_millis(2));
        }
        let sent = lock(&sent);
        assert_eq!(
            sent[1],
            ClientMsg::Attach {
                to: AttachTo::Default,
                launch: None,
                env: Box::new(env)
            }
        );
    }

    /// The latency trace: the reader stamps an update's `seq` before the UI
    /// sees it.
    #[test]
    fn the_reader_stamps_each_update_on_arrival() {
        let mut update = jetty_protocol::TermUpdate::default();
        (update.seq, update.cols, update.rows) = (3, 10, 1);
        update.row_starts = vec![jetty_protocol::Pos::default()];
        let (fake, _) = Fake::new(vec![
            Ok(Some(welcome())),
            Ok(Some(ServerMsg::TermUpdate(update))),
        ]);
        let trace = Arc::new(FrameStamps::new(true));
        let before = jetty_platform::monotonic_ns();
        let c = Connection::traced(
            fake,
            AttachTo::Default,
            None,
            ClientEnv::default(),
            no_repaint(),
            Arc::clone(&trace),
        )
        .unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        while c.try_iter().next().is_none() {
            assert!(Instant::now() < deadline, "the update never arrived");
            thread::sleep(Duration::from_millis(2));
        }
        let received = trace.drawn(3).expect("the update was stamped");
        assert!((before..=jetty_platform::monotonic_ns()).contains(&received));
    }

    #[test]
    fn client_reports_server_gone() {
        let (fake, _) = Fake::new(vec![Ok(Some(welcome())), eof()]);
        let c = Connection::new(
            fake,
            AttachTo::Default,
            None,
            ClientEnv::default(),
            no_repaint(),
        )
        .unwrap();
        wait_for(&c, "ServerGone", |s| *s == ConnState::ServerGone);
    }

    #[test]
    fn incompatible_server_state() {
        let msg = ServerMsg::Incompatible {
            server_proto: PROTO_VERSION + 1,
            server_version: "9.9.9".into(),
        };
        // The server hangs up after refusing; that must not read as "gone".
        let (fake, _) = Fake::new(vec![Ok(Some(msg)), eof()]);
        let c = Connection::new(
            fake,
            AttachTo::Default,
            None,
            ClientEnv::default(),
            no_repaint(),
        )
        .unwrap();
        wait_for(&c, "Incompatible", |s| {
            matches!(s, ConnState::Incompatible { .. })
        });
        thread::sleep(Duration::from_millis(30));
        assert_eq!(
            c.state(),
            ConnState::Incompatible {
                server_version: "9.9.9".into(),
                server_proto: PROTO_VERSION + 1,
            }
        );
    }

    #[test]
    fn incompatible_reports_the_server_proto() {
        let msg = ServerMsg::Incompatible {
            server_proto: 2,
            server_version: "0.0.9".into(),
        };
        let (fake, _) = Fake::new(vec![Ok(Some(msg)), eof()]);
        let c = Connection::new(
            fake,
            AttachTo::Default,
            None,
            ClientEnv::default(),
            no_repaint(),
        )
        .unwrap();
        wait_for(&c, "Incompatible", |s| {
            matches!(s, ConnState::Incompatible { .. })
        });
        assert!(matches!(
            c.state(),
            ConnState::Incompatible {
                server_proto: 2,
                ..
            }
        ));
    }

    #[test]
    fn stop_server_is_unsupported_on_other_transports() {
        let (fake, _) = Fake::new(vec![]);
        let c = Connection::new(
            fake,
            AttachTo::Default,
            None,
            ClientEnv::default(),
            no_repaint(),
        )
        .unwrap();
        assert!(matches!(
            c.stop_server(Duration::from_millis(10)),
            Err(StopError::Unsupported)
        ));
    }

    /// A child process killed and reaped on drop, so a failing test leaves
    /// nothing running.
    struct ChildGuard(std::process::Child);

    impl ChildGuard {
        fn id(&self) -> u32 {
            self.0.id()
        }
    }

    impl Drop for ChildGuard {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    /// Waits until process `pid` is named `name` (after its `exec`).
    fn wait_named(pid: u32, name: &str) {
        let deadline = Instant::now() + Duration::from_secs(3);
        while jetty_platform::process_name(pid).as_deref() != Some(name) {
            assert!(Instant::now() < deadline, "{name} never started");
            thread::sleep(Duration::from_millis(2));
        }
    }

    /// Starts `sh -c script` and waits for its first output line, so the
    /// script's traps are set before the test signals it.
    fn ready_child(script: &str) -> (ChildGuard, ServerProcess) {
        use std::io::BufRead;
        let mut child = std::process::Command::new("sh")
            .arg("-c")
            .arg(script)
            .stdout(std::process::Stdio::piped())
            .spawn()
            .expect("spawn sh");
        let out = child.stdout.take().expect("stdout");
        let child = ChildGuard(child);
        let mut line = String::new();
        std::io::BufReader::new(out)
            .read_line(&mut line)
            .expect("ready line");
        assert_eq!(line.trim(), "ready");
        let proc = ServerProcess::open(child.id()).expect("pidfd");
        (child, proc)
    }

    #[test]
    fn stop_refuses_a_process_that_is_not_the_server() {
        let (child, proc) = ready_child("echo ready; exec sleep 30");
        // Wait for the exec so the name is `sleep`, not `sh`.
        wait_named(child.id(), "sleep");
        assert!(matches!(
            stop_process(&proc, SERVER_NAME, Duration::from_millis(10)),
            Err(StopError::NotOurServer)
        ));
        assert!(!proc.pidfd.has_exited(), "a refused stop sends no signal");
    }

    #[test]
    fn stop_sends_term_then_kill() {
        // Exits on SIGTERM.
        let (child, proc) = ready_child("echo ready; exec sleep 30");
        wait_named(child.id(), "sleep");
        let t0 = Instant::now();
        stop_process(&proc, "sleep", Duration::from_secs(5)).expect("stopped by TERM");
        assert!(
            t0.elapsed() < Duration::from_secs(5),
            "TERM alone stopped it"
        );
        drop(child);

        // Ignores SIGTERM: SIGKILL after the grace period.
        let (child, proc) = ready_child("trap '' TERM; echo ready; while :; do sleep 0.05; done");
        let name = jetty_platform::process_name(child.id()).expect("name");
        let t0 = Instant::now();
        stop_process(&proc, &name, Duration::from_millis(200)).expect("stopped by KILL");
        assert!(
            t0.elapsed() >= Duration::from_millis(200),
            "waited the grace period"
        );
        assert!(proc.pidfd.has_exited());
    }

    #[test]
    fn welcome_with_another_protocol_version_is_incompatible() {
        let msg = ServerMsg::Welcome {
            proto: PROTO_VERSION + 1,
            server_version: "9.9.9".into(),
        };
        let (fake, _) = Fake::new(vec![Ok(Some(msg))]);
        let c = Connection::new(
            fake,
            AttachTo::Default,
            None,
            ClientEnv::default(),
            no_repaint(),
        )
        .unwrap();
        wait_for(&c, "Incompatible", |s| {
            matches!(s, ConnState::Incompatible { .. })
        });
    }

    #[test]
    fn window_closed_is_not_server_gone() {
        let (fake, _) = Fake::new(vec![
            Ok(Some(welcome())),
            Ok(Some(notice("bye"))),
            Ok(Some(ServerMsg::WindowClosed)),
            eof(),
        ]);
        let c = Connection::new(
            fake,
            AttachTo::Default,
            None,
            ClientEnv::default(),
            no_repaint(),
        )
        .unwrap();
        wait_for(&c, "Closed", |s| *s == ConnState::Closed);
        thread::sleep(Duration::from_millis(30));
        assert_eq!(c.state(), ConnState::Closed);
        // Messages before WindowClosed were delivered.
        assert_eq!(c.try_iter().collect::<Vec<_>>(), vec![notice("bye")]);
    }

    #[test]
    fn write_error_does_not_preempt_window_closed() {
        // The server wrote WindowClosed and hung up; our send hits a broken
        // pipe before the reader gets to the buffered message.
        let (mut fake, _) = Fake::new(vec![Ok(Some(welcome())), Ok(Some(ServerMsg::WindowClosed))]);
        fake.send_fails = true;
        fake.recv_delay = Duration::from_millis(100);
        let c = Connection::new(
            fake,
            AttachTo::Default,
            None,
            ClientEnv::default(),
            no_repaint(),
        )
        .unwrap();
        thread::sleep(Duration::from_millis(50));
        assert_ne!(c.state(), ConnState::ServerGone, "writer must not classify");
        wait_for(&c, "Closed", |s| *s == ConnState::Closed);
    }

    #[test]
    fn write_error_then_eof_is_server_gone() {
        let (mut fake, _) = Fake::new(vec![Ok(Some(welcome())), eof()]);
        fake.send_fails = true;
        fake.recv_delay = Duration::from_millis(50);
        let c = Connection::new(
            fake,
            AttachTo::Default,
            None,
            ClientEnv::default(),
            no_repaint(),
        )
        .unwrap();
        wait_for(&c, "ServerGone", |s| *s == ConnState::ServerGone);
    }

    #[test]
    fn invalid_server_message_is_server_gone() {
        let mut bad = jetty_protocol::TermUpdate::default();
        bad.cols = 0;
        bad.rows = 24;
        let (fake, _) = Fake::new(vec![
            Ok(Some(welcome())),
            Ok(Some(ServerMsg::TermUpdate(bad))),
            Ok(Some(notice("after"))),
        ]);
        let c = Connection::new(
            fake,
            AttachTo::Default,
            None,
            ClientEnv::default(),
            no_repaint(),
        )
        .unwrap();
        wait_for(&c, "ServerGone", |s| *s == ConnState::ServerGone);
        // Nothing from or after the invalid message reaches the UI.
        assert_eq!(c.try_iter().count(), 0);
    }

    #[test]
    fn a_bad_message_closes_the_transport_and_ends_sends() {
        let mut bad = jetty_protocol::TermUpdate::default();
        bad.cols = 0;
        bad.rows = 24;
        let unsupported = ServerMsg::Welcome {
            proto: u32::MAX,
            server_version: "9".into(),
        };
        let decode_error = || Err(io::Error::new(io::ErrorKind::InvalidData, "undecodable"));
        let cases: Vec<(&str, io::Result<Option<ServerMsg>>)> = vec![
            ("invalid message", Ok(Some(ServerMsg::TermUpdate(bad)))),
            ("unsupported welcome", Ok(Some(unsupported))),
            ("decode error", decode_error()),
        ];
        for (what, ending) in cases {
            // `Hello` and `Attach` are queued when the reader ends. A send
            // the writer starts before the reader ended waits until the
            // transport is closed, so `Attach` meets an ended connection
            // whatever the threads' timing.
            let (mut fake, _) = Fake::new(vec![ending]);
            fake.send_gate = Some(Gate::default());
            let fake = Arc::new(fake);
            let c = Connection::new(
                Shared2(Arc::clone(&fake)),
                AttachTo::Default,
                None,
                ClientEnv::default(),
                no_repaint(),
            )
            .unwrap();
            wait_for(&c, what, |s| {
                !matches!(s, ConnState::Connecting | ConnState::Ready)
            });
            let deadline = Instant::now() + Duration::from_secs(3);
            // The reader closes after it set the state: wait for the close.
            while fake.closes.load(Ordering::SeqCst) == 0 {
                assert!(Instant::now() < deadline, "{what}: transport not closed");
                thread::sleep(Duration::from_millis(2));
            }
            fake.send_gate.as_ref().expect("the gate is set").open();
            // The reader and the writer each hold an `Arc` of the transport;
            // only the connection's own is left once both returned.
            while Arc::strong_count(&c.transport) > 1 {
                assert!(Instant::now() < deadline, "{what}: threads still run");
                thread::sleep(Duration::from_millis(2));
            }
            assert_eq!(fake.closes.load(Ordering::SeqCst), 1, "{what}");
            c.send(ClientMsg::Pace { refresh_hz: 60.0 });
            // `Hello` may have been written before the reader ended; the
            // queued `Attach` and the later `Pace` must not be.
            assert!(
                lock(&fake.sent)
                    .iter()
                    .all(|m| matches!(m, ClientMsg::Hello { .. })),
                "{what}: nothing after the end is written; sent {:?}",
                lock(&fake.sent)
            );
        }
    }

    #[test]
    fn a_send_while_ready_is_written() {
        let (fake, sent) = Fake::new(vec![Ok(Some(welcome()))]);
        let c = Connection::new(
            fake,
            AttachTo::Default,
            None,
            ClientEnv::default(),
            no_repaint(),
        )
        .unwrap();
        wait_for(&c, "Ready", |s| *s == ConnState::Ready);
        c.send(ClientMsg::Pace { refresh_hz: 60.0 });
        let deadline = Instant::now() + Duration::from_secs(3);
        while !lock(&sent).contains(&ClientMsg::Pace { refresh_hz: 60.0 }) {
            assert!(
                Instant::now() < deadline,
                "the send never reached the transport"
            );
            thread::sleep(Duration::from_millis(2));
        }
    }

    #[test]
    fn messages_arrive_in_order_and_each_requests_a_repaint() {
        let (fake, _) = Fake::new(vec![
            Ok(Some(welcome())),
            Ok(Some(notice("one"))),
            Ok(Some(notice("two"))),
        ]);
        let count = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&count);
        let c = Connection::new(
            fake,
            AttachTo::Default,
            None,
            ClientEnv::default(),
            Box::new(move || {
                counter.fetch_add(1, Ordering::SeqCst);
            }),
        )
        .unwrap();
        let mut got = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(3);
        while got.len() < 2 {
            assert!(Instant::now() < deadline, "messages did not arrive");
            got.extend(c.try_iter());
            thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(got, vec![notice("one"), notice("two")]);
        assert!(
            count.load(Ordering::SeqCst) >= 3,
            "welcome and two messages"
        );
    }

    #[test]
    fn send_does_not_block_on_a_slow_transport() {
        let (mut fake, sent) = Fake::new(vec![Ok(Some(welcome()))]);
        fake.send_delay = Duration::from_millis(100);
        let c = Connection::new(
            fake,
            AttachTo::Default,
            None,
            ClientEnv::default(),
            no_repaint(),
        )
        .unwrap();
        let t0 = Instant::now();
        for _ in 0..20 {
            c.send(ClientMsg::Pace { refresh_hz: 60.0 });
        }
        assert!(t0.elapsed() < Duration::from_millis(50), "send blocked");
        drop(c);
        drop(sent);
    }

    #[test]
    fn dropping_the_connection_stops_the_threads() {
        let (fake, _) = Fake::new(vec![]);
        let fake = Arc::new(fake);
        let c = Connection::new(
            Shared2(Arc::clone(&fake)),
            AttachTo::Default,
            None,
            ClientEnv::default(),
            no_repaint(),
        )
        .unwrap();
        drop(c);
        let deadline = Instant::now() + Duration::from_secs(3);
        while Arc::strong_count(&fake) > 1 {
            assert!(
                Instant::now() < deadline,
                "threads still hold the transport"
            );
            thread::sleep(Duration::from_millis(5));
        }
    }

    /// A one-shot server: accepts one client, answers `Hello` with `Welcome`.
    fn serve_once(path: &Path) -> thread::JoinHandle<()> {
        let listener = jetty_platform::listen_at(path).expect("listen");
        thread::spawn(move || {
            let stream = jetty_platform::accept(&listener).expect("accept");
            let mut reader = FrameReader::new(SharedStream(Arc::new(stream)));
            let hello = reader
                .read_msg::<ClientMsg>()
                .expect("read")
                .expect("hello");
            assert!(matches!(hello, ClientMsg::Hello { .. }));
            let stream = Arc::clone(&reader.get_ref().0);
            write_msg(&mut &*stream, &welcome()).expect("welcome");
            write_msg(&mut &*stream, &ServerMsg::WindowClosed).expect("closed");
        })
    }

    #[test]
    fn connects_to_a_running_server_without_starting_one() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("s.sock");
        let server = serve_once(&path);
        let c = connect_or_start_at(
            &path,
            || panic!("must not start a server"),
            Duration::from_secs(1),
            AttachTo::Default,
            None,
            ClientEnv::default(),
            no_repaint(),
            no_trace(),
        )
        .unwrap();
        wait_for(&c, "Closed", |s| *s == ConnState::Closed);
        server.join().unwrap();
    }

    #[test]
    fn starts_the_server_once_and_retries_until_it_listens() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("s.sock");
        let started = Arc::new(AtomicUsize::new(0));
        let (flag, p) = (Arc::clone(&started), path.clone());
        let server = Arc::new(Mutex::new(None));
        let slot = Arc::clone(&server);
        let c = connect_or_start_at(
            &path,
            move || {
                flag.fetch_add(1, Ordering::SeqCst);
                // The "server" takes a moment to come up.
                *lock(&slot) = Some(thread::spawn(move || {
                    thread::sleep(Duration::from_millis(150));
                    serve_once(&p).join().unwrap();
                }));
                Ok(())
            },
            Duration::from_secs(3),
            AttachTo::Default,
            None,
            ClientEnv::default(),
            no_repaint(),
            no_trace(),
        )
        .unwrap();
        wait_for(&c, "Ready or Closed", |s| {
            matches!(s, ConnState::Ready | ConnState::Closed)
        });
        assert_eq!(started.load(Ordering::SeqCst), 1);
        let handle = lock(&server).take().unwrap();
        handle.join().unwrap();
    }

    /// A one-shot server that reports the `Attach` its client sent.
    fn serve_once_reporting_attach(path: &Path) -> thread::JoinHandle<AttachTo> {
        let listener = jetty_platform::listen_at(path).expect("listen");
        thread::spawn(move || {
            let stream = jetty_platform::accept(&listener).expect("accept");
            let mut reader = FrameReader::new(SharedStream(Arc::new(stream)));
            let mut read = || reader.read_msg::<ClientMsg>().expect("read").expect("msg");
            assert!(matches!(read(), ClientMsg::Hello { .. }));
            let ClientMsg::Attach { to, .. } = read() else {
                panic!("no Attach");
            };
            let stream = Arc::clone(&reader.get_ref().0);
            write_msg(&mut &*stream, &welcome()).expect("welcome");
            write_msg(&mut &*stream, &ServerMsg::WindowClosed).expect("closed");
            to
        })
    }

    #[test]
    fn an_overview_attach_that_starts_the_server_attaches_by_default() {
        // A running server: the window has no workspace.
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("s.sock");
        let server = serve_once_reporting_attach(&path);
        let c = connect_or_start_at(
            &path,
            || panic!("must not start a server"),
            Duration::from_secs(1),
            AttachTo::Overview,
            None,
            ClientEnv::default(),
            no_repaint(),
            no_trace(),
        )
        .unwrap();
        assert_eq!(server.join().unwrap(), AttachTo::Overview);
        assert_eq!(c.attach(), &AttachTo::Overview);
        drop(c);

        // No server: it is started, and the window attaches by default (R25).
        let path = dir.path().join("t.sock");
        let server = Arc::new(Mutex::new(None));
        let (slot, p) = (Arc::clone(&server), path.clone());
        let c = connect_or_start_at(
            &path,
            move || {
                *lock(&slot) = Some(serve_once_reporting_attach(&p));
                Ok(())
            },
            Duration::from_secs(3),
            AttachTo::Overview,
            None,
            ClientEnv::default(),
            no_repaint(),
            no_trace(),
        )
        .unwrap();
        let handle = lock(&server).take().unwrap();
        assert_eq!(handle.join().unwrap(), AttachTo::Default);
        assert_eq!(c.attach(), &AttachTo::Default, "what the app reads");
        drop(c);
        // Other attaches are kept when the server is started.
        assert_eq!(
            attach_after_start(AttachTo::Workspace(3.into())),
            AttachTo::Workspace(3.into())
        );
        assert_eq!(
            attach_after_start(AttachTo::NewWorkspace { cwd_from: None }),
            AttachTo::NewWorkspace { cwd_from: None }
        );
    }

    #[test]
    fn gives_up_when_the_server_never_appears() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("none.sock");
        let t0 = Instant::now();
        let r = connect_or_start_at(
            &path,
            || Ok(()),
            Duration::from_millis(300),
            AttachTo::Default,
            None,
            ClientEnv::default(),
            no_repaint(),
            no_trace(),
        );
        assert!(matches!(r, Err(UiError::Connect(_))));
        assert!(t0.elapsed() >= Duration::from_millis(300));
        assert!(t0.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn a_failing_start_is_reported() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("none.sock");
        let r = connect_or_start_at(
            &path,
            || Err(io::Error::other("no binary")),
            Duration::from_millis(300),
            AttachTo::Default,
            None,
            ClientEnv::default(),
            no_repaint(),
            no_trace(),
        );
        assert!(matches!(r, Err(UiError::StartServer(_))));
    }
}
