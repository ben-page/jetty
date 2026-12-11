//! The Overview panel's pointer and dismissal through the real `ClientApp`
//! and real egui passes (see `test_support`): a click on the scrim closes
//! the panel, a click inside it does not, Clear all sends `MarkAllSeen`, and
//! a click or Escape that dismisses a menu leaves the panel open.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use egui::{Event, Id, Key, LayerId, Modifiers, Order, PointerButton, Popup, Pos2, pos2};
use jetty_protocol::{
    ClientMsg, OverviewRequest, OverviewTab, OverviewTerminal, OverviewView, OverviewWorkspace,
    SplitDir, StatusView, TabId, TerminalId, WindowId, WorkspaceId,
};

use super::ClientApp;
use super::test_support::{AREA, split, term, term_view};
use crate::overview::{CARD_GAP, GroupBy, Row, frame};

/// A spot on the scrim, outside the panel.
const ON_SCRIM: Pos2 = pos2(20.0, 20.0);

pub(super) fn overview_term(id: TerminalId, status: StatusView) -> OverviewTerminal {
    let mut t = OverviewTerminal::default();
    t.view.id = id;
    t.view.status = status;
    t.title = "zsh".to_owned();
    t
}

/// A window showing terminals 1 and 2 side by side, with the Overview open
/// over it and a view listing both (terminal 2 Done, so Clear all shows),
/// drawn twice so egui knows the panel's widgets.
pub(super) fn with_overview() -> ClientApp {
    let mut app = ClientApp::for_test();
    app.show(split(SplitDir::Right, term(1), term(2)));
    app.add_term(term(1), term_view(80, 24, 0, 0));
    app.add_term(term(2), term_view(80, 24, 0, 0));
    app.open_overview(OverviewRequest::Show);
    let view = jetty_view(&app);
    app.overview_view(view);
    app.refresh_overview();
    for _ in 0..2 {
        app.overview_frame(&[], |_| {});
    }
    app.take_sent();
    app
}

/// The view of [`with_overview`]: its workspace `jetty`, shown here, with
/// terminals 1 and 2 (2 Done).
pub(super) fn jetty_view(app: &ClientApp) -> OverviewView {
    let mut tab = OverviewTab::default();
    tab.id = TabId::from(10);
    tab.title = "zsh".to_owned();
    tab.terminals = vec![
        overview_term(term(1), StatusView::Idle),
        overview_term(term(2), StatusView::Done),
    ];
    let mut ws = OverviewWorkspace::default();
    ws.id = app.ws.as_ref().expect("a workspace").id;
    ws.name = "jetty".to_owned();
    ws.window = Some(WindowId::from(1));
    ws.tabs = vec![tab];
    let mut view = OverviewView::default();
    view.workspaces = vec![ws];
    view
}

/// [`with_overview`] grouped by workspace, with a detached workspace
/// `docs` (terminal 3) after `jetty`: rows `jetty`, 1, 2, `docs`, 3, so
/// `docs`'s card has the gap above it.
fn with_two_cards() -> ClientApp {
    let mut app = with_overview();
    let mut view = jetty_view(&app);
    let mut tab = OverviewTab::default();
    tab.id = TabId::from(11);
    tab.terminals = vec![overview_term(term(3), StatusView::Idle)];
    let mut docs = OverviewWorkspace::default();
    docs.id = WorkspaceId::from(99);
    docs.name = "docs".to_owned();
    docs.tabs = vec![tab];
    view.workspaces.push(docs);
    app.overview_view(view);
    if let Some(ov) = app.overview.as_mut() {
        ov.set_group(GroupBy::Workspace);
    }
    app.refresh_overview();
    for _ in 0..2 {
        app.overview_frame(&[], |_| {});
    }
    app.take_sent();
    app
}

/// A primary click at `pos`: the press in one frame, the release in the
/// next, with `after` drawn over the Overview in both.
fn click(app: &mut ClientApp, pos: Pos2, mut after: impl FnMut(&egui::Context)) {
    let button = |pressed| Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    app.overview_frame(&[Event::PointerMoved(pos), button(true)], &mut after);
    app.overview_frame(&[button(false)], &mut after);
}

fn key(key: Key, modifiers: Modifiers) -> Event {
    Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    }
}

fn layout() -> frame::OverlayRects {
    frame::layout(AREA, AREA, true)
}

/// An egui popup drawn after the Overview, as its Show menu is.
fn popup(ctx: &egui::Context) {
    let id = Id::unique("test-popup");
    Popup::new(
        id,
        ctx.clone(),
        pos2(600.0, 400.0),
        LayerId::new(Order::Foreground, id),
    )
    .open_memory(None)
    .show(|ui| ui.label("Show"));
}

fn open_popup(app: &mut ClientApp) {
    Popup::open_id(&app.ctx, Id::unique("test-popup"));
    app.overview_frame(&[], popup);
    assert!(Popup::is_any_open(&app.ctx), "the popup stays open");
}

#[test]
fn a_click_on_the_scrim_closes_the_overview() {
    let mut app = with_overview();
    assert!(!layout().panel.contains(ON_SCRIM));
    click(&mut app, ON_SCRIM, |_| {});
    assert!(app.overview.is_none(), "still open");
    assert!(
        app.take_sent()
            .contains(&ClientMsg::SubscribeOverview { on: false })
    );
}

#[test]
fn a_click_on_blank_panel_space_keeps_it_open() {
    let mut app = with_overview();
    // In the panel's padding, beside the list.
    let panel = layout().panel;
    click(&mut app, pos2(panel.left() + 6.0, panel.center().y), |_| {});
    assert!(app.overview.is_some(), "closed");
}

#[test]
fn clear_all_sends_mark_all_seen() {
    let mut app = with_overview();
    let footer = layout().footer;
    click(
        &mut app,
        pos2(footer.left() + 20.0, footer.center().y),
        |_| {},
    );
    assert_eq!(app.take_sent(), vec![ClientMsg::MarkAllSeen]);
    assert!(app.overview.is_some());
}

#[test]
fn a_click_outside_the_panel_closes_an_open_row_menu_first() {
    let mut app = with_overview();
    let ctrl = Modifiers {
        ctrl: true,
        command: true,
        ..Modifiers::NONE
    };
    app.overview_frame(&[key(Key::Enter, ctrl)], |_| {});
    app.overview_frame(&[], |_| {});
    let menu_open = |app: &ClientApp| {
        app.overview
            .as_ref()
            .is_some_and(|ov| ov.menu_actions().is_some())
    };
    assert!(menu_open(&app), "the row menu opens");

    click(&mut app, ON_SCRIM, |_| {});
    assert!(app.overview.is_some(), "the click closed the Overview");
    assert!(!menu_open(&app), "the row menu stays open");
    click(&mut app, ON_SCRIM, |_| {});
    assert!(app.overview.is_none(), "the next click closes it");
}

#[test]
fn a_click_outside_the_panel_closes_an_open_popup_first() {
    let mut app = with_overview();
    open_popup(&mut app);
    click(&mut app, ON_SCRIM, popup);
    assert!(app.overview.is_some(), "the click closed the Overview");
    assert!(!Popup::is_any_open(&app.ctx), "the popup stays open");
    click(&mut app, ON_SCRIM, popup);
    assert!(app.overview.is_none(), "the next click closes it");
}

#[test]
fn escape_closes_an_open_popup_first() {
    let mut app = with_overview();
    open_popup(&mut app);
    app.overview_frame(&[key(Key::Escape, Modifiers::NONE)], popup);
    assert!(app.overview.is_some(), "Escape closed the Overview");
    assert!(!Popup::is_any_open(&app.ctx), "the popup stays open");
    app.overview_frame(&[key(Key::Escape, Modifiers::NONE)], popup);
    assert!(app.overview.is_none(), "the next Escape closes it");
}

#[test]
fn the_gap_above_a_card_takes_no_pointer() {
    let mut app = with_two_cards();
    let ov = app.overview.as_ref().expect("open");
    assert!(
        matches!(ov.rows()[3], Row::Workspace { .. }),
        "{:?}",
        ov.rows()
    );
    let list = layout().list;
    let top = list.top() + ov.row_tops()[3];
    let gap_y = top + CARD_GAP / 2.0;
    let header_y = top + CARD_GAP + 6.0;
    let (x, fold_x) = (list.center().x, list.left() + 13.0);
    let before = ov.selected;
    let docs = WorkspaceId::from(99);

    // A click, a click on the fold triangle's column and a double click
    // in the gap: nothing selected, folded or opened.
    click(&mut app, pos2(x, gap_y), |_| {});
    click(&mut app, pos2(fold_x, gap_y), |_| {});
    click(&mut app, pos2(x, gap_y), |_| {});
    click(&mut app, pos2(x, gap_y), |_| {});
    let ov = app.overview.as_ref().expect("still open");
    assert_eq!(ov.selected, before);
    assert!(!ov.collapsed.workspace(docs));
    assert_eq!(app.take_sent(), Vec::<ClientMsg>::new());

    // Just under the gap is the header.
    click(&mut app, pos2(x, header_y), |_| {});
    let ov = app.overview.as_ref().expect("still open");
    assert_eq!(ov.selected, Some(3));
}

#[test]
fn single_mode_opening_a_detached_workspace_shows_it_here_and_closes() {
    use crate::overview::RowAction;
    use jetty_config::WindowMode;
    use jetty_protocol::AttachTo;
    let mut app = with_two_cards();
    app.settings.workspaces.window_mode = WindowMode::Single;
    let ov = app.overview.as_mut().expect("open");
    ov.set_window_mode(WindowMode::Single);
    let docs = WorkspaceId::from(99);
    let i = ov
        .rows()
        .iter()
        .position(|r| matches!(r, Row::Workspace { id, .. } if *id == docs))
        .expect("docs's row");
    ov.select(i);
    ov.choose(RowAction::OpenWorkspace, true);
    app.overview_frame(&[], |_| {});
    assert!(
        app.take_sent().contains(&ClientMsg::SwitchWorkspace {
            to: AttachTo::Workspace(docs),
            launch: None,
        }),
        "this window switches to it"
    );
    assert!(
        app.windows
            .next_launch_for_test(Some("tok".into()))
            .is_none()
    );
    assert!(
        app.overview.is_none(),
        "the Overview closes, as for this window's own workspace"
    );
}

/// Two primary clicks at `pos` whose presses are `gap` seconds apart, each
/// released 0.05 s after its press (so release to release is `gap` too).
fn clicks_apart(app: &mut ClientApp, pos: Pos2, gap: f64) {
    clicks_apart_with(app, pos, gap, |_, _| {});
}

/// [`clicks_apart`] with `between` run after the first release and before
/// the second press, given the first press's time.
fn clicks_apart_with(
    app: &mut ClientApp,
    pos: Pos2,
    gap: f64,
    between: impl FnOnce(&mut ClientApp, f64),
) {
    let button = |pressed| Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    let t0 = app.ctx.input(|i| i.time) + 1.0;
    app.overview_frame_at(t0, &[Event::PointerMoved(pos), button(true)], |_| {});
    app.overview_frame_at(t0 + 0.05, &[button(false)], |_| {});
    between(app, t0);
    app.overview_frame_at(t0 + gap, &[button(true)], |_| {});
    app.overview_frame_at(t0 + gap + 0.05, &[button(false)], |_| {});
    app.overview_frame_at(t0 + gap + 0.15, &[], |_| {});
}

/// A double click on a row opens it at the pace a terminal pane takes as
/// a double click (`MULTI_CLICK_SECS`), not only at egui's default 0.3 s;
/// two clicks further apart than that are two single clicks in both.
#[test]
fn a_double_click_opens_a_row_at_the_panes_pace() {
    use crate::input_router::{ClickCounter, MULTI_CLICK_SECS};
    use jetty_protocol::{Pos, ScreenView};
    let reveal_3 = ClientMsg::Reveal {
        term: term(3),
        activation_token: None,
    };
    let row_center = |app: &ClientApp| {
        let ov = app.overview.as_ref().expect("open");
        assert!(
            matches!(ov.rows()[4], Row::Terminal { id, .. } if id == term(3)),
            "{:?}",
            ov.rows()
        );
        let tops = ov.row_tops();
        let list = layout().list;
        pos2(
            list.center().x,
            list.top() + f32::midpoint(tops[4], tops[5]),
        )
    };
    let pane_count = |gap: f64| {
        let mut pane = ClickCounter::default();
        let at = Pos::new(ScreenView::Primary, 0, 0);
        pane.press(0.0, at);
        pane.press(gap, at)
    };

    let inside = MULTI_CLICK_SECS - 0.05;
    assert_eq!(pane_count(inside), 2, "a pane's double click");
    let mut app = with_two_cards();
    let p = row_center(&app);
    clicks_apart(&mut app, p, inside);
    let sent = app.take_sent();
    assert!(sent.contains(&reveal_3), "not opened: {sent:?}");

    let outside = MULTI_CLICK_SECS + 0.05;
    assert_eq!(pane_count(outside), 1, "two of a pane's single clicks");
    let mut app = with_two_cards();
    let p = row_center(&app);
    clicks_apart(&mut app, p, outside);
    let sent = app.take_sent();
    assert!(!sent.contains(&reveal_3), "opened: {sent:?}");
}

/// A click on one row and, at once, a double click on the next: the
/// double click opens the second row (egui's own count would make it a
/// triple click, since it does not check where the first click was).
#[test]
fn a_double_click_right_after_a_click_on_another_row_opens() {
    let mut app = with_two_cards();
    let (a, b) = {
        let ov = app.overview.as_ref().expect("open");
        assert!(
            matches!(ov.rows()[4], Row::Terminal { id, .. } if id == term(3)),
            "{:?}",
            ov.rows()
        );
        let tops = ov.row_tops();
        let list = layout().list;
        let at = |i: usize| {
            pos2(
                list.center().x,
                list.top() + f32::midpoint(tops[i], tops[i + 1]),
            )
        };
        (at(2), at(4))
    };
    let button = |pos, pressed| Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    let t0 = app.ctx.input(|i| i.time) + 1.0;
    let frames = [
        (0.0, vec![Event::PointerMoved(a), button(a, true)]),
        (0.05, vec![button(a, false)]),
        (0.15, vec![Event::PointerMoved(b), button(b, true)]),
        (0.2, vec![button(b, false)]),
        (0.3, vec![button(b, true)]),
        (0.35, vec![button(b, false)]),
        (0.45, vec![]),
    ];
    for (n, (dt, events)) in frames.into_iter().enumerate() {
        app.overview_frame_at(t0 + dt, &events, |_| {});
        if n == 1 {
            let ov = app.overview.as_ref().expect("open");
            assert_eq!(
                ov.selected,
                Some(2),
                "the first click selects the other row"
            );
        }
    }
    let sent = app.take_sent();
    assert!(
        sent.contains(&ClientMsg::Reveal {
            term: term(3),
            activation_token: None,
        }),
        "not opened: {sent:?}"
    );
}

/// The view of [`with_a_pinned_row`]: `jetty` (terminal 1 Idle, 2 Done)
/// and the detached `docs` with terminals 3 (`three`, if listed), 4 and 5
/// (Done).
fn pinned_view(app: &ClientApp, three: Option<StatusView>) -> OverviewView {
    let mut view = jetty_view(app);
    let mut tab = OverviewTab::default();
    tab.id = TabId::from(11);
    tab.terminals = three
        .map(|s| overview_term(term(3), s))
        .into_iter()
        .chain([4, 5].map(|n| overview_term(term(n), StatusView::Done)))
        .collect();
    let mut docs = OverviewWorkspace::default();
    docs.id = WorkspaceId::from(99);
    docs.name = "docs".to_owned();
    docs.tabs = vec![tab];
    view.workspaces.push(docs);
    view
}

/// [`with_overview`] grouped by workspace under Only(Done) with the view of
/// [`pinned_view`]; terminal 3 is selected and then the server clears it,
/// so it is listed only because it is selected (its pin): rows `jetty`, 2,
/// `docs`, 3, 4, 5.
fn with_a_pinned_row() -> ClientApp {
    use crate::overview::StateFilter;
    let mut app = with_overview();
    let view = pinned_view(&app, Some(StatusView::Done));
    app.overview_view(view);
    if let Some(ov) = app.overview.as_mut() {
        ov.set_group(GroupBy::Workspace);
        ov.set_filter(StateFilter::Only(StatusView::Done));
    }
    app.refresh_overview();
    if let Some(ov) = app.overview.as_mut() {
        ov.select(3);
    }
    let view = pinned_view(&app, Some(StatusView::Idle));
    app.overview_view(view);
    app.refresh_overview();
    for _ in 0..2 {
        app.overview_frame(&[], |_| {});
    }
    assert_eq!(listed(&app), [term(2), term(3), term(4), term(5)]);
    assert_eq!(selected_terminal(&app), Some(term(3)));
    app.take_sent();
    app
}

/// The terminals the Overview lists, in order.
fn listed(app: &ClientApp) -> Vec<TerminalId> {
    let ov = app.overview.as_ref().expect("open");
    ov.rows()
        .iter()
        .filter_map(|r| match r {
            Row::Terminal { id, .. } => Some(*id),
            _ => None,
        })
        .collect()
}

/// The selected row's terminal.
fn selected_terminal(app: &ClientApp) -> Option<TerminalId> {
    let ov = app.overview.as_ref().expect("open");
    match ov.selected.and_then(|i| ov.rows().get(i)) {
        Some(Row::Terminal { id, .. }) => Some(*id),
        _ => None,
    }
}

/// The centre of row `i` in the list.
fn row_center(app: &ClientApp, i: usize) -> Pos2 {
    let ov = app.overview.as_ref().expect("open");
    let tops = ov.row_tops();
    let list = layout().list;
    pos2(
        list.center().x,
        list.top() + f32::midpoint(tops[i], tops[i + 1]),
    )
}

fn reveal(n: u64) -> ClientMsg {
    ClientMsg::Reveal {
        term: term(n),
        activation_token: None,
    }
}

/// A double click on terminal 4, below the pinned terminal 3: its first
/// click moves the selection off 3, which drops 3 from the list, but not
/// before the click sequence ends, so the second press lands on 4 again.
#[test]
fn a_double_click_below_a_pinned_row_opens_it() {
    use crate::input_router::MULTI_CLICK_SECS;
    let mut app = with_a_pinned_row();
    let p = row_center(&app, 4);
    let repaints = watch_repaints(&app);
    clicks_apart_with(&mut app, p, MULTI_CLICK_SECS - 0.05, |_, _| {
        // The first click's pin drop waits for the rest of the window from
        // its press (released 0.05 s after it), and asks to be drawn then.
        let waits = timed(&repaints);
        let left = MULTI_CLICK_SECS - 0.05;
        assert!(
            waits.iter().any(|d| (d.as_secs_f64() - left).abs() < 0.005),
            "no repaint {left} s on: {waits:?}"
        );
    });
    let sent = app.take_sent();
    assert!(sent.contains(&reveal(4)), "4 not opened: {sent:?}");
    assert!(!sent.contains(&reveal(5)), "5 opened: {sent:?}");
    // Once the sequence is over, the pin goes.
    let later = app.ctx.input(|i| i.time) + 1.0;
    app.overview_frame_at(later, &[], |_| {});
    assert_eq!(listed(&app), [term(2), term(4), term(5)]);
    assert_eq!(selected_terminal(&app), Some(term(4)));
}

/// The server drops the pinned terminal 3 between the two presses of a
/// double click on 4: the list still keeps its order till the sequence
/// ends, so 4 opens, and then 3 is gone.
#[test]
fn a_double_click_below_a_pinned_row_opens_it_when_the_server_drops_the_pin_between() {
    use crate::input_router::MULTI_CLICK_SECS;
    let mut app = with_a_pinned_row();
    let p = row_center(&app, 4);
    clicks_apart_with(&mut app, p, MULTI_CLICK_SECS - 0.05, |app, t0| {
        let view = pinned_view(app, None);
        app.overview_view(view);
        // As `logic` runs it, then a frame of its own.
        app.refresh_overview();
        app.overview_frame_at(t0 + 0.15, &[], |_| {});
    });
    let sent = app.take_sent();
    assert!(sent.contains(&reveal(4)), "4 not opened: {sent:?}");
    assert!(!sent.contains(&reveal(5)), "5 opened: {sent:?}");
    let later = app.ctx.input(|i| i.time) + 1.0;
    app.overview_frame_at(later, &[], |_| {});
    assert_eq!(listed(&app), [term(2), term(4), term(5)]);
    assert_eq!(selected_terminal(&app), Some(term(4)));
}

/// Records every repaint request egui gets from now on, with its delay.
fn watch_repaints(app: &ClientApp) -> Arc<Mutex<Vec<Duration>>> {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&seen);
    app.ctx.set_repaint_observer(move |info| {
        sink.lock().expect("not poisoned").push(info.delay);
    });
    seen
}

/// The timed repaints (neither at once nor never) recorded so far, taken.
fn timed(repaints: &Mutex<Vec<Duration>>) -> Vec<Duration> {
    std::mem::take(&mut *repaints.lock().expect("not poisoned"))
        .into_iter()
        .filter(|d| !d.is_zero() && *d < Duration::MAX)
        .collect()
}

/// One pass of a minimized window as eframe runs it: only `logic`, through
/// egui's `run_logic`, which takes the window list but leaves the clock
/// where the last drawn pass left it; the Overview's part of `logic`.
fn minimized_pass(app: &mut ClientApp) {
    let mut input = egui::RawInput::default();
    input
        .viewports
        .entry(egui::ViewportId::ROOT)
        .or_default()
        .minimized = Some(true);
    let ctx = app.ctx.clone();
    let _ = ctx.run_logic(&input, |_| app.refresh_overview());
}

/// A window minimized within the double click window of a click whose pin
/// drop waits: its clock stands still (eframe runs only `logic`), so the
/// hold ends at once and the pin goes, rather than asking for a repaint
/// after the window over and over while nothing is drawn.
#[test]
fn a_hidden_window_ends_the_click_hold_below_a_pinned_row() {
    let mut app = with_a_pinned_row();
    let p = row_center(&app, 4);
    click(&mut app, p, |_| {});
    assert_eq!(listed(&app), [term(2), term(3), term(4), term(5)], "held");
    let repaints = watch_repaints(&app);
    minimized_pass(&mut app);
    assert_eq!(listed(&app), [term(2), term(4), term(5)], "the hold ended");
    assert_eq!(timed(&repaints), [], "a timed repaint while hidden");
    minimized_pass(&mut app);
    assert_eq!(
        std::mem::take(&mut *repaints.lock().expect("not poisoned")),
        [],
        "the hidden window keeps waking"
    );
}

/// A second click on terminal 4's place after the double click window:
/// the pin went when the window passed, so it is a single click on the
/// row now there (5), and nothing opens.
#[test]
fn a_slow_second_click_below_a_pinned_row_is_a_single_click() {
    use crate::input_router::MULTI_CLICK_SECS;
    let mut app = with_a_pinned_row();
    let p = row_center(&app, 4);
    clicks_apart(&mut app, p, MULTI_CLICK_SECS + 0.05);
    let sent = app.take_sent();
    assert!(!sent.contains(&reveal(4)), "4 opened: {sent:?}");
    assert!(!sent.contains(&reveal(5)), "5 opened: {sent:?}");
    assert_eq!(listed(&app), [term(2), term(4), term(5)]);
    assert_eq!(selected_terminal(&app), Some(term(5)));
}

/// A key that moves the selection between the two clicks rebuilds the list
/// at once (the pin goes with the key), so the second press is a single
/// click on the row now under the pointer (5), and nothing opens.
#[test]
fn a_key_between_two_clicks_below_a_pinned_row_rebuilds_at_once() {
    use crate::input_router::MULTI_CLICK_SECS;
    let mut app = with_a_pinned_row();
    let p = row_center(&app, 4);
    clicks_apart_with(&mut app, p, MULTI_CLICK_SECS - 0.05, |app, t0| {
        app.overview_frame_at(t0 + 0.15, &[key(Key::ArrowDown, Modifiers::NONE)], |_| {});
        assert_eq!(selected_terminal(app), Some(term(5)));
        assert_eq!(
            listed(app),
            [term(2), term(4), term(5)],
            "the key's rebuild waits for nothing"
        );
    });
    let sent = app.take_sent();
    assert!(!sent.contains(&reveal(4)), "4 opened: {sent:?}");
    assert!(!sent.contains(&reveal(5)), "5 opened: {sent:?}");
    assert_eq!(selected_terminal(&app), Some(term(5)));
}

/// A click on a row, one on blank panel space, then one on the row again,
/// all within `MULTI_CLICK_SECS`: no double click (a press elsewhere ends
/// the row's count, as it does in a pane).
#[test]
fn a_click_elsewhere_between_two_clicks_on_a_row_is_no_double_click() {
    let mut app = with_two_cards();
    let row = {
        let ov = app.overview.as_ref().expect("open");
        let tops = ov.row_tops();
        let list = layout().list;
        pos2(
            list.center().x,
            list.top() + f32::midpoint(tops[4], tops[5]),
        )
    };
    let panel = layout().panel;
    let blank = pos2(panel.left() + 6.0, panel.center().y);
    let button = |pos, pressed| Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    let t0 = app.ctx.input(|i| i.time) + 1.0;
    for (dt, events) in [
        (0.0, vec![Event::PointerMoved(row), button(row, true)]),
        (0.05, vec![button(row, false)]),
        (0.1, vec![Event::PointerMoved(blank), button(blank, true)]),
        (0.15, vec![button(blank, false)]),
        (0.2, vec![Event::PointerMoved(row), button(row, true)]),
        (0.25, vec![button(row, false)]),
        (0.35, vec![]),
    ] {
        app.overview_frame_at(t0 + dt, &events, |_| {});
    }
    let sent = app.take_sent();
    assert!(
        !sent.contains(&ClientMsg::Reveal {
            term: term(3),
            activation_token: None,
        }),
        "opened: {sent:?}"
    );
}

/// A click on a row, one on a status heading (a row that does nothing),
/// then one on the row again, all within `MULTI_CLICK_SECS`: no double
/// click (the heading ends the row's count, as a press off the rows does).
#[test]
fn a_click_on_a_heading_between_two_clicks_on_a_row_is_no_double_click() {
    let mut app = with_overview();
    let mut view = jetty_view(&app);
    let mut tab = OverviewTab::default();
    tab.id = TabId::from(11);
    tab.terminals = vec![overview_term(term(3), StatusView::Done)];
    let mut docs = OverviewWorkspace::default();
    docs.id = WorkspaceId::from(99);
    docs.name = "docs".to_owned();
    docs.tabs = vec![tab];
    view.workspaces.push(docs);
    app.overview_view(view);
    app.refresh_overview();
    for _ in 0..2 {
        app.overview_frame(&[], |_| {});
    }
    app.take_sent();
    let (row, heading) = {
        let ov = app.overview.as_ref().expect("open");
        let rows = ov.rows();
        let find = |p: &dyn Fn(&Row) -> bool| {
            rows.iter()
                .position(p)
                .unwrap_or_else(|| panic!("{rows:?}"))
        };
        let x = find(&|r| matches!(r, Row::Terminal { id, .. } if *id == term(3)));
        let h = find(&|r| matches!(r, Row::StatusHeader { .. }));
        let tops = ov.row_tops();
        let list = layout().list;
        let at = |i: usize| {
            pos2(
                list.center().x,
                list.top() + f32::midpoint(tops[i], tops[i + 1]),
            )
        };
        (at(x), at(h))
    };
    let button = |pos, pressed| Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    let t0 = app.ctx.input(|i| i.time) + 1.0;
    for (dt, events) in [
        (0.0, vec![Event::PointerMoved(row), button(row, true)]),
        (0.05, vec![button(row, false)]),
        (
            0.1,
            vec![Event::PointerMoved(heading), button(heading, true)],
        ),
        (0.15, vec![button(heading, false)]),
        (0.2, vec![Event::PointerMoved(row), button(row, true)]),
        (0.25, vec![button(row, false)]),
        (0.35, vec![]),
    ] {
        app.overview_frame_at(t0 + dt, &events, |_| {});
    }
    let sent = app.take_sent();
    assert!(
        !sent.contains(&ClientMsg::Reveal {
            term: term(3),
            activation_token: None,
        }),
        "opened: {sent:?}"
    );
}

/// Resize mode set as the notice test sets it.
fn in_resize_mode() -> ClientApp {
    let mut app = ClientApp::for_test();
    app.show(split(SplitDir::Right, term(1), term(2)));
    app.add_term(term(1), term_view(80, 24, 0, 0));
    app.add_term(term(2), term_view(80, 24, 0, 0));
    app.resize_mode = app.active_tab_id();
    assert!(app.resize_mode.is_some());
    app
}

#[test]
fn resize_mode_ends_when_the_overview_opens() {
    // By the command (Workspace menu, palette).
    let mut app = in_resize_mode();
    app.run(crate::menus::Command::OpenOverview);
    assert!(app.overview.is_some());
    app.key_frame(Vec::new());
    assert!(app.resize_mode.is_none(), "after the command");
    app.close_overview();
    app.key_frame(Vec::new());
    assert!(app.resize_mode.is_none(), "after the Overview closes");

    // By `open_overview` itself (the tray's path).
    let mut app = in_resize_mode();
    app.open_overview(OverviewRequest::Show);
    app.key_frame(Vec::new());
    assert!(app.resize_mode.is_none(), "after open_overview");
    app.close_overview();
    app.key_frame(Vec::new());
    assert!(app.resize_mode.is_none(), "after the Overview closes");
}

#[test]
fn the_overview_opens_with_the_remembered_grouping_and_folds() {
    let mut app = ClientApp::for_test();
    app.client_state.overview = jetty_core::OverviewLayout {
        group: jetty_core::OverviewGrouping::Workspace,
        quiet_folded: false,
        closed_folded: true,
    };
    app.show(split(SplitDir::Right, term(1), term(2)));
    app.open_overview(OverviewRequest::Show);
    let ov = app.overview.as_ref().expect("open");
    assert_eq!(ov.list_options().group, GroupBy::Workspace);
    assert_eq!(ov.layout(), app.client_state.overview);
}

#[test]
fn a_grouping_or_fold_change_is_remembered_but_not_the_filter_or_search() {
    let mut app = with_overview();
    if let Some(ov) = app.overview.as_mut() {
        ov.set_group(GroupBy::Workspace);
        ov.toggle_closed();
    }
    app.overview_frame(&[], |_| {});
    let remembered = app.client_state.overview;
    assert_eq!(remembered.group, jetty_core::OverviewGrouping::Workspace);
    assert!(remembered.closed_folded);
    assert!(remembered.quiet_folded, "untouched");
    // Show and the search stay with this window.
    if let Some(ov) = app.overview.as_mut() {
        ov.set_filter(crate::overview::StateFilter::Only(StatusView::Failed));
    }
    app.overview_frame(&[], |_| {});
    assert_eq!(app.client_state.overview, remembered);
    // A window opened next (a fresh app with this state) starts unfiltered.
    let mut next = ClientApp::for_test();
    next.client_state = app.client_state;
    next.show(split(SplitDir::Right, term(1), term(2)));
    next.open_overview(OverviewRequest::Show);
    let opts = next.overview.as_ref().expect("open").list_options();
    assert_eq!(opts.group, GroupBy::Workspace);
    assert_eq!(opts.filter, crate::overview::StateFilter::All);
    assert_eq!(opts.query, "");
}
