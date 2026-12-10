//! A panic on the router thread ends the terminal it is blamed on, not the
//! server; a panic with no terminal to blame ends everything in order.

mod common;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use common::{
    GatedStore, TestServer, active_terms, attach, canonical_tempdir, leaves, osc7, welcomed,
};
use jetty_core::{
    ContextKey, ContextService, ContextSink, ContextSpawner, TerminalId as CoreTerminalId,
};
use jetty_protocol::{
    ClientMsg, KeyCode, KeyEvent, KeyKind, MouseEvent, Pos, PosRange, SearchOutcome, SearchQuery,
    SpanKind,
};
use jetty_pty::{PtyError, PtySpawner, SpawnSpec, TerminalIo, TerminalSink, TerminalSpawner};
use jetty_server::{ExitWaits, ServerError};
use jetty_term::TermState;
use parking_lot::Mutex;

/// Starts real PTYs whose `resize` panics, and whose `state` panics once for
/// the terminal whose id `panic_on_state` holds (0: none).
#[derive(Default)]
struct PanickingSpawner {
    panic_on_state: Arc<AtomicU64>,
}

struct PanickingIo {
    inner: Box<dyn TerminalIo>,
    id: u64,
    armed: Arc<AtomicU64>,
}

impl TerminalIo for PanickingIo {
    fn state(&self) -> &Arc<Mutex<TermState>> {
        assert!(
            self.armed
                .compare_exchange(self.id, 0, Ordering::SeqCst, Ordering::SeqCst)
                .is_err(),
            "deliberate panic in state"
        );
        self.inner.state()
    }
    fn write(&self, bytes: Vec<u8>) {
        self.inner.write(bytes);
    }
    fn resize(&self, _cols: u16, _rows: u16) -> Result<(), PtyError> {
        panic!("deliberate panic in resize");
    }
    fn foreground_is_shell(&self) -> bool {
        self.inner.foreground_is_shell()
    }
    fn foreground_pid(&self) -> Option<u32> {
        self.inner.foreground_pid()
    }
    fn shell_pid(&self) -> u32 {
        self.inner.shell_pid()
    }
    fn cwd(&self) -> Option<String> {
        self.inner.cwd()
    }
    fn kill(&self) {
        self.inner.kill();
    }
}

impl TerminalSpawner for PanickingSpawner {
    fn spawn(
        &self,
        id: CoreTerminalId,
        spec: SpawnSpec,
        sink: Arc<dyn TerminalSink>,
    ) -> Result<Box<dyn TerminalIo>, PtyError> {
        Ok(Box::new(PanickingIo {
            inner: PtySpawner.spawn(id, spec, sink)?,
            id: id.get(),
            armed: Arc::clone(&self.panic_on_state),
        }))
    }
}

/// A context service that answers nothing and panics on demand: in `locate`
/// of folder `marker`, in the next `locate` once `locate_next` is armed, and
/// in every `forget` while `forget` is armed.
#[derive(Default)]
struct PanickingContext {
    marker: Option<String>,
    locate_next: Arc<AtomicBool>,
    forget: Arc<AtomicBool>,
}

impl ContextSpawner for PanickingContext {
    fn start(self: Box<Self>, _sink: Arc<dyn ContextSink>) -> Box<dyn ContextService> {
        self
    }
}

impl ContextService for PanickingContext {
    fn locate(&self, _key: ContextKey, cwd: String) {
        assert!(
            self.marker.as_deref() != Some(cwd.as_str()),
            "deliberate panic in locate of the marker folder"
        );
        assert!(
            !self.locate_next.swap(false, Ordering::SeqCst),
            "deliberate panic in the armed locate"
        );
    }
    fn refresh(&self, _terminal: CoreTerminalId) {}
    fn forget(&self, _terminal: CoreTerminalId) {
        assert!(
            !self.forget.load(Ordering::SeqCst),
            "deliberate panic in forget"
        );
    }
}

/// The pid a shell printed with `printf 'pid:%s:\n' $$`, once on `screen`.
fn printed_pid(screen: &str) -> Option<u32> {
    screen.lines().find_map(|l| {
        let rest = l.trim().strip_prefix("pid:")?.strip_suffix(':')?;
        rest.parse().ok()
    })
}

#[test]
fn a_panic_handling_a_terminals_events_ends_that_terminal_only() {
    let (_m, marker) = canonical_tempdir();
    let (_o, other) = canonical_tempdir();
    let fake = PanickingContext {
        marker: Some(marker.clone()),
        ..PanickingContext::default()
    };
    let server = TestServer::start_with_config(move |cfg| cfg.context = Box::new(fake));
    let (mut c, first) = attach(&server);
    c.send(&ClientMsg::NewTab { cwd_from: None });
    let ws = c.wait_workspace(|w| w.tabs.len() == 2);
    let last = leaves(&ws.tabs[1])[0];

    // Each pass moves the folder to the marker anew, so events whose lookup
    // panics keep arriving after the first one panicked.
    c.type_str(
        last,
        &format!("while :; do\n{}{}done\n", osc7(&marker), osc7(&other)),
    );
    c.wait_until("a notice", |c| !c.notices.is_empty());
    let ws = c.wait_workspace(|w| w.tabs.len() == 1);
    assert_eq!(leaves(&ws.tabs[0]), [first]);

    // The router still serves the other tab, after every event of the
    // stopped terminal (they precede its exit).
    c.type_str(first, "echo alive$((1+1))\n");
    c.wait_screen(first, "alive2");
    assert_eq!(c.notices.len(), 1, "{:?}", c.notices);
    assert!(c.notices[0].contains("internal error"), "{:?}", c.notices);
}

#[test]
fn a_panic_with_no_terminal_to_blame_ends_everything_and_records_the_sessions() {
    let fake = PanickingContext::default();
    let arm = Arc::clone(&fake.locate_next);
    let mut server = TestServer::start_with_config(move |cfg| cfg.context = Box::new(fake));
    let (mut c, t) = attach(&server);
    let (_d, dir) = canonical_tempdir();
    let name = dir.rsplit('/').next().unwrap_or_default().to_owned();
    // `sh` reports no folder: the server must read it from the OS before
    // the terminal ends.
    c.type_str(t, &format!("cd {dir}\n"));
    c.wait_workspace(|w| w.tabs[0].title == name);

    // `NewTab` names no terminal; the new terminal's lookup panics.
    arm.store(true, Ordering::SeqCst);
    c.send(&ClientMsg::NewTab { cwd_from: None });
    c.wait_eof();
    assert!(!arm.load(Ordering::SeqCst), "the panic fired");
    assert!(c.window_closed, "WindowClosed must precede the close");
    let end = server.wait_result();
    assert!(matches!(end, Err(ServerError::RouterPanicked)), "{end:?}");

    let restarted = TestServer::start_with_state(&server.state);
    let mut c = restarted.connect();
    c.wait_until("the ended session's folder", |c| {
        c.closed
            .as_ref()
            .is_some_and(|l| l.iter().any(|s| s.cwd.as_deref() == Some(dir.as_str())))
    });
}

/// A panic no terminal is blamed for stops listening before it closes the
/// windows (held in the last save, so the order shows).
#[test]
fn a_panic_that_ends_everything_stops_listening_first() {
    let fake = PanickingContext::default();
    let arm = Arc::clone(&fake.locate_next);
    let (store, gate) = GatedStore::new();
    let server = TestServer::start_with_waits(
        move |cfg| {
            cfg.context = Box::new(fake);
            cfg.store = Box::new(store);
        },
        ExitWaits {
            store: Duration::from_secs(600),
            ..ExitWaits::default()
        },
    );
    let _release = gate.release_on_drop();
    let (mut c, _) = attach(&server);
    arm.store(true, Ordering::SeqCst);
    c.send(&ClientMsg::NewTab { cwd_from: None });
    c.wait_eof();
    assert!(!arm.load(Ordering::SeqCst), "the panic fired");
    assert!(c.window_closed, "WindowClosed must precede the close");
    assert!(!server.sock.exists(), "still listening after WindowClosed");
    assert!(!welcomed(&server.sock));
    assert!(
        server.running(),
        "the server returned with its store closed"
    );
}

#[test]
fn a_panic_while_a_terminal_exits_ends_everything() {
    let fake = PanickingContext::default();
    let arm = Arc::clone(&fake.forget);
    let mut server = TestServer::start_with_config(move |cfg| cfg.context = Box::new(fake));
    let (mut c, first) = attach(&server);
    let (_d, dir) = canonical_tempdir();
    let name = dir.rsplit('/').next().unwrap_or_default().to_owned();
    c.type_str(first, &format!("cd {dir}\n"));
    c.wait_workspace(|w| w.tabs[0].title == name);
    c.type_str(first, "printf 'pid:%s:\\n' $$\n");
    c.wait_until("the first shell's pid", |c| {
        printed_pid(&c.screen_text(first)).is_some()
    });
    let pid = printed_pid(&c.screen_text(first)).unwrap_or_default();
    // Skipped where the platform has no liveness check yet.
    if common::CAN_CHECK_PROCESSES {
        assert!(common::process_running(pid), "shell {pid} runs");
    }
    c.send(&ClientMsg::NewTab { cwd_from: None });
    let ws = c.wait_workspace(|w| w.tabs.len() == 2);
    let last = leaves(&ws.tabs[1])[0];

    // `forget` stays armed, so ending everything panics too.
    arm.store(true, Ordering::SeqCst);
    c.type_str(last, "exit\n");
    c.wait_eof();
    assert!(c.window_closed, "WindowClosed must precede the close");
    let end = server.wait_result();
    assert!(matches!(end, Err(ServerError::RouterPanicked)), "{end:?}");

    // No shell outlives the server. Polled: the kill is a signal.
    if common::CAN_CHECK_PROCESSES {
        common::poll_until(&format!("shell {pid} outlived the server"), || {
            !common::process_running(pid)
        });
    }

    // The sessions ending everything recorded before it panicked are on
    // disk, though its save effect never ran.
    let restarted = TestServer::start_with_state(&server.state);
    let mut c = restarted.connect();
    c.wait_until("the ended session's folder", |c| {
        c.closed
            .as_ref()
            .is_some_and(|l| l.iter().any(|s| s.cwd.as_deref() == Some(dir.as_str())))
    });
}

#[test]
fn a_panicking_terminal_call_ends_that_terminal_not_the_server() {
    let server =
        TestServer::start_with_config(|cfg| cfg.spawner = Arc::new(PanickingSpawner::default()));
    let (mut c, first) = attach(&server);
    // A second tab, so the window survives losing the first terminal.
    c.send(&ClientMsg::NewTab { cwd_from: None });
    c.wait_workspace(|w| w.tabs.len() == 2);

    c.send(&ClientMsg::Resize {
        term: first.into(),
        cols: 100,
        rows: 30,
    });
    c.wait_until("a notice", |c| !c.notices.is_empty());
    assert!(c.notices[0].contains("internal error"), "{:?}", c.notices);
    let ws = c.wait_workspace(|w| w.tabs.len() == 1);
    assert!(!active_terms(&ws).contains(&first));

    // The router still serves the client.
    c.send(&ClientMsg::NewTab { cwd_from: None });
    let ws = c.wait_workspace(|w| w.tabs.len() == 2);
    let t = active_terms(&ws)[0];
    c.type_str(t, "echo alive$((1+1))\n");
    c.wait_screen(t, "alive2");
}

/// The request kinds that read a terminal's text.
#[derive(Clone, Copy, Debug)]
enum Query {
    SelectText,
    SelectRange,
    Span,
    Search,
    LinkAt,
}

fn query_msg(kind: Query, term: jetty_protocol::TerminalId, at: Pos) -> ClientMsg {
    match kind {
        Query::SelectText => ClientMsg::SelectText {
            term,
            start: (0, 0),
            end: (1, 1),
            block: false,
        },
        Query::SelectRange => ClientMsg::SelectRange {
            term,
            range: PosRange::new(at, at),
            block: false,
        },
        Query::Span => ClientMsg::Span {
            term,
            request: 5,
            at,
            kind: SpanKind::Word,
            word_chars: String::new(),
        },
        Query::Search => ClientMsg::Search {
            term,
            request: 5,
            query: SearchQuery::new("x".to_owned(), at),
        },
        Query::LinkAt => ClientMsg::LinkAt {
            term,
            request: 5,
            at,
        },
    }
}

#[test]
fn a_panic_while_querying_still_answers_once() {
    let spawner = PanickingSpawner::default();
    let armed = Arc::clone(&spawner.panic_on_state);
    let server = TestServer::start_with_config(|cfg| cfg.spawner = Arc::new(spawner));
    let (mut c, _first) = attach(&server);

    // Each request gets its own live terminal, which the panic ends. The
    // first tab keeps the window alive.
    for kind in [
        Query::SelectText,
        Query::SelectRange,
        Query::Span,
        Query::Search,
        Query::LinkAt,
    ] {
        c.send(&ClientMsg::NewTab { cwd_from: None });
        let ws = c.wait_workspace(|w| w.tabs.len() == 2);
        let t = active_terms(&ws)[0];
        let term = jetty_protocol::TerminalId::from(t);
        c.wait_until("the first update", |c| c.row_starts.contains_key(&t));
        let at = c.row_starts[&t][0];
        // The router handles messages in order, so this answer proves it has
        // finished syncing the new tab (its own `state()` calls) before the
        // panic is armed; the armed panic is also keyed to this terminal.
        c.selected = None;
        c.send(&query_msg(Query::SelectText, term, at));
        c.wait_until("a barrier answer", |c| c.selected.is_some());

        let notices = c.notices.len();
        c.selected = None;
        c.spans.clear();
        c.searches.clear();
        c.links.clear();
        armed.store(t, Ordering::SeqCst);
        c.send(&query_msg(kind, term, at));
        c.wait_until("an answer", |c| {
            c.selected.is_some()
                || !c.spans.is_empty()
                || !c.searches.is_empty()
                || !c.links.is_empty()
        });
        assert_eq!(
            armed.load(Ordering::SeqCst),
            0,
            "the panic fired ({kind:?})"
        );
        c.wait_until("a notice", |c| c.notices.len() > notices);
        assert!(
            c.notices[notices].contains("internal error"),
            "{:?}",
            c.notices
        );
        c.wait_workspace(|w| w.tabs.len() == 1);
        // Exactly one answer, and an empty one.
        match kind {
            Query::SelectText | Query::SelectRange => assert_eq!(c.selected.as_deref(), Some("")),
            Query::Span => assert_eq!(c.spans, [(5, None)]),
            Query::Search => assert_eq!(c.searches, [(5, SearchOutcome::Gone)]),
            Query::LinkAt => assert_eq!(c.links, [(5, None)]),
        }
        assert_eq!(
            usize::from(c.selected.is_some()) + c.spans.len() + c.searches.len() + c.links.len(),
            1,
            "{kind:?}"
        );
    }
}

#[test]
fn input_for_another_windows_terminal_is_ignored() {
    let server = TestServer::start();
    let (mut a, a_term) = attach(&server);
    let (mut b, b_term) = attach(&server);
    assert_ne!(a_term, b_term);
    a.type_str(a_term, "cat\n");
    a.wait_screen(a_term, "cat");
    b.wait_screen(b_term, "$");
    let before = b.screen_text(b_term);

    let mut event = KeyEvent::new(KeyCode::Char('x'), KeyKind::Press);
    event.text = "x".to_owned();
    for t in [b_term, 9999] {
        let term = jetty_protocol::TerminalId::from(t);
        a.send(&ClientMsg::Key {
            term,
            event: event.clone(),
        });
        a.send(&ClientMsg::Text {
            term,
            text: "yy".to_owned(),
        });
        a.send(&ClientMsg::Paste {
            term,
            text: "zz".to_owned(),
        });
        a.send(&ClientMsg::FocusReport {
            term,
            focused: true,
        });
        a.send(&ClientMsg::Mouse {
            term,
            event: MouseEvent::default(),
        });
    }
    // The server is still up, and still types into a's own terminal.
    a.type_str(a_term, "alive\n");
    a.wait_screen(a_term, "alive");
    b.drain_quiet(std::time::Duration::from_millis(300));
    assert_eq!(b.screen_text(b_term), before);
}

#[test]
fn queries_for_another_windows_terminal_answer_empty() {
    let server = TestServer::start();
    let (mut a, _a_term) = attach(&server);
    let (mut b, b_term) = attach(&server);
    b.wait_until("b's first update", |c| c.row_starts.contains_key(&b_term));
    let at = b.row_starts[&b_term][0];
    let range = PosRange::new(at, at);
    for t in [b_term, 9999] {
        let term = jetty_protocol::TerminalId::from(t);
        a.selected = None;
        a.spans.clear();
        a.searches.clear();
        a.links.clear();
        a.send(&ClientMsg::SelectRange {
            term,
            range,
            block: false,
        });
        a.send(&ClientMsg::Span {
            term,
            request: 11,
            at,
            kind: SpanKind::Word,
            word_chars: String::new(),
        });
        a.send(&ClientMsg::Search {
            term,
            request: 12,
            query: SearchQuery::new("x".to_owned(), at),
        });
        a.send(&ClientMsg::LinkAt {
            term,
            request: 13,
            at,
        });
        a.wait_until("four answers", |c| {
            c.selected.is_some()
                && !c.spans.is_empty()
                && !c.searches.is_empty()
                && !c.links.is_empty()
        });
        assert_eq!(a.selected.as_deref(), Some(""));
        assert_eq!(a.spans, [(11, None)]);
        assert_eq!(a.searches, [(12, SearchOutcome::Gone)]);
        assert_eq!(a.links, [(13, None)]);
    }
}
