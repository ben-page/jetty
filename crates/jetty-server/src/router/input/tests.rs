use std::sync::Arc;
use std::time::Instant;

use jetty_core::TerminalId as CoreId;
use jetty_protocol::{AttachTo, ClientMsg, MouseKind};
use jetty_term::EventBatch;

use super::*;
use crate::router::test_support::{self, LinkGuard, RecordingSpawner, Written};
use crate::router::{RouterMsg, Wake};

/// Window 1 shows a terminal with mouse reporting on (SGR encoding);
/// window 2 shows another workspace.
struct Fixture {
    r: Router,
    written: Written,
    term: CoreId,
    poll: Instant,
    _guards: [LinkGuard; 2],
}

fn w(n: u64) -> WindowId {
    WindowId::from(n)
}

impl Fixture {
    fn new() -> Self {
        Self::with_modes(b"\x1b[?1000h\x1b[?1006h")
    }

    /// The fixture with `modes` fed to the terminal of window 1.
    fn with_modes(modes: &[u8]) -> Self {
        let spawner = Arc::new(RecordingSpawner::default());
        let written = Arc::clone(&spawner.written);
        let mut r = test_support::router_with(spawner, crate::ExitWaits::default());
        let (l1, g1) = test_support::link(w(1), AttachTo::Default);
        let (l2, g2) = test_support::link(w(2), AttachTo::NewWorkspace { cwd_from: None });
        r.attach(l1);
        r.attach(l2);
        let term = r.clients[&w(1)]
            .terms
            .first()
            .copied()
            .expect("window 1's terminal");
        r.terms[&term]
            .state()
            .lock()
            .feed(modes, Instant::now(), &mut EventBatch::new());
        Self {
            r,
            written,
            term,
            // The status and busy polls stay out of these turns.
            poll: Instant::now() + test_support::LIVENESS,
            _guards: [g1, g2],
        }
    }

    fn turn(&mut self, msg: RouterMsg) {
        self.r.turn(Wake::Msg(msg), &mut None, &mut self.poll);
    }

    fn from(&mut self, window: u64, msg: ClientMsg) {
        self.turn(RouterMsg::FromClient(w(window), msg));
    }

    /// Window 1 reports `kind` of the left button at (`col`, `row`).
    fn mouse(&mut self, kind: MouseKind, col: u16, row: u16) {
        let mut event = MouseEvent::default();
        event.kind = kind;
        event.col = col;
        event.row = row;
        let term = TerminalId::from(self.term.get());
        self.from(1, ClientMsg::Mouse { term, event });
    }

    /// What the terminal was written since the last call, as text.
    fn take_written(&self) -> String {
        let bytes = self.written.lock().remove(&self.term).unwrap_or_default();
        String::from_utf8_lossy(&bytes).into_owned()
    }

    /// Window 1 drops its tab outside and window 2 claims it.
    fn move_tab_to_window_2(&mut self) {
        let tab = self.tab();
        self.from(1, ClientMsg::DropTabOutside { tab });
        self.from(2, ClientMsg::ClaimDroppedTab { tab, index: None });
        assert!(
            self.r.clients[&w(2)].terms.contains(&self.term),
            "the tab did not move to window 2"
        );
    }

    /// Window 1's tab with the terminal (its first).
    fn tab(&self) -> jetty_protocol::TabId {
        let ws = self.r.clients[&w(1)].workspace;
        self.r
            .model
            .workspace(ws)
            .and_then(|wk| wk.tabs.first())
            .map(|t| t.id.into())
            .expect("window 1's tab")
    }

    /// A press at (1, 1), then a move to (4, 2): the press reached the
    /// terminal.
    fn hold(&mut self) {
        self.mouse(MouseKind::Press, 1, 1);
        self.mouse(MouseKind::Move, 4, 2);
        assert_eq!(self.take_written(), "\x1b[<0;2;2M", "the press");
    }
}

/// The left button's release at (4, 2), SGR encoded.
const RELEASE: &str = "\x1b[<0;5;3m";

#[test]
fn a_held_press_is_released_when_its_tab_moves_to_another_window() {
    let mut f = Fixture::new();
    f.hold();

    f.move_tab_to_window_2();

    assert_eq!(f.take_written(), RELEASE);
    assert!(f.r.held_presses.is_empty(), "the press is still held");
}

/// The drop is unclaimed, so the tab opens in a new window when the
/// claim window ends: a loop turn with no message.
#[test]
fn a_held_press_is_released_when_its_tab_is_dragged_into_a_new_window() {
    let mut f = Fixture::new();
    f.from(1, ClientMsg::NewTab { cwd_from: None });
    f.hold();
    let tab = f.tab();
    f.from(1, ClientMsg::DropTabOutside { tab });
    assert_eq!(f.take_written(), "", "released before the tab moved");

    f.r.pending_drop
        .as_mut()
        .expect("the pending drop")
        .expire();
    f.r.turn(Wake::Timeout, &mut None, &mut f.poll);

    assert!(!f.r.clients[&w(1)].terms.contains(&f.term), "no move");
    assert_eq!(f.take_written(), RELEASE);
    assert!(f.r.held_presses.is_empty(), "the press is still held");
}

#[test]
fn a_held_press_is_released_when_its_window_switches_workspace() {
    let mut f = Fixture::new();
    f.hold();

    f.from(
        1,
        ClientMsg::SwitchWorkspace {
            to: AttachTo::NewWorkspace { cwd_from: None },
            launch: None,
        },
    );

    assert!(!f.r.clients[&w(1)].terms.contains(&f.term), "no switch");
    assert_eq!(f.take_written(), RELEASE);
    assert!(f.r.held_presses.is_empty(), "the press is still held");
}

#[test]
fn a_held_press_is_released_when_its_windows_connection_drops() {
    let mut f = Fixture::new();
    f.hold();

    f.turn(RouterMsg::ClientGone(w(1)));

    assert_eq!(f.take_written(), RELEASE);
    assert!(f.r.held_presses.is_empty(), "the press is still held");
}

#[test]
fn a_released_press_is_not_released_again_when_its_tab_moves() {
    let mut f = Fixture::new();
    f.hold();
    f.mouse(MouseKind::Release, 4, 2);
    assert_eq!(f.take_written(), RELEASE, "the window's release");

    f.move_tab_to_window_2();

    assert_eq!(f.take_written(), "", "a second release");
}

#[test]
fn without_mouse_reporting_a_press_is_not_held() {
    let mut f = Fixture::with_modes(b"");
    f.mouse(MouseKind::Press, 1, 1);
    assert!(f.r.held_presses.is_empty(), "an unreported press is held");

    f.move_tab_to_window_2();

    assert_eq!(f.take_written(), "");
}

#[test]
fn a_held_press_whose_terminal_exits_is_dropped_unwritten() {
    let mut f = Fixture::new();
    f.hold();

    f.turn(RouterMsg::TermExited(f.term, Some(0)));

    assert_eq!(f.take_written(), "");
    assert!(f.r.held_presses.is_empty(), "the press is still held");
}
