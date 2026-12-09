//! The Overview panel's pointer and dismissal through the real `ClientApp`
//! and real egui passes (see `test_support`): a click on the scrim closes
//! the panel, a click inside it does not, Clear all sends `MarkAllSeen`, and
//! a click or Escape that dismisses a menu leaves the panel open.

use egui::{Event, Id, Key, LayerId, Modifiers, Order, PointerButton, Popup, Pos2, pos2};
use jetty_protocol::{
    ClientMsg, OverviewRequest, OverviewTab, OverviewTerminal, OverviewView, OverviewWorkspace,
    SplitDir, StatusView, TabId, TerminalId, WindowId,
};

use super::ClientApp;
use super::test_support::{AREA, split, term, term_view};
use crate::overview::frame;

/// A spot on the scrim, outside the panel.
const ON_SCRIM: Pos2 = pos2(20.0, 20.0);

fn overview_term(id: TerminalId, status: StatusView) -> OverviewTerminal {
    let mut t = OverviewTerminal::default();
    t.view.id = id;
    t.view.status = status;
    t.title = "zsh".to_owned();
    t
}

/// A window showing terminals 1 and 2 side by side, with the Overview open
/// over it and a view listing both (terminal 2 Done, so Clear all shows),
/// drawn twice so egui knows the panel's widgets.
fn with_overview() -> ClientApp {
    let mut app = ClientApp::for_test();
    app.show(split(SplitDir::Right, term(1), term(2)));
    app.add_term(term(1), term_view(80, 24, 0, 0));
    app.add_term(term(2), term_view(80, 24, 0, 0));
    app.open_overview(OverviewRequest::Show);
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
    app.overview_view(view);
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
