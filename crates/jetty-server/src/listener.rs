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

use crossbeam_channel::{Receiver, RecvTimeoutError, Sender, bounded};
use jetty_core::WindowId;
use jetty_platform::{Listener, Stream, accept, peer_is_us, set_read_timeout};
use jetty_protocol::{
    ClientMsg, FrameReader, PROTO_VERSION, SUPPORTED_PROTOS, ServerMsg, pick_proto,
    validate_client_msg, write_msg,
};
use parking_lot::RwLock;

use crate::client::{self, QueueBudget, SharedStream};
use crate::latency::KeyStamps;
use crate::router::RouterMsg;

/// A client must complete the handshake (`Hello`, then `Attach`) within this
/// time in total, however slowly it sends.
pub(crate) const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(2);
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
}

impl Welcoming {
    fn new(wait: Duration) -> Self {
        Self {
            exiting: AtomicBool::new(false),
            fence: RwLock::new(()),
            wait,
        }
    }

    /// Runs `send` (the `Welcome` write) unless the server is exiting.
    fn welcome<R>(&self, send: impl FnOnce() -> R) -> Option<R> {
        let _fence = self.fence.read();
        if self.exiting.load(Ordering::Acquire) {
            return None;
        }
        Some(send())
    }

    fn is_exiting(&self) -> bool {
        self.exiting.load(Ordering::Acquire)
    }

    /// From now on no handshake sends `Welcome`. Waits for one being
    /// written, at most its wait (a `Welcome` fits an empty
    /// socket buffer, so the wait is short).
    fn close(&self) {
        self.exiting.store(true, Ordering::Release);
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
    shutdown: ShutdownListener,
}

impl Listening {
    /// Starts the accept thread on `listener`; `shutdown` is what
    /// [`stop`](Self::stop) wakes it with.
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
    ) -> io::Result<Self> {
        let listener = Arc::new(listener);
        let welcoming = Arc::new(Welcoming::new(WELCOME_STOP_WAIT));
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
            shutdown,
        })
    }

    /// Stops listening: no handshake sends `Welcome` from here on, the accept
    /// thread is woken and joined, and the listener is dropped (its socket
    /// file removed), so a new server can start on the same path.
    /// Idempotent. Every wait is bounded: if the listener cannot be shut
    /// down, or its accept thread does not end within [`ACCEPT_STOP_WAIT`],
    /// the thread is left running (not joined) and the listener is kept
    /// open, its file left for the next `listen_at` to replace.
    pub(crate) fn stop(&mut self) {
        let Some(listener) = self.listener.take() else {
            return;
        };
        self.welcoming.close();
        if let Err(e) = (self.shutdown)(&listener) {
            tracing::error!(error = %e, "could not stop the accept loop; leaving it running");
            keep_open(listener);
            return;
        }
        match self.ended.recv_timeout(ACCEPT_STOP_WAIT) {
            Ok(never) => match never {},
            Err(RecvTimeoutError::Disconnected) => {
                // The thread has ended: the join does not wait.
                if let Some(h) = self.accept.take()
                    && h.join().is_err()
                {
                    tracing::error!("the accept thread panicked");
                }
                // The last handle: this removes the socket file.
                drop(listener);
            }
            Err(RecvTimeoutError::Timeout) => {
                tracing::error!("the accept thread did not stop; leaving it running");
                keep_open(listener);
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

/// Checks the peer, expects `Hello` within [`HANDSHAKE_TIMEOUT`], answers
/// `Welcome` (none once the server is exiting) or `Incompatible`, expects
/// `Attach` within the same deadline, then hands the client to
/// [`client::start`]. Any failure drops the connection.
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
    shared.set_deadline(Some(Instant::now() + HANDSHAKE_TIMEOUT));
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
        let _ = write_msg(&mut writer, &reply);
        return;
    };
    let welcome = ServerMsg::Welcome {
        proto: chosen,
        server_version: SERVER_VERSION.into(),
    };
    match welcoming.welcome(|| write_msg(&mut writer, &welcome)) {
        None => {
            tracing::debug!("the server is exiting; no Welcome");
            return;
        }
        Some(Err(e)) => {
            tracing::debug!(error = %e, "could not send Welcome");
            return;
        }
        Some(Ok(())) => {}
    }
    let (to, launch) = match reader.read_msg::<ClientMsg>() {
        Ok(Some(msg)) => {
            if let Err(e) = validate_client_msg(&msg) {
                tracing::warn!(error = %e, "invalid message after Hello; closing the connection");
                return;
            }
            let ClientMsg::Attach { to, launch } = msg else {
                tracing::debug!("message after Hello was not Attach");
                return;
            };
            (to, launch)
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
        window, to, launch, &shared, reader, router, epoch, budget, latency,
    ) {
        tracing::warn!(error = %e, "could not start client threads");
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used)]

    use std::sync::atomic::AtomicBool;

    use super::*;

    #[test]
    fn no_welcome_once_closed_and_close_waits_for_one_being_written() {
        // A wait no test outlasts: `close` waits for the writer however
        // slowly it runs.
        let welcoming = Arc::new(Welcoming::new(Duration::from_secs(600)));
        assert_eq!(welcoming.welcome(|| 1), Some(1));

        // A `Welcome` being written when `close` starts.
        let written = Arc::new(AtomicBool::new(false));
        let (entered_tx, entered) = bounded(0);
        let (finish_tx, finish) = bounded::<()>(0);
        let writer = thread::spawn({
            let welcoming = Arc::clone(&welcoming);
            let written = Arc::clone(&written);
            move || {
                welcoming.welcome(|| {
                    entered_tx.send(()).expect("entered");
                    let _ = finish.recv();
                    written.store(true, Ordering::SeqCst);
                })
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

        assert_eq!(welcoming.welcome(|| 3), None, "welcomed after close");
        assert!(welcoming.is_exiting());
    }
}
