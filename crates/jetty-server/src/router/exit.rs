//! How the router lets go of its listener and its connections.
//!
//! Once the router decides to exit (no terminals and no clients, Quit All,
//! a shutdown, or a panic no terminal is blamed for), it stops listening
//! before it closes any window: no window is welcomed by a server that will
//! not serve it, and a launch can start a new server on the same socket
//! path. A closing window gets its last message, and a watchdog cuts a
//! client that stopped reading.
//!
//! A server is started for a client. One that no client reaches within its
//! wait (`ExitWaits::no_client`; its launch gave up or died) and that holds
//! no terminals exits the same way, rather than wait for ever.

use std::io;
use std::thread;
use std::time::{Duration, Instant};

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
    /// When the wait for a first client ends: `None` once one came, or for
    /// a wait too long to count.
    pub(super) fn no_client_wait(&self) -> Option<Instant> {
        if self.had_client {
            None
        } else {
            self.no_client_until
        }
    }

    /// No client came within the wait, and the server holds nothing: it
    /// exits.
    pub(super) fn nobody_came(&self) -> bool {
        self.no_client_wait().is_some_and(|at| Instant::now() >= at)
            && self.model.should_exit(self.clients.len())
    }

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

    use std::sync::Arc;

    use crossbeam_channel::bounded;
    use jetty_protocol::AttachTo;

    use super::*;
    use crate::router::test_support::{self, link};
    use crate::router::{Turn, Wake};

    /// Bounds a test's own wait, so a hang fails instead of stalling.
    const LIVENESS: Duration = Duration::from_secs(20);

    fn waits(no_client: Duration) -> crate::ExitWaits {
        crate::ExitWaits {
            no_client,
            ..crate::ExitWaits::default()
        }
    }

    fn turn(r: &mut Router) -> Turn {
        let mut poll = Instant::now() + LIVENESS;
        r.turn(Wake::Timeout, &mut None, &mut poll)
    }

    /// No client reached the server within its wait: its wait for a message
    /// ends, and it exits.
    #[test]
    fn a_router_no_client_reached_exits_once_its_wait_is_over() {
        let r =
            test_support::router_with(Arc::new(test_support::IdleSpawner), waits(Duration::ZERO));
        let (tx, rx) = bounded(1);
        thread::spawn(move || {
            let mut r = r;
            let woke = matches!(r.next(Instant::now() + LIVENESS * 2), Wake::Timeout);
            let _ = tx.send((woke, matches!(turn(&mut r), Turn::Exit)));
        });
        let (woke, exited) = rx.recv_timeout(LIVENESS).expect("the router's wait ended");
        assert!(woke, "woken by its timer");
        assert!(exited, "exited once nobody came");
    }

    /// Before its wait is over, a router no client reached keeps waiting.
    #[test]
    fn a_router_waits_for_its_first_client_until_its_wait_is_over() {
        let mut r =
            test_support::router_with(Arc::new(test_support::IdleSpawner), waits(LIVENESS * 30));
        assert!(matches!(turn(&mut r), Turn::Continue));
    }

    /// A window that attached keeps the server, and so do the terminals it
    /// leaves behind, though the wait for a first client is long over.
    #[test]
    fn a_client_that_came_keeps_the_server_after_the_wait() {
        let mut r =
            test_support::router_with(Arc::new(test_support::IdleSpawner), waits(Duration::ZERO));
        let w = WindowId::from(1);
        let (link, _guard) = link(w, AttachTo::Default);
        r.attach(link);
        assert_eq!(r.clients.len(), 1, "the window attached");
        assert!(
            r.no_client_until.is_some_and(|at| Instant::now() >= at),
            "the wait is over"
        );
        assert!(
            matches!(turn(&mut r), Turn::Continue),
            "kept with its window"
        );
        r.detach(w);
        assert!(!r.terms.is_empty(), "its terminal stays");
        assert!(
            matches!(turn(&mut r), Turn::Continue),
            "kept with its terminal"
        );
    }

    /// A server holding terminals is kept after the wait, even with no
    /// client counted (the model alone holds one here).
    #[test]
    fn terminals_keep_the_server_after_the_wait() {
        let mut r =
            test_support::router_with(Arc::new(test_support::IdleSpawner), waits(Duration::ZERO));
        let _ = r.model.attach_window(WindowId::from(1)).expect("attach");
        assert!(!r.had_client);
        assert!(matches!(turn(&mut r), Turn::Continue));
    }

    /// A store whose save says it started, then returns only once
    /// `released` is closed.
    struct HeldStore {
        entered: crossbeam_channel::Sender<()>,
        released: crossbeam_channel::Receiver<()>,
    }

    impl jetty_core::SessionStore for HeldStore {
        fn load(&self) -> Result<Vec<jetty_core::SessionRecord>, jetty_core::StoreError> {
            Ok(Vec::new())
        }
        fn save(&self, _items: &[jetty_core::SessionRecord]) -> Result<(), jetty_core::StoreError> {
            let _ = self.entered.send(());
            let _ = self.released.recv();
            Ok(())
        }
    }

    /// A router dropped before its exit path ran (a panic escaped it) stops
    /// listening before it waits for the store's last save.
    #[test]
    fn a_dropped_router_stops_listening_before_it_waits_for_the_store() {
        let (entered_tx, entered) = bounded(1);
        let (release, released) = bounded::<()>(0);
        let mut cfg = test_support::config();
        cfg.store = Box::new(HeldStore {
            entered: entered_tx,
            released,
        });
        let waits = crate::ExitWaits {
            store: LIVENESS * 30,
            ..crate::ExitWaits::default()
        };
        let mut r = test_support::router_of(cfg, waits);
        let dir = tempfile::tempdir().expect("dir");
        let path = dir.path().join("s.sock");
        let listener = jetty_platform::listen_at(&path).expect("listen");
        r.listening = Some(
            crate::listener::Listening::start(
                listener,
                crossbeam_channel::unbounded().0,
                Instant::now(),
                crate::QueueBudget::default(),
                Arc::new(crate::latency::KeyStamps::new(false)),
                jetty_platform::shutdown_listener,
            )
            .expect("listening"),
        );
        r.persist.save(Vec::new());
        entered.recv_timeout(LIVENESS).expect("the save started");

        let dropped = thread::spawn(move || drop(r));
        let deadline = Instant::now() + LIVENESS;
        let mut gone = !path.exists();
        while !gone && Instant::now() < deadline {
            // A polling interval, not a synchronisation point.
            thread::sleep(Duration::from_millis(10));
            gone = !path.exists();
        }
        // The store returns, so the drop ends whatever the order was.
        drop(release);
        let _ = dropped.join();
        assert!(
            gone,
            "still listening while the store's last save was awaited"
        );
    }

    thread_local! {
        /// The socket file a test watches, and whether it still existed at
        /// each window's close (see [`note_listening`]).
        static WATCHED: std::cell::RefCell<(Option<std::path::PathBuf>, Vec<bool>)> =
            const { std::cell::RefCell::new((None, Vec::new())) };
    }

    /// A watchdog seam that starts no watchdog and notes whether the watched
    /// socket file still existed: it runs as each window is closed, on the
    /// router's (here the test's) thread.
    #[allow(clippy::unnecessary_wraps)] // the `SpawnThread` seam's signature
    fn note_listening(_name: String, _f: Box<dyn FnOnce() + Send>) -> io::Result<()> {
        WATCHED.with(|w| {
            let mut w = w.borrow_mut();
            let listening = w.0.as_ref().is_some_and(|p| p.exists());
            w.1.push(listening);
        });
        Ok(())
    }

    /// Quit All from a window, or from an empty window with another window
    /// open: the router stops listening before it closes any window.
    #[test]
    fn quit_all_stops_listening_before_it_closes_any_window() {
        for from_empty in [false, true] {
            let mut r = test_support::router_with(
                Arc::new(test_support::IdleSpawner),
                crate::ExitWaits::default(),
            );
            r.spawn_watchdog = note_listening;
            let dir = tempfile::tempdir().expect("dir");
            let path = dir.path().join("s.sock");
            let listener = jetty_platform::listen_at(&path).expect("listen");
            r.listening = Some(
                crate::listener::Listening::start(
                    listener,
                    crossbeam_channel::unbounded().0,
                    Instant::now(),
                    crate::QueueBudget::default(),
                    Arc::new(crate::latency::KeyStamps::new(false)),
                    jetty_platform::shutdown_listener,
                )
                .expect("listening"),
            );
            WATCHED.with(|w| *w.borrow_mut() = (Some(path), Vec::new()));
            let (window, empty) = (WindowId::from(1), WindowId::from(2));
            let (link_w, _gw) = link(window, AttachTo::Default);
            r.attach(link_w);
            let (link_e, _ge) = link(empty, AttachTo::Overview);
            r.attach(link_e);
            let from = if from_empty { empty } else { window };

            let mut poll = Instant::now() + LIVENESS;
            let wake = Wake::Msg(crate::router::RouterMsg::FromClient(
                from,
                jetty_protocol::ClientMsg::QuitAll,
            ));
            let end = r.turn(wake, &mut None, &mut poll);

            assert!(matches!(end, Turn::Exit), "from_empty {from_empty}");
            let seen = WATCHED.with(|w| w.borrow().1.clone());
            assert_eq!(
                seen,
                [false],
                "from_empty {from_empty}: closed one window, while listening?"
            );
        }
    }

    fn no_thread(_name: String, _f: Box<dyn FnOnce() + Send>) -> io::Result<()> {
        Err(io::Error::other("injected: no thread"))
    }

    /// The watchdog cannot start: the connection is cut at once, so the
    /// closing session (here stuck until its connection ends, as one
    /// writing to a client that stopped reading is) still ends and the
    /// router's wait for it is bounded.
    #[test]
    fn a_close_without_a_watchdog_cuts_the_connection() {
        let mut r = test_support::router();
        r.spawn_watchdog = no_thread;
        let w = WindowId::from(1);
        let (link, _guard) = link(w, AttachTo::Default);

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
