//! Panics on the router thread (standards §2: a panic in one terminal must
//! not take down the server). A panic while handling a message that names a
//! terminal the router holds stops that terminal: it is killed (its reader
//! then reports the exit as usual), every window is told once, and its later
//! events are dropped until that exit. Any other panic ends everything in
//! order and the router reports that it ended after a panic. A session that
//! panics on a terminal reports it (`RouterMsg::TermPanicked`), and the
//! terminal is stopped the same way.

use std::any::Any;
use std::panic::{self, AssertUnwindSafe};

use jetty_agents::AgentEvent;
use jetty_core::{ContextKey, TerminalId, WindowId};
use jetty_protocol::{ClientMsg, ServerMsg};

use super::{Router, RouterMsg, now_unix};

/// What every window is told when a terminal is stopped after a panic.
const STOPPED_NOTICE: &str = "A terminal stopped after an internal error.";

/// The terminal a message is blamed on when handling it panics.
#[derive(Clone, Copy, Debug)]
pub(super) struct Blame {
    pub(super) term: TerminalId,
    /// What the handling was, for the log.
    pub(super) what: &'static str,
    /// The message is the terminal's own (its output, its context answer,
    /// an agent event about it): dropped once the terminal is stopped.
    pub(super) event: bool,
    /// The window a client command came from, when its handler checks that
    /// the window can reach the terminal: a panic in it is blamed on the
    /// terminal only if the window can (a command the handler refuses never
    /// touches the terminal). `None` for the terminal's own messages and
    /// for commands that name a terminal in any workspace by design.
    pub(super) window: Option<WindowId>,
}

/// The terminal `msg` is blamed on if handling it panics, if any. A
/// terminal's exit is blamed on nobody: the router has already let go of
/// the terminal, so a panic there leaves state no kill can clean up.
pub(super) fn blamed(msg: &RouterMsg) -> Option<Blame> {
    let (term, what, event, window) = match msg {
        RouterMsg::TermEvents(t) => (*t, "terminal events", true, None),
        RouterMsg::Context(ContextKey::Terminal(t), _) => (*t, "context answer", true, None),
        RouterMsg::Agent(ev) => (agent_terminal(ev)?, "agent event", true, None),
        RouterMsg::FromClient(w, m) => (
            command_terminal(m)?,
            "client command",
            false,
            command_window(m, *w),
        ),
        // A report is the terminal's own: once it is stopped, later reports
        // (another session's, or the same terminal damaged again) are
        // dropped. A panic while stopping it stops it again, which is
        // idempotent.
        RouterMsg::TermPanicked(t, _) => (*t, "panic report", true, None),
        RouterMsg::TermExited(..)
        | RouterMsg::Context(ContextKey::Probe(_), _)
        | RouterMsg::Attach(_)
        | RouterMsg::ClientGone(_)
        | RouterMsg::HelperEnded(..) => return None,
    };
    Some(Blame {
        term,
        what,
        event,
        window,
    })
}

/// The terminal an agent event is about.
fn agent_terminal(ev: &AgentEvent) -> Option<TerminalId> {
    match ev {
        AgentEvent::Detected { terminal, .. }
        | AgentEvent::Ended { terminal }
        | AgentEvent::Title { terminal, .. }
        | AgentEvent::Session { terminal, .. }
        | AgentEvent::Activity { terminal, .. }
        | AgentEvent::ActivityReset { terminal }
        | AgentEvent::ConsentNeeded { terminal, .. } => Some(*terminal),
        AgentEvent::Notice(_) => None,
    }
}

/// The terminal a client command names in its `term`, unless the command
/// adds a terminal somewhere.
fn command_terminal(msg: &ClientMsg) -> Option<TerminalId> {
    // These add a terminal: a split spawns one, and a move puts the
    // terminal into another (maybe new) workspace. A panic may leave a
    // half-made terminal or model entry that killing the named terminal
    // does not clean up, and the named terminal's own emulator calls run
    // under `guarded_in`, so the panic is not its: blame nobody.
    if matches!(
        msg,
        ClientMsg::Split { .. } | ClientMsg::MoveTerminalToWorkspace { .. }
    ) {
        return None;
    }
    let term = match msg {
        ClientMsg::Input { term, .. }
        | ClientMsg::Paste { term, .. }
        | ClientMsg::Resize { term, .. }
        | ClientMsg::Scroll { term, .. }
        | ClientMsg::ScrollToBottom { term }
        | ClientMsg::Mouse { term, .. }
        | ClientMsg::SelectText { term, .. }
        | ClientMsg::CloseTerminal { term }
        | ClientMsg::Focus { term }
        | ClientMsg::SelectTextAbs { term, .. }
        | ClientMsg::MarkSeen { term }
        | ClientMsg::ActivityOutput { term, .. }
        | ClientMsg::Preview { term: Some(term) }
        | ClientMsg::Reveal { term, .. }
        | ClientMsg::SetAttention { term, .. }
        | ClientMsg::Key { term, .. }
        | ClientMsg::Text { term, .. }
        | ClientMsg::FocusReport { term, .. }
        | ClientMsg::SelectRange { term, .. }
        | ClientMsg::Span { term, .. }
        | ClientMsg::Search { term, .. }
        | ClientMsg::SearchVisible { term, .. }
        | ClientMsg::ScrollTo { term, .. }
        | ClientMsg::ScrollToOffset { term, .. }
        | ClientMsg::PromotePane { term }
        | ClientMsg::ReleasePreviewSize { term } => *term,
        // No terminal, or none it is about (a new tab's `cwd_from` only
        // lends a folder; `SetRatio` names two), or a newer variant.
        _ => return None,
    };
    Some(term.into())
}

/// `w`, for a command whose handler checks that window `w` can reach the
/// terminal it names (`owned`, `shown_to` or `Reach::*`). `None` for the
/// commands that name a terminal in any workspace by design (a row's
/// `CloseTerminal`, `SetAttention`, `Reveal`, `Preview`, `ReleasePreviewSize`)
/// or act on the window's workspace through the model (`Focus`,
/// `PromotePane`) or touch no terminal (`SelectTextAbs`): their panics keep
/// the blame on the named terminal.
fn command_window(msg: &ClientMsg, w: WindowId) -> Option<WindowId> {
    match msg {
        ClientMsg::Input { .. }
        | ClientMsg::Paste { .. }
        | ClientMsg::Resize { .. }
        | ClientMsg::Scroll { .. }
        | ClientMsg::ScrollToBottom { .. }
        | ClientMsg::Mouse { .. }
        | ClientMsg::SelectText { .. }
        | ClientMsg::MarkSeen { .. }
        | ClientMsg::ActivityOutput { .. }
        | ClientMsg::Key { .. }
        | ClientMsg::Text { .. }
        | ClientMsg::FocusReport { .. }
        | ClientMsg::SelectRange { .. }
        | ClientMsg::Span { .. }
        | ClientMsg::Search { .. }
        | ClientMsg::SearchVisible { .. }
        | ClientMsg::ScrollTo { .. }
        | ClientMsg::ScrollToOffset { .. } => Some(w),
        _ => None,
    }
}

/// A panic's message, when it carries one.
pub(crate) fn panic_text(panic: &(dyn Any + Send)) -> &str {
    panic
        .downcast_ref::<&'static str>()
        .copied()
        .or_else(|| panic.downcast_ref::<String>().map(String::as_str))
        .unwrap_or("(no message)")
}

/// Runs `f`, containing a panic in it: logged at `error` with `what`. `None`
/// if it panicked. The caller states why the state a panic leaves is safe
/// to touch afterwards.
pub(super) fn contained<R>(what: &'static str, f: impl FnOnce() -> R) -> Option<R> {
    match panic::catch_unwind(AssertUnwindSafe(f)) {
        Ok(r) => Some(r),
        Err(p) => {
            tracing::error!(what, panic = panic_text(&*p), "the router panicked");
            None
        }
    }
}

impl Router {
    /// Whether `blame` names a message to drop: the event of a terminal
    /// stopped after a panic.
    pub(super) fn dropped(&self, blame: Option<Blame>) -> bool {
        blame.is_some_and(|b| b.event && self.stopped.contains(&b.term))
    }

    /// Drops a message [`dropped`](Self::dropped) names. An events wake
    /// takes its terminal's slot and drops what it held.
    pub(super) fn discard(&mut self, msg: &RouterMsg) {
        if let RouterMsg::TermEvents(t) = msg {
            self.pending.take(*t, &mut self.taken);
            self.taken.clear();
        }
    }

    /// After a panic in a loop turn: contains it ([`contain`](Self::contain))
    /// and returns `true` (the router goes on), or stops listening, ends
    /// everything ([`end_after_panic`](Self::end_after_panic)) and returns
    /// `false`. A panic while containing ends everything too.
    pub(super) fn after_panic(&mut self, blame: Option<Blame>, panic: &(dyn Any + Send)) -> bool {
        // Stopping the blamed terminal tells every window, and a window whose
        // queue refuses is detached through `apply`: the machinery the first
        // panic may have left half-changed. A panic there is treated as one
        // no terminal is blamed for: what it leaves is only read, to record
        // and close, by `end_after_panic`, whose steps are contained.
        if contained("containing a panic", || self.contain(blame, panic)) == Some(true) {
            return true;
        }
        // Before anything is closed (see `exit`). A panic in it keeps the
        // listener open (see `Listening::stop`) and touches nothing else, so
        // ending everything still runs on what the first panic left.
        contained("stopping listening after a panic", || self.stop_listening());
        self.end_after_panic();
        false
    }

    /// After a panic in a loop turn: with `blame` naming a terminal the
    /// router still holds, stops it and returns `true` (the router goes on).
    /// Otherwise returns `false`: the model cannot be trusted, and the
    /// caller ends everything ([`end_after_panic`](Self::end_after_panic)).
    pub(super) fn contain(&mut self, blame: Option<Blame>, panic: &(dyn Any + Send)) -> bool {
        let text = panic_text(panic);
        match blame {
            // A command whose handler checks reach (`b.window`) naming a
            // terminal its window cannot reach is refused there, so a panic
            // handling it is the window's code's, not the terminal's.
            Some(b)
                if self.terms.contains_key(&b.term)
                    && b.window.is_none_or(|w| self.shown_to(w, b.term).is_some()) =>
            {
                self.stop_after_panic(b.term, b.what, text);
                true
            }
            _ => {
                tracing::error!(
                    panic = text,
                    "the router panicked with no terminal to blame; ending everything"
                );
                false
            }
        }
    }

    /// Stops terminal `t` after a panic in `what`: logs it at `error`,
    /// kills the terminal (its reader then reports the exit as usual), tells
    /// every window once per terminal, and drops its later events until
    /// that exit.
    pub(super) fn stop_after_panic(&mut self, t: TerminalId, what: &'static str, panic: &str) {
        tracing::error!(
            terminal = t.get(),
            what,
            panic,
            "a terminal panicked; stopping it"
        );
        if let Some(h) = self.terms.get(&t) {
            h.kill();
        }
        if self.stopped.insert(t) {
            self.broadcast(&ServerMsg::Notice {
                text: STOPPED_NOTICE.to_owned(),
            });
        }
    }

    /// A report that work on terminal `t` off the router thread (`what`)
    /// panicked: stops it as [`stop_after_panic`](Self::stop_after_panic)
    /// does. A report for a terminal that has exited, or one already
    /// stopped, does nothing: there is nothing left to kill, and every window
    /// was told once.
    pub(super) fn term_panicked(&mut self, t: TerminalId, what: &'static str) {
        if self.terms.contains_key(&t) && !self.stopped.contains(&t) {
            self.stop_after_panic(t, what, "(logged by the thread that panicked)");
        }
    }

    /// Ends everything after a panic no terminal could be blamed for, as
    /// Quit and End Everything does, then closes every window still open.
    /// Each step is contained on its own, so a panic in one still leaves
    /// windows told `WindowClosed`; `run` then flushes the store and kills
    /// every terminal.
    pub(super) fn end_after_panic(&mut self) {
        // The model cannot be trusted: the layouts last saved are the ones the next server restores, as after a
        // crash.
        self.layouts.abandon();
        // The model may be mid-change; ending everything only reads it to
        // record sessions and to list what to close, which is the best that
        // can be kept of it. A second panic here is contained like the first.
        let ended = contained("ending everything after a panic", || {
            let fx = self.end_everything(now_unix());
            self.apply(fx);
        });
        if ended.is_none() {
            // Recently closed as the model holds it, if its save was never
            // applied. Contained like the step before it: a panic here (the
            // list mid-change) only loses this save, and the windows below
            // are still closed.
            contained("saving Recently closed after a panic", || {
                self.persist.save(self.model.recently_closed().to_vec());
            });
        }
        let windows: Vec<WindowId> = self.clients.keys().copied().collect();
        for w in windows {
            // Not `close_window`: its visibility bookkeeping (preview holds,
            // damage routing, the status board) runs before `WindowClosed`,
            // and a panic there on the state this path exists for would drop
            // the link unclosed and leave the window hanging. The server is
            // ending, so the bookkeeping is skipped: the client leaves the map
            // and is told at once, and a panic leaves the next window to close.
            contained("closing a window after a panic", || {
                if let Some(c) = self.clients.remove(&w) {
                    self.close_link(w, c.link);
                }
            });
        }
    }

    /// The router's own connections closed, with a panic contained: `false`
    /// if one panicked. The terminals and the store are left to the caller.
    pub(super) fn close_connections(&mut self) -> bool {
        // Only the router's maps of connections are touched, and each
        // removal drops the entry before telling the connection.
        contained("closing the connections", || {
            let windows: Vec<WindowId> = self.clients.keys().copied().collect();
            for w in windows {
                self.remove_client(w);
            }
            self.close_observers();
        })
        .is_some()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::Ordering;

    use jetty_core::{TerminalContext, UnixSeconds};
    use jetty_protocol::{AttachTo, TerminalId as WireId};

    use super::*;
    use crate::router::{Wake, test_support};

    fn t(n: u64) -> TerminalId {
        TerminalId::from(n)
    }

    #[test]
    fn a_terminals_own_messages_blame_it_and_drop_once_it_stops() {
        for (i, msg) in [
            RouterMsg::TermEvents(t(3)),
            RouterMsg::Context(ContextKey::Terminal(t(3)), TerminalContext::default()),
            RouterMsg::Agent(AgentEvent::Ended { terminal: t(3) }),
        ]
        .into_iter()
        .enumerate()
        {
            let b = blamed(&msg).unwrap_or_else(|| panic!("message {i} names a terminal"));
            assert_eq!((b.term, b.event), (t(3), true), "message {i}");
        }
    }

    #[test]
    fn a_command_blames_its_term_but_is_never_dropped() {
        let msg = RouterMsg::FromClient(
            WindowId::from(1),
            ClientMsg::Resize {
                term: WireId::from(4),
                cols: 80,
                rows: 24,
            },
        );
        let b = blamed(&msg).unwrap_or_else(|| panic!("a resize names a terminal"));
        assert_eq!((b.term, b.event), (t(4), false));
    }

    #[test]
    fn exits_new_tabs_and_probes_blame_nobody() {
        for (i, msg) in [
            RouterMsg::TermExited(t(3), Some(0)),
            RouterMsg::Context(ContextKey::Probe(1), TerminalContext::default()),
            RouterMsg::FromClient(
                WindowId::from(1),
                ClientMsg::NewTab {
                    cwd_from: Some(WireId::from(3)),
                },
            ),
            RouterMsg::Agent(AgentEvent::Notice("x".to_owned())),
            RouterMsg::ClientGone(WindowId::from(1)),
        ]
        .into_iter()
        .enumerate()
        {
            assert!(blamed(&msg).is_none(), "message {i}");
        }
    }

    #[test]
    fn a_command_that_adds_a_terminal_blames_nobody() {
        let w = WindowId::from(1);
        for (i, msg) in [
            ClientMsg::Split {
                term: WireId::from(3),
                dir: jetty_protocol::SplitDir::Right,
            },
            ClientMsg::MoveTerminalToWorkspace {
                term: WireId::from(3),
                to: jetty_protocol::WorkspaceTarget::New,
            },
        ]
        .into_iter()
        .enumerate()
        {
            assert!(
                blamed(&RouterMsg::FromClient(w, msg)).is_none(),
                "message {i}"
            );
        }
    }

    #[test]
    fn a_stopped_terminals_events_are_dropped_until_its_exit() {
        let mut r = crate::router::test_support::router();
        let (ws, _) = r.model.attach_window(WindowId::from(1)).expect("attach");
        let term = r.model.workspace(ws).expect("workspace").terminals()[0];
        let mut poll = std::time::Instant::now() + std::time::Duration::from_secs(60);
        let titled = |r: &Router, s: &str| {
            let ev = vec![jetty_term::TermEvent::Title(s.to_owned())];
            assert!(r.pending.merge(term, ev), "the slot was empty");
            Wake::Msg(RouterMsg::TermEvents(term))
        };
        let title = |r: &Router| r.model.terminal(term).map(|i| i.title.clone());

        r.stopped.insert(term);
        let wake = titled(&r, "dropped");
        r.turn(wake, &mut None, &mut poll);
        assert_ne!(title(&r).as_deref(), Some("dropped"));
        // Its slot was taken and dropped: the next events wake again.
        let wake = titled(&r, "dropped too");
        r.turn(wake, &mut None, &mut poll);
        assert_ne!(title(&r).as_deref(), Some("dropped too"));

        // A slot left behind (none is, in the server) still goes at exit.
        assert!(r.pending.merge(term, vec![jetty_term::TermEvent::Bell]));
        r.turn(
            Wake::Msg(RouterMsg::TermExited(term, Some(0))),
            &mut None,
            &mut poll,
        );
        assert!(
            !r.stopped.contains(&term),
            "its exit is handled as any exit"
        );
        assert!(!r.pending.holds(term), "its slot goes with it");
    }

    #[test]
    fn a_live_terminals_events_are_applied() {
        let mut r = crate::router::test_support::router();
        let (ws, _) = r.model.attach_window(WindowId::from(1)).expect("attach");
        let term = r.model.workspace(ws).expect("workspace").terminals()[0];
        let mut poll = std::time::Instant::now() + std::time::Duration::from_secs(60);
        let ev = vec![jetty_term::TermEvent::Title("applied".to_owned())];
        assert!(r.pending.merge(term, ev));
        r.turn(Wake::Msg(RouterMsg::TermEvents(term)), &mut None, &mut poll);
        let title = r.model.terminal(term).map(|i| i.title.clone());
        assert_eq!(title.as_deref(), Some("applied"));
    }

    /// A terminal's reader merges its last events, then reports the exit
    /// (`ServerSink`): the inbox keeps that order, so the router applies the
    /// events before it removes the terminal and its slot, and what they
    /// said reaches the recently closed session.
    #[test]
    fn events_merged_before_an_exit_are_applied_before_it() {
        use crate::damage::ServerSink;
        use jetty_pty::TerminalSink;
        use jetty_term::TermEvent;

        let (mut r, tx) = crate::router::test_support::router_and_inbox(
            crate::router::test_support::config(),
            crate::ExitWaits::default(),
        );
        let (ws, _) = r.model.attach_window(WindowId::from(1)).expect("attach");
        let term = r.model.workspace(ws).expect("workspace").terminals()[0];
        let mut poll = std::time::Instant::now() + std::time::Duration::from_secs(60);

        let sink = ServerSink::new(Arc::default(), Arc::default(), Arc::clone(&r.pending), tx);
        let cwd = TermEvent::Cwd {
            host: String::new(),
            path: "/last/folder".to_owned(),
        };
        sink.events(term, vec![cwd]);
        sink.exited(term, Some(0));
        assert!(r.pending.holds(term));

        let mut woke = 0;
        while let Ok(m) = r.rx.try_recv() {
            woke += 1;
            r.turn(Wake::Msg(m), &mut None, &mut poll);
        }
        assert_eq!(woke, 2, "an events wake, then the exit");
        assert!(!r.pending.holds(term), "the exit removed the slot");
        assert!(r.model.terminal(term).is_none(), "the terminal ended");
        let closed = r.model.recently_closed();
        assert_eq!(closed.len(), 1);
        assert_eq!(closed[0].cwd.as_deref(), Some("/last/folder"));
    }

    /// A session reports a terminal whose snapshot panicked: stopped like a
    /// router-side panic, once, however many sessions report it.
    #[test]
    fn a_reported_terminal_is_killed_once() {
        use std::sync::atomic::Ordering;

        let mut r = crate::router::test_support::router();
        let mut poll = std::time::Instant::now() + std::time::Duration::from_secs(60);
        let (term, gone) = (t(5), t(6));
        let (io, kills) = crate::router::test_support::kill_counting();
        r.terms.insert(term, io);
        let report = |t| Wake::Msg(RouterMsg::TermPanicked(t, "snapshot"));

        r.turn(report(term), &mut None, &mut poll);
        assert_eq!(kills.load(Ordering::SeqCst), 1);
        assert!(r.stopped.contains(&term), "stopped, so told once");
        r.turn(report(term), &mut None, &mut poll);
        assert_eq!(
            kills.load(Ordering::SeqCst),
            1,
            "a second report kills nothing"
        );

        // A report that arrives after the terminal's exit: nothing to stop,
        // and nobody is told.
        r.turn(report(gone), &mut None, &mut poll);
        assert!(!r.stopped.contains(&gone));
    }

    /// `term_panicked` itself ignores a terminal already stopped (a report
    /// dropped on the way in never reaches it, so this calls it directly).
    #[test]
    fn term_panicked_does_not_stop_a_stopped_terminal_again() {
        use std::sync::atomic::Ordering;

        let mut r = crate::router::test_support::router();
        let term = t(5);
        let (io, kills) = crate::router::test_support::kill_counting();
        r.terms.insert(term, io);
        r.term_panicked(term, "snapshot");
        assert_eq!(kills.load(Ordering::SeqCst), 1);
        r.term_panicked(term, "query");
        assert_eq!(kills.load(Ordering::SeqCst), 1, "killed once");
    }

    /// The blamed terminal's stop panics too: its notice drops a window
    /// whose session ended, and that detach reads the terminal's folder
    /// (here, the panic). The second panic does not escape: everything is
    /// ended in order, the window closed and the session recorded.
    #[test]
    fn a_panic_while_containing_a_panic_ends_everything() {
        let spawner = Arc::new(test_support::CwdPanicSpawner::default());
        let arm = Arc::clone(&spawner.cwd);
        let mut r = test_support::router_with(spawner, crate::ExitWaits::default());
        let w = WindowId::from(1);
        let (link, mut guard) = test_support::link(w, AttachTo::Default);
        r.attach(link);
        let term = *r.terms.keys().next().expect("the window's terminal");
        guard.end_session();
        arm.store(true, Ordering::SeqCst);
        let blame = Some(Blame {
            term,
            what: "test",
            event: true,
            window: None,
        });
        let first: Box<dyn Any + Send> = Box::new("the first panic");

        let went_on = panic::catch_unwind(AssertUnwindSafe(|| r.after_panic(blame, &*first)));

        assert!(!arm.load(Ordering::SeqCst), "the second panic fired");
        let went_on = went_on.unwrap_or_else(|p| {
            panic!(
                "a panic while containing a panic escaped: {}",
                panic_text(&*p)
            )
        });
        assert!(!went_on, "the router ends");
        assert!(r.clients.is_empty(), "every window was closed");
        assert!(
            !r.model.recently_closed().is_empty(),
            "the session was recorded"
        );
    }

    fn panicking_shutdown(_listener: &jetty_platform::Listener) -> std::io::Result<()> {
        panic!("injected: stopping the accept loop panicked")
    }

    /// Stopping the listener after a panic panics too: the router still
    /// ends everything and closes every window, rather than the panic
    /// escaping past the exit's kills.
    #[test]
    fn a_panic_while_stopping_listening_after_a_panic_still_ends_everything() {
        let mut r = test_support::router_with(
            Arc::new(test_support::IdleSpawner),
            crate::ExitWaits::default(),
        );
        let dir = tempfile::tempdir().expect("dir");
        r.listening = Some(
            crate::listener::Listening::start(
                jetty_platform::listen_at(&dir.path().join("s.sock")).expect("listen"),
                crossbeam_channel::unbounded().0,
                std::time::Instant::now(),
                crate::QueueBudget::default(),
                Arc::new(crate::latency::KeyStamps::new(false)),
                panicking_shutdown,
                crate::HANDSHAKE_TIMEOUT,
            )
            .expect("listening"),
        );
        let (link, _guard) = test_support::link(WindowId::from(1), AttachTo::Default);
        r.attach(link);
        let first: Box<dyn Any + Send> = Box::new("the first panic");

        let went_on = panic::catch_unwind(AssertUnwindSafe(|| r.after_panic(None, &*first)));

        assert!(
            matches!(went_on, Ok(false)),
            "the panic escaped, or the router went on"
        );
        assert!(r.clients.is_empty(), "every window was closed");
    }

    /// Loads `recent`, and records every list saved.
    struct RecordingStore {
        recent: Vec<jetty_core::SessionRecord>,
        saved: Arc<parking_lot::Mutex<Vec<Vec<jetty_core::SessionRecord>>>>,
    }

    impl jetty_core::SessionStore for RecordingStore {
        fn load(&self) -> Result<Vec<jetty_core::SessionRecord>, jetty_core::StoreError> {
            Ok(self.recent.clone())
        }
        fn save(&self, items: &[jetty_core::SessionRecord]) -> Result<(), jetty_core::StoreError> {
            self.saved.lock().push(items.to_vec());
            Ok(())
        }
    }

    /// Ending everything after a panic panics too (it reads the
    /// terminal's folder, here the panic) before its save: Recently closed
    /// is still saved as the model holds it.
    #[test]
    fn a_panic_while_ending_everything_still_saves_recently_closed() {
        let recent = vec![jetty_core::SessionRecord {
            id: jetty_core::SessionId::from(7),
            cwd: None,
            title: "kept".to_owned(),
            closed_at_unix: UnixSeconds(1),
            last_command: None,
            agent: None,
            profile: None,
        }];
        let saved = Arc::default();
        let spawner = Arc::new(test_support::CwdPanicSpawner::default());
        let arm = Arc::clone(&spawner.cwd);
        let mut cfg = test_support::config();
        cfg.spawner = spawner;
        cfg.store = Box::new(RecordingStore {
            recent: recent.clone(),
            saved: Arc::clone(&saved),
        });
        let mut r = test_support::router_of(cfg, crate::ExitWaits::default());
        let (link, _guard) = test_support::link(WindowId::from(1), AttachTo::Default);
        r.attach(link);
        arm.store(true, Ordering::SeqCst);
        let first: Box<dyn Any + Send> = Box::new("the first panic");

        assert!(!r.after_panic(None, &*first), "the router ends");
        assert!(!arm.load(Ordering::SeqCst), "the second panic fired");
        r.persist.finish();

        assert_eq!(*saved.lock(), [recent], "Recently closed was not saved");
        assert!(r.clients.is_empty(), "every window was closed");
    }

    /// A panic in a command from a window that cannot reach the named
    /// terminal is the window's, not the terminal's: everything ends. The
    /// window that shows it blames and stops it.
    #[test]
    fn a_command_is_blamed_on_a_terminal_only_if_its_window_can_reach_it() {
        let msg = |w: u64, term: TerminalId| {
            RouterMsg::FromClient(
                WindowId::from(w),
                ClientMsg::Resize {
                    term: WireId::from(term.get()),
                    cols: 80,
                    rows: 24,
                },
            )
        };
        let panicked: Box<dyn Any + Send> = Box::new("handler");
        let setup = || {
            let spawner = Arc::new(test_support::CwdPanicSpawner::default());
            let mut r = test_support::router_with(spawner, crate::ExitWaits::default());
            let (la, ga) = test_support::link(WindowId::from(1), AttachTo::Default);
            let (lb, gb) = test_support::link(
                WindowId::from(2),
                AttachTo::NewWorkspace {
                    cwd_from: None,
                    name: None,
                },
            );
            r.attach(la);
            r.attach(lb);
            let term = r.clients[&WindowId::from(2)]
                .terms
                .first()
                .copied()
                .expect("window 2's terminal");
            (r, term, ga, gb)
        };

        let (mut r, term, _ga, _gb) = setup();
        let blame = blamed(&msg(1, term));
        assert!(!r.contain(blame, &*panicked), "window 1 cannot reach it");
        assert!(!r.stopped.contains(&term), "its terminal is not stopped");

        let (mut r, term, _ga, _gb) = setup();
        let blame = blamed(&msg(2, term));
        assert!(r.contain(blame, &*panicked), "window 2 shows it");
        assert!(r.stopped.contains(&term), "its terminal is stopped");
    }

    /// A command that names a terminal in any workspace by design (a row's
    /// close) keeps its blame whichever window sends it, and a window that
    /// only previews a terminal reaches it.
    #[test]
    fn cross_window_commands_and_previews_keep_their_blame() {
        let spawner = Arc::new(test_support::CwdPanicSpawner::default());
        let mut r = test_support::router_with(spawner, crate::ExitWaits::default());
        let (la, _ga) = test_support::link(WindowId::from(1), AttachTo::Default);
        let (lb, _gb) = test_support::link(
            WindowId::from(2),
            AttachTo::NewWorkspace {
                cwd_from: None,
                name: None,
            },
        );
        r.attach(la);
        r.attach(lb);
        let term = r.clients[&WindowId::from(2)]
            .terms
            .first()
            .copied()
            .expect("window 2's terminal");
        let panicked: Box<dyn Any + Send> = Box::new("handler");
        let from_1 = |m| RouterMsg::FromClient(WindowId::from(1), m);

        let blame = blamed(&from_1(ClientMsg::CloseTerminal {
            term: WireId::from(term.get()),
        }));
        assert!(r.contain(blame, &*panicked), "a row close names it by id");
        assert!(r.stopped.contains(&term));

        let resize = || {
            from_1(ClientMsg::Resize {
                term: WireId::from(term.get()),
                cols: 80,
                rows: 24,
            })
        };
        r.stopped.clear();
        assert!(!r.contain(blamed(&resize()), &*panicked), "not shown to 1");
        if let Some(c) = r.clients.get_mut(&WindowId::from(1)) {
            c.preview = Some(term);
        }
        assert!(r.contain(blamed(&resize()), &*panicked), "1 previews it");
        assert!(r.stopped.contains(&term));
    }

    #[test]
    fn panic_text_reads_both_payload_kinds() {
        let s: Box<dyn Any + Send> = Box::new("static");
        let o: Box<dyn Any + Send> = Box::new(String::from("owned"));
        let n: Box<dyn Any + Send> = Box::new(7_u8);
        assert_eq!(panic_text(&*s), "static");
        assert_eq!(panic_text(&*o), "owned");
        assert_eq!(panic_text(&*n), "(no message)");
    }
}
