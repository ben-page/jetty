//! The Overview preview's hold on its terminal's size, through the real
//! `ClientApp` and its frame order (see `test_support::window_frame`): the
//! preview resizes the terminal to its fit while it has the keyboard, the
//! pane pass leaves a held terminal alone, and every end of the hold gives
//! the terminal its pane's size back (or tells the server, for a terminal
//! outside this window's workspace).

use crossbeam_channel::unbounded;
use egui::{Rect, pos2};
use jetty_core::grid_dims;
use jetty_protocol::{
    AttachTo, ClientMsg, LayoutNode, OverviewRequest, OverviewTab, OverviewView, OverviewWorkspace,
    ServerMsg, SplitDir, StatusView, TabId, TabView, TerminalId, WindowId, WorkspaceId,
};

use super::ClientApp;
use super::empty_window::EmptyWindow;
use super::overview_tests::{jetty_view, overview_term, with_overview};
use super::test_support::{AREA, CELL_PX, split, term};
use crate::overview::{Focus, GroupBy, Row};

/// The grid size a rect of points holds (one pixel per point in tests).
fn dims(r: Rect) -> (u16, u16) {
    let px = jetty_core::Rect {
        x: 0.0,
        y: 0.0,
        w: r.width(),
        h: r.height(),
    };
    grid_dims(px, CELL_PX.0, CELL_PX.1)
}

/// `t`'s pane grid size.
fn pane_size(app: &ClientApp, t: TerminalId) -> (u16, u16) {
    dims(app.pane_rects(t).0)
}

/// The preview's fit: the grid size of its grid rect over [`AREA`].
fn preview_fit(app: &ClientApp) -> (u16, u16) {
    fit_in(app, AREA)
}

/// The preview's fit in a window of `screen`.
fn fit_in(app: &ClientApp, screen: Rect) -> (u16, u16) {
    dims(app.overview_layout(screen, screen).expect("open").1)
}

fn resize(t: TerminalId, (cols, rows): (u16, u16)) -> ClientMsg {
    ClientMsg::Resize {
        term: t,
        cols,
        rows,
    }
}

/// The sent messages about terminal sizes: resizes and releases.
fn size_msgs(sent: Vec<ClientMsg>) -> Vec<ClientMsg> {
    sent.into_iter()
        .filter(|m| {
            matches!(
                m,
                ClientMsg::Resize { .. } | ClientMsg::ReleasePreviewSize { .. }
            )
        })
        .collect()
}

/// A workspace `other` with terminal 9, shown in window 2 (not this one).
fn other_workspace() -> OverviewWorkspace {
    let mut tab = OverviewTab::default();
    tab.id = TabId::from(12);
    tab.terminals = vec![overview_term(term(9), StatusView::Idle)];
    let mut other = OverviewWorkspace::default();
    other.id = WorkspaceId::from(98);
    other.name = "other".to_owned();
    other.window = Some(WindowId::from(2));
    other.tabs = vec![tab];
    other
}

/// Selects `t`'s row in the Overview, so the preview shows `t`.
fn select_term(app: &mut ClientApp, t: TerminalId) {
    let ov = app.overview.as_mut().expect("open");
    // Grouped by workspace every terminal has a row (by status the idle
    // ones fold away).
    ov.set_group(GroupBy::Workspace);
    app.refresh_overview();
    let ov = app.overview.as_mut().expect("open");
    let row = ov
        .rows()
        .iter()
        .position(|r| matches!(r, Row::Terminal { id, .. } if *id == t))
        .expect("the terminal's row");
    ov.select(row);
    assert_eq!(ov.preview, Some(t));
}

fn set_focus(app: &mut ClientApp, focus: Focus) {
    app.overview.as_mut().expect("open").focus = focus;
}

/// [`with_overview`] (terminals 1 and 2, the Overview open previewing 1)
/// after one window frame, so the pane pass has sent both panes' sizes.
fn with_preview() -> ClientApp {
    let mut app = with_overview();
    select_term(&mut app, term(1));
    app.window_frame();
    let sent = size_msgs(app.take_sent());
    assert_eq!(
        sent,
        vec![
            resize(term(1), pane_size(&app, term(1))),
            resize(term(2), pane_size(&app, term(2)))
        ]
    );
    app
}

/// [`with_preview`] with the keyboard in the preview for one frame: the
/// preview holds terminal 1.
fn held() -> ClientApp {
    let mut app = with_preview();
    set_focus(&mut app, Focus::Preview);
    app.window_frame();
    app.take_sent();
    assert!(app.preview_hold.is_some(), "the preview holds terminal 1");
    app
}

#[test]
fn focusing_the_preview_resizes_to_its_fit() {
    let mut app = with_preview();
    let fit = preview_fit(&app);
    let pane = pane_size(&app, term(1));
    assert!(fit.0 < pane.0, "fit {fit:?}, pane {pane:?}");

    set_focus(&mut app, Focus::Preview);
    app.window_frame();
    assert_eq!(app.take_sent(), vec![resize(term(1), fit)]);
    assert_eq!(app.preview_hold, Some((term(1), fit)));
}

#[test]
fn the_pane_pass_leaves_a_held_terminal_alone() {
    let mut app = held();
    // The panes change size under the Overview: terminal 2's goes out,
    // terminal 1 keeps the preview's.
    app.layout_geometry(Rect::from_min_max(pos2(0.0, 0.0), pos2(1000.0, 700.0)));
    let two = pane_size(&app, term(2));
    for _ in 0..2 {
        app.window_frame();
    }
    assert_eq!(size_msgs(app.take_sent()), vec![resize(term(2), two)]);
}

#[test]
fn leaving_the_preview_restores_the_pane_size() {
    let mut app = held();
    set_focus(&mut app, Focus::List);
    app.window_frame();
    let pane = pane_size(&app, term(1));
    assert_eq!(size_msgs(app.take_sent()), vec![resize(term(1), pane)]);
    assert_eq!(app.preview_hold, None);
}

#[test]
fn closing_the_overview_restores_the_pane_size() {
    let mut app = held();
    app.close_overview();
    app.window_frame();
    let pane = pane_size(&app, term(1));
    assert_eq!(size_msgs(app.take_sent()), vec![resize(term(1), pane)]);
    assert_eq!(app.preview_hold, None);
}

#[test]
fn releasing_another_windows_terminal_sends_release() {
    let mut app = with_preview();
    // Window 2's workspace, with terminal 9: outside this window's.
    let mut view = jetty_view(&app);
    view.workspaces.push(other_workspace());
    app.overview_view(view);
    app.refresh_overview();
    select_term(&mut app, term(9));
    app.window_frame();
    app.take_sent();
    let fit = preview_fit(&app);

    set_focus(&mut app, Focus::Preview);
    app.window_frame();
    set_focus(&mut app, Focus::List);
    app.window_frame();
    assert_eq!(
        size_msgs(app.take_sent()),
        vec![
            resize(term(9), fit),
            ClientMsg::ReleasePreviewSize { term: term(9) }
        ]
    );
    assert_eq!(app.preview_hold, None);
}

#[test]
fn size_released_resends_the_pane_size() {
    let mut app = with_preview();
    app.inbox.push(ServerMsg::SizeReleased { term: term(1) });
    app.drain();
    app.window_frame();
    app.window_frame();
    let pane = pane_size(&app, term(1));
    assert_eq!(size_msgs(app.take_sent()), vec![resize(term(1), pane)]);
}

#[test]
fn reconnect_forgets_the_hold() {
    let mut app = held();
    app.reset(unbounded().1);
    assert_eq!(app.preview_hold, None);

    app.show(split(SplitDir::Right, term(1), term(2)));
    app.window_frame();
    assert_eq!(
        size_msgs(app.take_sent()),
        vec![
            resize(term(1), pane_size(&app, term(1))),
            resize(term(2), pane_size(&app, term(2)))
        ]
    );
}

#[test]
fn an_overview_window_holds_and_releases_on_close() {
    // `jetty --overview`: no workspace, so every terminal is another
    // window's.
    let mut app = ClientApp::for_test();
    app.empty = EmptyWindow::new(&AttachTo::Overview);
    app.open_overview(OverviewRequest::Show);
    let mut view = OverviewView::default();
    view.workspaces = vec![other_workspace()];
    app.overview_view(view);
    app.refresh_overview();
    select_term(&mut app, term(9));
    app.window_frame();
    app.take_sent();
    let fit = preview_fit(&app);

    set_focus(&mut app, Focus::Preview);
    app.window_frame();
    assert_eq!(size_msgs(app.take_sent()), vec![resize(term(9), fit)]);
    // Closing the overlay closes this window.
    app.close_overlay(false);
    eframe::App::on_exit(&mut app);
    assert_eq!(
        size_msgs(app.take_sent()),
        vec![ClientMsg::ReleasePreviewSize { term: term(9) }]
    );
}

#[test]
fn a_new_fit_during_the_hold_is_sent() {
    let mut app = held();
    let smaller = Rect::from_min_max(pos2(0.0, 0.0), pos2(1000.0, 700.0));
    let fit = fit_in(&app, smaller);
    assert_ne!(fit, preview_fit(&app));
    app.window_frame_in(smaller);
    assert_eq!(size_msgs(app.take_sent()), vec![resize(term(1), fit)]);
    assert_eq!(app.preview_hold, Some((term(1), fit)));
}

#[test]
fn moving_the_selection_ends_the_old_hold_before_the_new_one() {
    let mut app = with_preview();
    let mut view = jetty_view(&app);
    view.workspaces.push(other_workspace());
    app.overview_view(view);
    app.refresh_overview();
    select_term(&mut app, term(9));
    app.window_frame();
    set_focus(&mut app, Focus::Preview);
    app.window_frame();
    let fit = preview_fit(&app);
    assert_eq!(size_msgs(app.take_sent()), vec![resize(term(9), fit)]);

    // The keyboard stays in the preview as the selection moves: 9 is
    // released before 1 takes the preview's size.
    select_term(&mut app, term(1));
    set_focus(&mut app, Focus::Preview);
    app.window_frame();
    assert_eq!(
        size_msgs(app.take_sent()),
        vec![
            ClientMsg::ReleasePreviewSize { term: term(9) },
            resize(term(1), fit)
        ]
    );

    // And back: 1 is let go (the pane pass sends its pane size, after the
    // new hold's resize in the same frame).
    select_term(&mut app, term(9));
    set_focus(&mut app, Focus::Preview);
    app.window_frame();
    assert_eq!(
        size_msgs(app.take_sent()),
        vec![
            resize(term(9), fit),
            resize(term(1), pane_size(&app, term(1)))
        ]
    );
}

#[test]
fn size_released_during_this_windows_hold_resends_the_fit() {
    // This window's preview holds its terminal 1; another window's preview
    // took 1 and let go: 1 is at that window's fit, so the hold sends again.
    let mut app = held();
    let fit = preview_fit(&app);
    app.inbox.push(ServerMsg::SizeReleased { term: term(1) });
    app.drain();
    app.window_frame();
    app.window_frame();
    assert_eq!(size_msgs(app.take_sent()), vec![resize(term(1), fit)]);
    assert_eq!(app.preview_hold, Some((term(1), fit)));
}

/// A window with two tabs: the shown one splits terminals 1 and 2, the
/// other holds terminal 3, shown once (so its size was sent) and then
/// left; the Overview is open, grouped by workspace, previewing 3.
/// Returns the app and terminal 3's last-sent size.
fn with_hidden_tab() -> (ClientApp, (u16, u16)) {
    let mut app = ClientApp::for_test();
    let mut ws = split(SplitDir::Right, term(1), term(2));
    let mut tab = TabView::default();
    tab.layout.nodes = vec![LayoutNode::Leaf(term(3))];
    tab.focused = term(3);
    ws.tabs.push(tab);
    ws.active_tab = 1;
    app.show(ws.clone());
    app.window_frame();
    let three = pane_size(&app, term(3));
    ws.active_tab = 0;
    app.show(ws);
    app.window_frame();
    app.take_sent();

    app.open_overview(OverviewRequest::Show);
    let mut view = jetty_view(&app);
    let mut other = OverviewTab::default();
    other.id = TabId::from(13);
    other.terminals = vec![overview_term(term(3), StatusView::Idle)];
    view.workspaces[0].tabs.push(other);
    app.overview_view(view);
    app.refresh_overview();
    select_term(&mut app, term(3));
    app.window_frame();
    app.take_sent();
    (app, three)
}

#[test]
fn a_hidden_tabs_terminal_gets_its_last_size_back() {
    let (mut app, three) = with_hidden_tab();
    set_focus(&mut app, Focus::Preview);
    app.window_frame();
    let fit = preview_fit(&app);
    assert_eq!(size_msgs(app.take_sent()), vec![resize(term(3), fit)]);

    set_focus(&mut app, Focus::List);
    app.window_frame();
    app.window_frame();
    assert_eq!(size_msgs(app.take_sent()), vec![resize(term(3), three)]);
}

#[test]
fn size_released_resends_a_hidden_tabs_last_size() {
    let (mut app, three) = with_hidden_tab();
    app.inbox.push(ServerMsg::SizeReleased { term: term(3) });
    app.drain();
    app.window_frame();
    app.window_frame();
    assert_eq!(size_msgs(app.take_sent()), vec![resize(term(3), three)]);
}
