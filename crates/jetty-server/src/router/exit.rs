//! How the router lets go of its listener and its connections.
//!
//! Once the router decides to exit (no terminals and no clients, a
//! shutdown, or a panic no terminal is blamed for), it stops listening
//! before it closes any window: no window is welcomed by a server that will
//! not serve it, and a launch can start a new server on the same socket
//! path. A closing window gets its last message, and a watchdog cuts a
//! client that stopped reading.

use std::io;
use std::thread;
use std::time::Duration;

use jetty_core::WindowId;
use jetty_protocol::ServerMsg;

use super::Router;
use crate::client::ClientLink;

/// How long a closing client gets to read its last message before the
/// connection is cut.
const CLOSE_GRACE: Duration = Duration::from_secs(2);

/// Starts a named thread running `f`: [`spawn_thread`] in production; a
/// test injects its failure.
pub(super) type SpawnThread = fn(String, Box<dyn FnOnce() + Send>) -> io::Result<()>;

/// Starts a named, detached thread running `f`.
pub(super) fn spawn_thread(name: String, f: Box<dyn FnOnce() + Send>) -> io::Result<()> {
    thread::Builder::new().name(name).spawn(f).map(drop)
}

impl Router {
    /// The router has decided to exit: stops listening (see
    /// `Listening::stop`). Idempotent.
    pub(super) fn stop_listening(&mut self) {
        if let Some(l) = self.listening.as_mut() {
            l.stop();
        }
    }

    /// Tells a client (registered or refused) its window is closed and lets
    /// its session end the connection.
    pub(super) fn close_link(&mut self, w: WindowId, link: ClientLink) {
        self.close_link_with(w, link, ServerMsg::WindowClosed);
    }

    /// Sends a client `last` (`WindowClosed`, or `HandedOff` to a launch
    /// whose request another window carried out) and lets its session end
    /// the connection.
    pub(super) fn close_link_with(&mut self, w: WindowId, link: ClientLink, last: ServerMsg) {
        let ClientLink {
            out,
            stream,
            session,
            ..
        } = link;
        out.close(last);
        // A client that stopped reading would keep its session stuck in the
        // write: cut the connection after a grace period, or at once with no
        // watchdog, so the router's wait for the session stays bounded.
        let watched = stream.clone();
        let spawned = (self.spawn_watchdog)(
            format!("jetty-close-{}", w.get()),
            Box::new(move || {
                thread::sleep(CLOSE_GRACE);
                watched.shutdown();
            }),
        );
        if let Err(e) = spawned {
            tracing::warn!(error = %e, "could not start close watchdog; cutting the connection now");
            stream.shutdown();
        }
        self.closing.retain(|h| !h.is_finished());
        self.closing.push(session);
        tracing::info!(window = w.get(), "window closed");
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used)]

    use std::io::Read;
    use std::sync::Arc;

    use crossbeam_channel::bounded;
    use jetty_platform::{accept, connect_at, listen_at};
    use jetty_protocol::AttachTo;

    use super::*;
    use crate::QueueBudget;
    use crate::client::{SharedStream, outbox};
    use crate::damage::ClientDamage;

    /// Bounds a test's own wait, so a hang fails instead of stalling.
    const LIVENESS: Duration = Duration::from_secs(20);

    fn no_thread(_name: String, _f: Box<dyn FnOnce() + Send>) -> io::Result<()> {
        Err(io::Error::other("injected: no thread"))
    }

    /// The watchdog cannot start: the connection is cut at once, so the
    /// closing session (here stuck until its connection ends, as one
    /// writing to a client that stopped reading is) still ends and the
    /// router's wait for it is bounded.
    #[test]
    fn a_close_without_a_watchdog_cuts_the_connection() {
        let mut r = crate::router::test_support::router();
        r.spawn_watchdog = no_thread;
        let dir = tempfile::tempdir().expect("dir");
        let path = dir.path().join("s.sock");
        let listener = listen_at(&path).expect("listen");
        // Held open: the server side's read ends only when it is cut.
        let _client = connect_at(&path).expect("connect");
        let stream = SharedStream::new(accept(&listener).expect("accept"));
        let session = thread::spawn({
            let stream = stream.clone();
            move || {
                let mut byte = [0u8; 1];
                let _ = stream.get().read(&mut byte);
            }
        });
        let (out, _inbox) = outbox(QueueBudget::default());
        let w = WindowId::from(1);
        let link = ClientLink {
            window: w,
            out,
            damage: Arc::new(ClientDamage::new(bounded(1).0)),
            stream,
            attach: AttachTo::Default,
            launch: None,
            session,
        };

        r.close_link(w, link);

        let closing = std::mem::take(&mut r.closing);
        let (done_tx, done) = bounded(1);
        thread::spawn(move || {
            for h in closing {
                let _ = h.join();
            }
            let _ = done_tx.send(());
        });
        assert!(
            done.recv_timeout(LIVENESS).is_ok(),
            "the closing session never ended: the connection was not cut"
        );
    }
}
