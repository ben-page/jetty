//! The accept loop, the per-connection handshake, and stopping both.
//!
//! The accept loop only accepts: each connection gets its own handshake
//! thread, so a silent or slow peer can never delay another client. The
//! router stops listening ([`Listening::stop`]) as soon as it decides to
//! exit, before it closes any window.

use std::convert::Infallible;
use std::io;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, Sender, bounded};
use jetty_core::WindowId;
use jetty_platform::{Listener, Stream, accept, peer_is_us, set_read_timeout};
use jetty_protocol::{
    ClientMsg, FrameReader, PROTO_VERSION, SUPPORTED_PROTOS, ServerMsg, pick_proto,
    validate_client_msg, write_msg,
};
use parking_lot::{Mutex, RwLock};

use crate::client::{self, QueueBudget, SharedStream};
use crate::join::{Joined, join_within};
use crate::latency::KeyStamps;
use crate::router::RouterMsg;

/// A client must complete the handshake (`Hello`, then `Attach`) within this
/// time in total, however slowly it sends (`ExitWaits::handshake` in
/// production).
pub const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(2);
/// Pause after a failed `accept` (e.g. out of file descriptors).
const ACCEPT_BACKOFF: Duration = Duration::from_millis(50);
/// This server's version string.
const SERVER_VERSION: &str = env!("CARGO_PKG_VERSION");

/// How long [`Listening::stop`] waits for handshakes writing `Welcome`.
const WELCOME_STOP_WAIT: Duration = Duration::from_secs(1);
/// How long [`Listening::stop`] waits for the woken accept thread to end.
const ACCEPT_STOP_WAIT: Duration = Duration::from_secs(1);

/// Stops an accept loop: `shutdown_listener` in production; a test injects
/// its failure.
pub(crate) type ShutdownListener = fn(&Listener) -> io::Result<()>;

/// Whether handshakes may still send `Welcome`: once the server is exiting,
/// none does.
struct Welcoming {
    exiting: AtomicBool,
    /// Held (shared) by each handshake while it checks `exiting` and writes
    /// `Welcome`, so [`close`](Self::close) can wait for those in flight.
    fence: RwLock<()>,
    /// How long [`close`](Self::close) waits for them
    /// ([`WELCOME_STOP_WAIT`] in production).
    wait: Duration,
    /// How long a connection has for its whole handshake
    /// ([`HANDSHAKE_TIMEOUT`] in production).
    handshake: Duration,
    /// Cloned into each welcomed handshake ([`Welcomed`]); `None` once
    /// [`close`](Self::close) began. Its receiver
    /// ([`Listening::welcomed`]) then disconnects once every handshake
    /// welcomed before the close has handed its window to the router or
    /// given up.
    welcomed: Mutex<Option<Sender<Infallible>>>,
}

/// Held by a handshake from its `Welcome` until it has handed its window to
/// the router (`RouterMsg::Attach`) or given up (see [`Welcoming`]).
struct Welcomed {
    _held: Sender<Infallible>,
}

impl Welcoming {
    /// The fence's `wait` and each `handshake`'s deadline, and the receiver
    /// that disconnects once the server is exiting and every welcomed
    /// handshake is done.
    fn new(wait: Duration, handshake: Duration) -> (Self, Receiver<Infallible>) {
        let (tx, rx) = bounded::<Infallible>(0);
        let welcoming = Self {
            exiting: AtomicBool::new(false),
            fence: RwLock::new(()),
            wait,
            handshake,
            welcomed: Mutex::new(Some(tx)),
        };
        (welcoming, rx)
    }

    /// Runs `send` (the `Welcome` write) unless the server is exiting. The
    /// returned [`Welcomed`] is taken before `send`, under the fence and
    /// before [`close`](Self::close) drops the sender, so the welcomed
    /// receiver waits for it.
    fn welcome<R>(&self, send: impl FnOnce() -> R) -> Option<(R, Welcomed)> {
        let _fence = self.fence.read();
        if self.exiting.load(Ordering::Acquire) {
            return None;
        }
        // `None` once `close` began: no `Welcome` then either.
        let held = self.welcomed.lock().clone()?;
        Some((send(), Welcomed { _held: held }))
    }

    fn is_exiting(&self) -> bool {
        self.exiting.load(Ordering::Acquire)
    }

    /// From now on no handshake sends `Welcome`. Waits for one being
    /// written, at most its wait (a `Welcome` fits an empty
    /// socket buffer, so the wait is short).
    fn close(&self) {
        self.exiting.store(true, Ordering::Release);
        // Lets the welcomed receiver disconnect once the handshakes holding
        // a clone are done.
        drop(self.welcomed.lock().take());
        if self.fence.try_write_for(self.wait).is_none() {
            tracing::warn!("a handshake is still writing Welcome; going on");
        }
    }
}

/// The listener and its accept thread, until the router stops them.
///
/// Only [`stop`](Self::stop) drops the listener, which removes its socket
/// file by path: if the accept thread cannot be woken or joined, the
/// listener is kept open until the process exits instead, so the thread can
/// never drop it later and remove a newer server's file at the same path.
pub(crate) struct Listening {
    listener: Option<Arc<Listener>>,
    accept: Option<thread::JoinHandle<()>>,
    /// Disconnected once the accept thread has ended (nothing is ever sent).
    ended: Receiver<Infallible>,
    welcoming: Arc<Welcoming>,
    /// See [`welcomed`](Self::welcomed).
    welcomed: Receiver<Infallible>,
    shutdown: ShutdownListener,
    /// How long [`stop`](Self::stop) waits for the woken accept thread to
    /// end ([`ACCEPT_STOP_WAIT`] in production).
    accept_wait: Duration,
}

impl Listening {
    /// Starts the accept thread on `listener`; `shutdown` is what
    /// [`stop`](Self::stop) wakes it with, and each connection has
    /// `handshake` for its whole handshake.
    ///
    /// # Errors
    /// The thread could not be started (the listener is dropped).
    pub(crate) fn start(
        listener: Listener,
        router: Sender<RouterMsg>,
        epoch: Instant,
        budget: QueueBudget,
        latency: Arc<KeyStamps>,
        shutdown: ShutdownListener,
        handshake: Duration,
    ) -> io::Result<Self> {
        let listener = Arc::new(listener);
        let (welcoming, welcomed) = Welcoming::new(WELCOME_STOP_WAIT, handshake);
        let welcoming = Arc::new(welcoming);
        let (ended_tx, ended) = bounded::<Infallible>(0);
        let accept = thread::Builder::new().name("jetty-accept".into()).spawn({
            let listener = Arc::clone(&listener);
            let welcoming = Arc::clone(&welcoming);
            move || {
                // Dropped after this thread's handle on the listener: a
                // closure's captures drop after its body's locals, so the
                // listener is rebound below this.
                let _ended = ended_tx;
                let listener = listener;
                accept_loop(&listener, &router, &welcoming, epoch, budget, &latency);
            }
        })?;
        Ok(Self {
            listener: Some(listener),
            accept: Some(accept),
            ended,
            welcoming,
            welcomed,
            shutdown,
            accept_wait: ACCEPT_STOP_WAIT,
        })
    }

    /// A receiver that disconnects (nothing is ever sent) once listening
    /// has stopped and every handshake that sent `Welcome` before the stop
    /// has sent its window to the router (`RouterMsg::Attach`) or given up:
    /// each gives up by its deadline (its `handshake` wait).
    pub(crate) fn welcomed(&self) -> Receiver<Infallible> {
        self.welcomed.clone()
    }

    /// Stops listening: no handshake sends `Welcome` from here on, the accept
    /// thread is woken and joined, and the listener is dropped (its socket
    /// file removed), so a new server can start on the same path.
    /// Idempotent. Every wait is bounded: if the listener cannot be shut
    /// down, or its accept thread does not end within its wait
    /// ([`ACCEPT_STOP_WAIT`]), the thread is left running (not joined) and
    /// the listener is kept open, its file left for the next `listen_at` to
    /// replace.
    /// A panic in the shutdown call keeps the listener open too, and goes
    /// on.
    pub(crate) fn stop(&mut self) {
        let Some(listener) = self.listener.take() else {
            return;
        };
        let held = KeptUnlessReleased(Some(listener));
        self.welcoming.close();
        if let Err(e) = held.0.as_deref().map_or(Ok(()), self.shutdown) {
            tracing::error!(error = %e, "could not stop the accept loop; leaving it running");
            held.keep_open();
            return;
        }
        match join_within(&self.ended, self.accept.take(), self.accept_wait) {
            Joined::Ended { panicked } => {
                if panicked {
                    tracing::error!("the accept thread panicked");
                }
                // The last handle: this removes the socket file.
                drop(held.release());
            }
            Joined::TimedOut => {
                tracing::error!("the accept thread did not stop; leaving it running");
                held.keep_open();
            }
        }
    }
}

impl Drop for Listening {
    /// A router that never stopped listening (it panicked past its
    /// containment, or never started) still stops here.
    fn drop(&mut self) {
        self.stop();
    }
}

/// [`Listening::stop`]'s handle on the listener. Dropped without
/// [`release`](Self::release), which only a panic unwinding `stop` does (in
/// the shutdown call), it keeps the listener open ([`keep_open`]), as a
/// failed shutdown does: else the accept thread could hold the last handle
/// and remove a newer server's socket file when it ends.
struct KeptUnlessReleased(Option<Arc<Listener>>);

impl KeptUnlessReleased {
    /// The handle, for `stop` to drop.
    fn release(mut self) -> Option<Arc<Listener>> {
        self.0.take()
    }

    /// Keeps the listener open until the process exits.
    fn keep_open(self) {
        if let Some(l) = self.release() {
            keep_open(l);
        }
    }
}

impl Drop for KeptUnlessReleased {
    fn drop(&mut self) {
        if let Some(l) = self.0.take() {
            if thread::panicking() {
                tracing::error!("stopping the accept loop panicked; leaving it running");
            }
            keep_open(l);
        }
    }
}

/// Keeps `listener` open until the process exits. Its drop removes the
/// socket file by path, with no check that the file is still its own:
/// dropped later by an accept thread that outlived the stop, it could remove
/// a newer server's file. The stale file it leaves is replaced by the next
/// `listen_at`, which finds that nothing answers on it.
fn keep_open(listener: Arc<Listener>) {
    std::mem::forget(listener);
}

/// Accepts connections until the server is exiting and the listener is shut
/// down. Each connection is assigned the next window id.
fn accept_loop(
    listener: &Listener,
    router: &Sender<RouterMsg>,
    welcoming: &Arc<Welcoming>,
    epoch: Instant,
    budget: QueueBudget,
    latency: &Arc<KeyStamps>,
) {
    let _span = tracing::info_span!("accept").entered();
    let mut last_window = 0u64;
    loop {
        let conn = accept(listener);
        if welcoming.is_exiting() {
            break;
        }
        match conn {
            Ok(stream) => {
                last_window += 1;
                let window = WindowId::from(last_window);
                let router = router.clone();
                let latency = Arc::clone(latency);
                let welcoming = Arc::clone(welcoming);
                let spawned = thread::Builder::new()
                    .name(format!("jetty-hello-{last_window}"))
                    .spawn(move || {
                        handshake(window, stream, &router, &welcoming, epoch, budget, latency);
                    });
                if let Err(e) = spawned {
                    tracing::warn!(error = %e, "no handshake thread; connection dropped");
                }
            }
            Err(e) => {
                tracing::warn!(error = %e, "accept failed");
                thread::sleep(ACCEPT_BACKOFF);
            }
        }
    }
}

/// Checks the peer, expects `Hello` within its handshake wait
/// ([`HANDSHAKE_TIMEOUT`]), answers
/// `Welcome` (none once the server is exiting) or `Incompatible` (then
/// [`drain_then_close`]), expects `Attach` within the same deadline, then
/// hands the client to [`client::start`]. Any failure drops the connection.
fn handshake(
    window: WindowId,
    stream: Stream,
    router: &Sender<RouterMsg>,
    welcoming: &Welcoming,
    epoch: Instant,
    budget: QueueBudget,
    latency: Arc<KeyStamps>,
) {
    let _span = tracing::info_span!("client", window = window.get()).entered();
    if !peer_is_us(&stream) {
        tracing::warn!("refused a connection from another user");
        return;
    }
    let shared = SharedStream::new(stream);
    // One deadline for the whole handshake: every read, however it is
    // split, ends by then.
    shared.set_deadline(Some(Instant::now() + welcoming.handshake));
    let mut reader = FrameReader::new(shared.clone());
    let mut writer = shared.clone();
    let hello = match reader.read_msg::<ClientMsg>() {
        Ok(Some(m)) => m,
        Ok(None) => return,
        Err(e) => {
            tracing::debug!(error = %e, "handshake failed");
            return;
        }
    };
    let ClientMsg::Hello { proto, .. } = &hello else {
        tracing::debug!("first message was not Hello");
        return;
    };
    if let Err(e) = validate_client_msg(&hello) {
        tracing::debug!(error = %e, "invalid Hello");
        return;
    }
    let Some(chosen) = pick_proto(SUPPORTED_PROTOS, *proto) else {
        tracing::info!(client_proto = proto, "incompatible client");
        let reply = ServerMsg::Incompatible {
            server_proto: PROTO_VERSION,
            server_version: SERVER_VERSION.into(),
        };
        match write_msg(&mut writer, &reply) {
            Ok(()) => drain_then_close(shared),
            Err(e) => tracing::debug!(error = %e, "could not send Incompatible"),
        }
        return;
    };
    let welcome = ServerMsg::Welcome {
        proto: chosen,
        server_version: SERVER_VERSION.into(),
    };
    // Held until this handshake returns: by then its window is with the
    // router, or it gave up (see `Listening::welcomed`).
    let _welcomed = match welcoming.welcome(|| write_msg(&mut writer, &welcome)) {
        None => {
            tracing::debug!("the server is exiting; no Welcome");
            return;
        }
        Some((Err(e), _)) => {
            tracing::debug!(error = %e, "could not send Welcome");
            return;
        }
        Some((Ok(()), welcomed)) => welcomed,
    };
    let (to, launch, session_bus) = match reader.read_msg::<ClientMsg>() {
        Ok(Some(msg)) => {
            if let Err(e) = validate_client_msg(&msg) {
                tracing::warn!(error = %e, "invalid message after Hello; closing the connection");
                return;
            }
            let ClientMsg::Attach { to, launch, env } = msg else {
                tracing::debug!("message after Hello was not Attach");
                return;
            };
            (to, launch, env.session_bus)
        }
        Ok(None) => return,
        Err(e) => {
            tracing::debug!(error = %e, "handshake failed waiting for Attach");
            return;
        }
    };
    shared.set_deadline(None);
    if let Err(e) = set_read_timeout(shared.get(), None) {
        tracing::debug!(error = %e, "could not clear the handshake timeout");
        return;
    }
    if let Err(e) = client::start(
        window,
        to,
        launch,
        session_bus,
        &shared,
        reader,
        router,
        epoch,
        budget,
        latency,
    ) {
        tracing::warn!(error = %e, "could not start client threads");
    }
}

/// Ends a refused handshake without losing its last message: half-closes
/// the connection, so the client reads the reply and then the end of the
/// stream, and discards what the client sends until it closes or the
/// handshake deadline passes (the reads are bounded by it), then drops it.
///
/// A client sends `Hello` and `Attach` back to back. Closed at once, the
/// connection could fail the client's write of `Attach` (a broken pipe), or
/// reset its read once it has the reply, as the `Attach` lay unread: the
/// client would report a hang-up instead of the refusal.
fn drain_then_close(shared: SharedStream) {
    if let Err(e) = shared.shutdown_write() {
        tracing::debug!(error = %e, "could not half-close a refused connection");
        return;
    }
    let mut from_client = shared;
    if let Err(e) = io::copy(&mut from_client, &mut io::sink()) {
        tracing::debug!(error = %e, "a refused connection ended without its end of stream");
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used)]

    use std::sync::atomic::AtomicBool;

    use crossbeam_channel::{RecvTimeoutError, TryRecvError};

    use super::*;

    #[test]
    fn no_welcome_once_closed_and_close_waits_for_one_being_written() {
        // A wait no test outlasts: `close` waits for the writer however
        // slowly it runs.
        let (welcoming, _welcomed) = Welcoming::new(Duration::from_secs(600), HANDSHAKE_TIMEOUT);
        let welcoming = Arc::new(welcoming);
        assert_eq!(welcoming.welcome(|| 1).map(|(r, _)| r), Some(1));

        // A `Welcome` being written when `close` starts.
        let written = Arc::new(AtomicBool::new(false));
        let (entered_tx, entered) = bounded(0);
        let (finish_tx, finish) = bounded::<()>(0);
        let writer = thread::spawn({
            let welcoming = Arc::clone(&welcoming);
            let written = Arc::clone(&written);
            move || {
                welcoming
                    .welcome(|| {
                        entered_tx.send(()).expect("entered");
                        let _ = finish.recv();
                        written.store(true, Ordering::SeqCst);
                    })
                    .map(|(r, _)| r)
            }
        });
        entered.recv().expect("the writer is in its Welcome");
        let closer = thread::spawn({
            let welcoming = Arc::clone(&welcoming);
            let written = Arc::clone(&written);
            move || {
                welcoming.close();
                written.load(Ordering::SeqCst)
            }
        });
        // `close` has begun; the writer is still held in its `Welcome`.
        let deadline = Instant::now() + Duration::from_secs(20);
        while !welcoming.is_exiting() {
            assert!(Instant::now() < deadline, "close never began");
            thread::yield_now();
        }
        finish_tx.send(()).expect("finish");
        assert!(
            closer.join().expect("close"),
            "close returned while a Welcome was being written"
        );
        assert_eq!(writer.join().expect("writer"), Some(()));

        assert!(welcoming.welcome(|| 3).is_none(), "welcomed after close");
        assert!(welcoming.is_exiting());
    }

    /// The welcomed receiver disconnects only once the server is exiting
    /// and every handshake welcomed before that is done.
    #[test]
    fn the_welcomed_receiver_waits_for_every_welcomed_handshake() {
        let (welcoming, welcomed) = Welcoming::new(Duration::from_secs(600), HANDSHAKE_TIMEOUT);
        let ((), held) = welcoming.welcome(|| ()).expect("welcomed");
        welcoming.close();
        assert!(
            matches!(welcomed.try_recv(), Err(TryRecvError::Empty)),
            "disconnected while a welcomed handshake was still going"
        );
        drop(held);
        assert!(matches!(
            welcomed.try_recv(),
            Err(TryRecvError::Disconnected)
        ));
    }

    /// Reports success without waking the accept thread: as one that did
    /// not end within its wait.
    #[allow(clippy::unnecessary_wraps)] // the `ShutdownListener` seam's signature
    fn wake_nothing(_listener: &Listener) -> io::Result<()> {
        Ok(())
    }

    fn panicking_shutdown(_listener: &Listener) -> io::Result<()> {
        panic!("injected: the shutdown call panicked")
    }

    fn refuse(_listener: &Listener) -> io::Result<()> {
        Err(io::Error::other(
            "injected: the listener cannot be shut down",
        ))
    }

    /// The accept thread could not be stopped (`shutdown` fails or panics,
    /// or the thread does not end within its wait): `stop` returns (or its
    /// panic goes on), a new server takes the path, and when the old thread
    /// ends at last it does not remove the new server's socket file.
    fn an_accept_thread_that_outlives_the_stop_leaves_a_new_servers_file(
        shutdown: ShutdownListener,
    ) {
        let dir = tempfile::tempdir().expect("dir");
        let path = dir.path().join("s.sock");
        let mut l = Listening::start(
            jetty_platform::listen_at(&path).expect("listen"),
            crossbeam_channel::unbounded().0,
            Instant::now(),
            QueueBudget::default(),
            Arc::new(KeyStamps::new(false)),
            shutdown,
            HANDSHAKE_TIMEOUT,
        )
        .expect("listening");
        // Not waited for: the thread is still blocked in `accept`.
        l.accept_wait = Duration::ZERO;
        // To wake the thread later, as a late connection or error could.
        let old = Arc::clone(l.listener.as_ref().expect("listening"));
        let (stopped_tx, stopped) = bounded(1);
        thread::spawn(move || {
            // A panicking shutdown's panic goes on; the test still reads `l`.
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| l.stop()));
            let _ = stopped_tx.send(l);
        });
        let l = stopped
            .recv_timeout(Duration::from_secs(20))
            .expect("stop returned");

        // A new server finds the file stale and takes the path.
        std::fs::remove_file(&path).expect("remove the old file");
        let new = jetty_platform::listen_at(&path).expect("a new server listens");
        jetty_platform::shutdown_listener(&old).expect("wake the old accept thread");
        drop(old);
        assert!(
            matches!(
                l.ended.recv_timeout(Duration::from_secs(20)),
                Err(RecvTimeoutError::Disconnected)
            ),
            "the old accept thread ended"
        );

        assert!(
            path.exists(),
            "the old accept thread removed the new server's socket file"
        );
        let _c = jetty_platform::connect_at(&path).expect("connect to the new server");
        jetty_platform::accept(&new).expect("the new listener has the connection");
    }

    #[test]
    fn a_listener_that_cannot_be_shut_down_is_kept_open() {
        an_accept_thread_that_outlives_the_stop_leaves_a_new_servers_file(refuse);
    }

    #[test]
    fn a_shutdown_that_panics_keeps_the_listener_open() {
        an_accept_thread_that_outlives_the_stop_leaves_a_new_servers_file(panicking_shutdown);
    }

    #[test]
    fn an_accept_thread_that_does_not_stop_in_time_keeps_its_listener_open() {
        an_accept_thread_that_outlives_the_stop_leaves_a_new_servers_file(wake_nothing);
    }

    /// A refused client that holds its end open and sends nothing more is
    /// released at the handshake deadline: the drain is bounded by it.
    #[test]
    fn a_refused_client_that_never_closes_is_released_at_the_deadline() {
        // A wait that never fires on a loaded machine.
        const NEVER: Duration = Duration::from_secs(600);
        // Far longer than the 500 ms deadline, however loaded the machine.
        const RELEASED_WITHIN: Duration = Duration::from_secs(30);
        let dir = tempfile::tempdir().expect("dir");
        let path = dir.path().join("s.sock");
        let listener = jetty_platform::listen_at(&path).expect("listen");
        let client = jetty_platform::connect_at(&path).expect("connect");
        let stream = accept(&listener).expect("accept");
        // Written before the handshake starts, so its short deadline only
        // ends the drain.
        let hello = ClientMsg::Hello {
            proto: PROTO_VERSION - 1,
            client_version: "past".into(),
        };
        write_msg(&mut &client, &hello).expect("send Hello");
        let (welcoming, _welcomed) = Welcoming::new(NEVER, Duration::from_millis(500));
        let (router, _router_rx) = crossbeam_channel::unbounded();
        let (done_tx, done) = bounded(1);
        thread::spawn(move || {
            handshake(
                WindowId::from(1),
                stream,
                &router,
                &welcoming,
                Instant::now(),
                QueueBudget::default(),
                Arc::new(KeyStamps::new(false)),
            );
            let _ = done_tx.send(());
        });
        set_read_timeout(&client, Some(NEVER)).expect("timeout");
        let mut reader = FrameReader::new(&client);
        assert!(matches!(
            reader.read_msg::<ServerMsg>().expect("read the refusal"),
            Some(ServerMsg::Incompatible { .. })
        ));
        assert!(
            reader
                .read_msg::<ServerMsg>()
                .expect("read the end")
                .is_none()
        );
        // The client keeps its end open: the handshake returns all the same.
        done.recv_timeout(RELEASED_WITHIN)
            .expect("the drain outlived the handshake deadline");
        drop(client);
    }
}
