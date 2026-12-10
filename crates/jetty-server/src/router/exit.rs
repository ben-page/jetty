//! How the router lets go of its listener and its connections.
//!
//! Once the router decides to exit (no terminals and no window or empty
//! window left, ADR-0035; Quit All,
//! a shutdown, or a panic no terminal is blamed for), it stops listening
//! before it closes any window: no window is welcomed by a server that will
//! not serve it, and a launch can start a new server on the same socket
//! path. A closing window gets its last message, and a watchdog cuts a
//! client that stopped reading.
//!
//! A handshake that sent `Welcome` before the stop still sends its window's
//! `Attach`, which the router no longer handles as a message: after the
//! stop it waits for those handshakes (each ends by its own deadline) and
//! closes each such window with `WindowClosed`, as it closes the others,
//! instead of leaving it to end-of-file. This covers every exit path,
//! including the natural one where the last window closed in the turn that
//! decided to exit. A handshake that had not sent `Welcome` by the stop
//! sends none: its client, already connected, sees end-of-file before
//! `Welcome` and its window shows that the server stopped, with Reconnect.
//! That is how a connection mid-handshake at the no-client deadline (below)
//! ends; the window between its connect and the stop is milliseconds
//! wide.
//!
//! A server is started for a client. One that no client reaches within its
//! wait (`ExitWaits::no_client`; its launch gave up or died) and that holds
//! no terminals exits the same way, rather than wait for ever.
//!
//! Each step after the exit decision (`Router::finish_exit`) runs even if
//! one before it panicked, so every terminal is still killed.

use std::io;
use std::thread;
use std::time::{Duration, Instant};

use crossbeam_channel::select;
use jetty_core::WindowId;
use jetty_protocol::ServerMsg;

use super::panics::contained;
use super::{Router, RouterMsg};
use crate::client::ClientLink;
use crate::listener::Listening;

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

    /// The connections that keep a server without terminals alive: every
    /// window, and every empty window showing only the Overview (ADR-0035:
    /// after a reboot `jetty --overview` shows Recently closed without a
    /// stray shell). Never the tray helper, which has no window to show, and
    /// no empty window once everything is ending (Quit All, a shutdown).
    pub(super) fn keeping_alive(&self) -> usize {
        let empty = if self.ending { 0 } else { self.empty_windows() };
        self.clients.len() + empty
    }

    /// The server holds nothing and nobody keeps it: it exits (once a client
    /// came, see `had_client`).
    pub(super) fn nothing_left(&self) -> bool {
        self.model.should_exit(self.keeping_alive())
    }

    /// No client came within the wait, and the server holds nothing: it
    /// exits.
    pub(super) fn nobody_came(&self) -> bool {
        self.no_client_wait().is_some_and(|at| Instant::now() >= at) && self.nothing_left()
    }

    /// The router has decided to exit: stops listening (see
    /// `Listening::stop`). Idempotent.
    pub(super) fn stop_listening(&mut self) {
        if let Some(l) = self.listening.as_mut() {
            l.stop();
        }
    }

    /// After the exit decision: stops listening, closes every window (those
    /// welcomed before the stop too), waits for the closing sessions, the
    /// last save (bounded) and kills every terminal. Each step is contained
    /// on its own (see `panics`), so a panic in one still runs the next:
    /// the terminals are killed whatever came before. `false` if a step
    /// panicked.
    pub(super) fn finish_exit(&mut self) -> bool {
        // Already done on the Quit All, shutdown and panic paths;
        // idempotent. A panic in it keeps the listener open (see
        // `Listening::stop`); the steps below read nothing of it but its
        // welcomed receiver, which `close` has let go of before the call
        // that can panic.
        let mut clean = contained("stopping listening", || self.stop_listening()).is_some();
        // A panic leaves a window welcomed before the stop unclosed (it gets
        // end-of-file) and the inbox unread: nothing reads it after this.
        clean &= contained("closing windows welcomed before the stop", || {
            self.close_welcomed();
        })
        .is_some();
        clean &= self.close_connections();
        // Only the closing sessions' handles are touched; a panic leaves
        // the rest unjoined, which the server's exit ends anyway.
        clean &= contained("waiting for closing windows", || {
            for h in self.closing.drain(..) {
                // Bounded: `close_link_with` arms a watchdog that shuts a
                // stuck client's socket down, or shuts it down at once.
                let _ = h.join();
            }
        })
        .is_some();
        // The final layouts: queued unless a restart or a panic froze them (ADR-0034).
        clean &= contained("saving the final layouts", || {
            if let Some(l) = self.layouts.finish(|| self.model.saved_layout()) {
                self.persist.save_layout(l);
            }
        })
        .is_some();
        // The last Recently closed list and layouts are on disk before the
        // server exits, unless the store does not finish within its wait. Only
        // the writer is touched; a panic leaves the save unawaited.
        clean &= contained("waiting for the last save", || self.persist.finish()).is_some();
        clean &= self.kill_terminals();
        clean
    }

    /// Kills every terminal the router holds and drops its handles. Sessions
    /// may share a handle, so dropping the router's copy need not be the
    /// last: every process is ended explicitly. Each kill is contained on
    /// its own: it touches only its own handle, so a panic in one still
    /// kills the rest. `false` if one panicked.
    fn kill_terminals(&mut self) -> bool {
        let mut clean = true;
        for h in self.terms.values() {
            clean &= contained("killing a terminal", || h.kill()).is_some();
        }
        // Every handle was told to end; a panic in a drop leaves the rest
        // to the server's exit.
        clean &= contained("dropping the terminals", || self.terms.clear()).is_some();
        clean
    }

    /// After the stop, closes with `WindowClosed` every window whose
    /// handshake sent `Welcome` before it: waits, at most its handshake
    /// wait (each such handshake gives up by then), until each has sent its
    /// `Attach` or given up (`Listening::welcomed`), then closes each
    /// `Attach` in the inbox. Every other message is dropped: the router
    /// handles none after its exit decision.
    pub(super) fn close_welcomed(&mut self) {
        if let Some(welcomed) = self.listening.as_ref().map(Listening::welcomed) {
            let deadline = Instant::now() + self.welcomed_wait;
            loop {
                // `default` fires only while nothing is ready: a busy inbox
                // would hold the router past the wait without this check.
                if Instant::now() >= deadline {
                    tracing::warn!("a welcomed handshake did not finish in time; going on");
                    break;
                }
                select! {
                    recv(self.rx) -> m => match m {
                        Ok(m) => self.close_attach(m),
                        // Cannot happen: the router holds senders of its inbox.
                        Err(_) => break,
                    },
                    // Disconnected (nothing is ever sent): every welcomed
                    // handshake is done, its `Attach` sent first.
                    recv(welcomed) -> _ => break,
                    // Checked at the top of the loop.
                    default(deadline.saturating_duration_since(Instant::now())) => {}
                }
            }
        }
        // What is queued now holds every `Attach` sent before the wait
        // ended; counted first, so a client still sending cannot keep the
        // router here.
        for _ in 0..self.rx.len() {
            match self.rx.try_recv() {
                Ok(m) => self.close_attach(m),
                Err(_) => break,
            }
        }
    }

    /// Closes the window of an `Attach` that arrived after the exit
    /// decision; drops any other message.
    fn close_attach(&mut self, msg: RouterMsg) {
        if let RouterMsg::Attach(link) = msg {
            let w = link.window;
            tracing::info!(
                window = w.get(),
                "closing a window welcomed before the exit"
            );
            self.close_link(w, link);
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
    use crate::router::test_support::{self, LIVENESS, link};
    use crate::router::{Turn, Wake};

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
                crate::HANDSHAKE_TIMEOUT,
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
                    crate::HANDSHAKE_TIMEOUT,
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

    fn panicking_shutdown(_listener: &jetty_platform::Listener) -> io::Result<()> {
        panic!("injected: stopping the accept loop panicked")
    }

    /// Steps after the exit decision panic (stopping the listener, standing
    /// in for the last save, which has no seam; and each terminal's kill):
    /// the router still returns, reports the panic, and has told every
    /// terminal to end.
    #[test]
    fn a_panic_after_the_exit_decision_still_kills_every_terminal() {
        // No client comes and the model holds nothing: the first turn exits.
        let mut r =
            test_support::router_with(Arc::new(test_support::IdleSpawner), waits(Duration::ZERO));
        let mut kills = Vec::new();
        for t in 1..=2 {
            let (io, k) = test_support::kill_panicking();
            r.terms.insert(jetty_core::TerminalId::from(t), io);
            kills.push(k);
        }
        let dir = tempfile::tempdir().expect("dir");
        let listening = crate::listener::Listening::start(
            jetty_platform::listen_at(&dir.path().join("s.sock")).expect("listen"),
            crossbeam_channel::unbounded().0,
            Instant::now(),
            crate::QueueBudget::default(),
            Arc::new(crate::latency::KeyStamps::new(false)),
            panicking_shutdown,
            crate::HANDSHAKE_TIMEOUT,
        )
        .expect("listening");

        let (tx, rx) = bounded(1);
        thread::spawn(move || {
            let end = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| r.run(listening)));
            let _ = tx.send(end.is_ok_and(|e| e == crate::router::RouterEnd::Panicked));
        });
        let reported = rx.recv_timeout(LIVENESS).expect("the router returned");

        let killed: Vec<usize> = kills
            .iter()
            .map(|k| k.load(std::sync::atomic::Ordering::SeqCst))
            .collect();
        assert_eq!(killed, [1, 1], "every terminal was told to end once");
        assert!(reported, "the router returned, reporting the panic");
    }

    /// A handshake that was welcomed and never sends `Attach` holds the
    /// exit's wait open, and the inbox never empties: the router still goes
    /// on once its wait is over.
    #[test]
    fn a_busy_inbox_does_not_hold_the_exit_past_its_wait() {
        let waits = crate::ExitWaits {
            handshake: Duration::ZERO,
            ..crate::ExitWaits::default()
        };
        let (mut r, inbox) = test_support::router_and_inbox(test_support::config(), waits);
        let dir = tempfile::tempdir().expect("dir");
        let path = dir.path().join("s.sock");
        r.listening = Some(
            crate::listener::Listening::start(
                jetty_platform::listen_at(&path).expect("listen"),
                crossbeam_channel::unbounded().0,
                Instant::now(),
                crate::QueueBudget::default(),
                Arc::new(crate::latency::KeyStamps::new(false)),
                jetty_platform::shutdown_listener,
                // Its handshakes outlast the test.
                LIVENESS * 30,
            )
            .expect("listening"),
        );
        // Welcomed, and never sends `Attach`.
        let late = jetty_platform::connect_at(&path).expect("connect");
        jetty_protocol::write_msg(
            &mut &late,
            &jetty_protocol::ClientMsg::Hello {
                proto: jetty_protocol::PROTO_VERSION,
                client_version: "test".into(),
            },
        )
        .expect("send Hello");
        assert!(
            matches!(
                jetty_protocol::FrameReader::new(&late).read_msg::<ServerMsg>(),
                Ok(Some(ServerMsg::Welcome { .. }))
            ),
            "welcomed"
        );
        r.stop_listening();
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let spam = thread::spawn({
            let stop = Arc::clone(&stop);
            move || {
                while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                    let _ = inbox.send(RouterMsg::ClientGone(WindowId::from(9)));
                    thread::yield_now();
                }
            }
        });

        let (tx, rx) = bounded(1);
        thread::spawn(move || {
            r.close_welcomed();
            let _ = tx.send(());
        });
        let returned = rx.recv_timeout(Duration::from_secs(5)).is_ok();
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        let _ = spam.join();
        assert!(returned, "a busy inbox held the router past its wait");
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
