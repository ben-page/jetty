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
        let (l2, g2) = test_support::link(
            w(2),
            AttachTo::NewWorkspace {
                cwd_from: None,
                name: None,
            },
        );
        r.attach(l1);
        r.attach(l2);
        let term = r.clients[&w(1)]
            .terms
            .first()
            .copied()
            .expect("window 1's terminal");
        let f = Self {
            r,
            written,
            term,
            // The status and busy polls stay out of these turns.
            poll: Instant::now() + test_support::LIVENESS,
            _guards: [g1, g2],
        };
        f.feed(modes);
        f
    }

    fn turn(&mut self, msg: RouterMsg) {
        self.r.turn(Wake::Msg(msg), &mut None, &mut self.poll);
    }

    fn from(&mut self, window: u64, msg: ClientMsg) {
        self.turn(RouterMsg::FromClient(w(window), msg));
    }

    /// Window 1 reports `kind` of the left button at (`col`, `row`).
    fn mouse(&mut self, kind: MouseKind, col: u16, row: u16) {
        self.mouse_from(1, kind, col, row);
    }

    /// `window` reports `kind` of the left button at (`col`, `row`) to the
    /// terminal.
    fn mouse_from(&mut self, window: u64, kind: MouseKind, col: u16, row: u16) {
        let mut event = MouseEvent::default();
        event.kind = kind;
        event.col = col;
        event.row = row;
        let term = TerminalId::from(self.term.get());
        self.from(window, ClientMsg::Mouse { term, event });
    }

    /// Feeds `modes` to the terminal, as its program would print them.
    fn feed(&self, modes: &[u8]) {
        self.r.terms[&self.term]
            .state()
            .lock()
            .feed(modes, Instant::now(), &mut EventBatch::new());
    }

    /// Window 1 switches to a new workspace.
    fn switch_window_1(&mut self) {
        self.from(
            1,
            ClientMsg::SwitchWorkspace {
                to: AttachTo::NewWorkspace {
                    cwd_from: None,
                    name: None,
                },
                launch: None,
            },
        );
        assert!(
            !self.r.clients[&w(1)].terms.contains(&self.term),
            "no switch"
        );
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

    f.switch_window_1();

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

/// Reporting turns on after the unreported press: a press held anyway would
/// be released (and written) when the tab moves.
#[test]
fn without_mouse_reporting_a_press_is_not_held() {
    let mut f = Fixture::with_modes(b"");
    f.mouse(MouseKind::Press, 1, 1);
    assert!(f.r.held_presses.is_empty(), "an unreported press is held");
    f.feed(b"\x1b[?1000h\x1b[?1006h");

    f.move_tab_to_window_2();

    assert_eq!(f.take_written(), "", "an unreported press was released");
}

/// The exit removes the terminal's handle before the release check, so no
/// write is possible: what this pins is that the check neither panics on
/// the missing terminal nor keeps its press.
#[test]
fn a_held_press_whose_terminal_exits_is_dropped_unwritten() {
    let mut f = Fixture::new();
    f.hold();

    f.turn(RouterMsg::TermExited(f.term, Some(0)));

    assert!(f.r.held_presses.is_empty(), "the press is still held");
}

/// A terminal stopped after a panic is being killed: its lost press is
/// dropped, not encoded by the engine that panicked.
#[test]
fn a_held_press_on_a_stopped_terminal_is_dropped_unwritten() {
    let mut f = Fixture::new();
    f.hold();
    f.r.stopped.insert(f.term);

    f.move_tab_to_window_2();

    assert_eq!(f.take_written(), "", "a stopped terminal was written");
    assert!(f.r.held_presses.is_empty(), "the press is still held");
}

/// A stale release or move from a window that cannot reach the terminal
/// (here window 2, which shows another workspace) is refused: window 1's
/// press stays held at its cell and is released when window 1 loses the
/// terminal.
#[test]
fn mouse_input_from_a_window_without_reach_leaves_a_held_press_alone() {
    let mut f = Fixture::new();
    f.hold();

    f.mouse_from(2, MouseKind::Release, 6, 0);
    f.mouse_from(2, MouseKind::Move, 7, 0);

    assert_eq!(f.take_written(), "", "window 2 reached the terminal");
    assert!(!f.r.held_presses.is_empty(), "window 2 ended the press");
    f.switch_window_1();
    assert_eq!(f.take_written(), RELEASE);
}
