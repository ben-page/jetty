//! The overlay's tests: focus, keys, preview subscription, opening and
//! closing, dialogs and the outcomes the app carries out. Logic level only:
//! drawing is checked by hand.

use std::time::{Duration, Instant};

use egui::{Event, Key, Modifiers};
use jetty_config::{Action, Chord, default_bindings, parse_chord};
use jetty_protocol::{
    AttachTo, ClientMsg, CursorView, KeyEvent, KeyKind, OverviewRequest, OverviewView, RowBuilder,
    StatusView, Style, TermUpdate, TerminalId, WorkspaceId,
};
use jetty_render::GridView;

use super::dialogs::OverviewDialog;
use super::overlay::{
    Effect, Focus, OverviewState, SEEN_DWELL, ToolbarItem, UpdateRoute, route_update,
};
use super::preview::PreviewGrid;
use super::tests::{tab, term, view, ws};
use super::{GroupBy, ListOptions, Row, StateFilter, quit_all_text, visible_rows};
use crate::app::WindowTarget;
use crate::input::key_event;
use crate::key_tags::KeyTagger;

const CTRL_SHIFT: Modifiers = Modifiers {
    alt: false,
    ctrl: true,
    shift: true,
    mac_cmd: false,
    command: true,
};

fn t(n: u64) -> TerminalId {
    TerminalId::from(n)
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

/// This window shows workspace 1 (terminals 1 and 2, in two tabs, 2 busy);
/// window 2 shows workspace 2 (terminal 3 needs you); workspace 3 is
/// detached (terminal 4 done).
fn sample() -> OverviewView {
    let mut busy = term(2, "cargo watch", StatusView::Working);
    busy.busy = true;
    view(vec![
        ws(
            1,
            "jetty",
            Some(1),
            None,
            vec![
                tab(10, "zsh", vec![term(1, "zsh", StatusView::Idle)]),
                tab(11, "build", vec![busy]),
            ],
        ),
        ws(
            2,
            "docs",
            Some(2),
            None,
            vec![tab(
                20,
                "claude",
                vec![term(3, "claude", StatusView::NeedsYou)],
            )],
        ),
        ws(
            3,
            "ops",
            None,
            Some(100),
            vec![tab(30, "logs", vec![term(4, "logs", StatusView::Done)])],
        ),
    ])
}

#[allow(clippy::unnecessary_wraps)] // reads as the argument it stands for
fn mine() -> Option<WorkspaceId> {
    Some(WorkspaceId::from(1))
}

/// The workspace view, which most tests use.
fn by_workspace() -> ListOptions {
    ListOptions {
        group: GroupBy::Workspace,
        ..ListOptions::default()
    }
}

/// The overlay opened in window 1 with terminal 1 focused, the view in,
/// and its opening messages taken.
fn open() -> OverviewState {
    let mut s = OverviewState::new(
        OverviewRequest::Show,
        Some(t(1)),
        &default_bindings(),
        by_workspace(),
    );
    s.set_view(sample());
    s.refresh(&[], mine());
    s.take_effects();
    s
}

fn sent(s: &mut OverviewState) -> Vec<ClientMsg> {
    s.take_effects()
        .into_iter()
        .filter_map(|e| match e {
            Effect::Send(m) => Some(m),
            _ => None,
        })
        .collect()
}

fn row_of(s: &OverviewState, id: u64) -> usize {
    s.rows()
        .iter()
        .position(|r| matches!(r, Row::Terminal { id: x, .. } if *x == t(id)))
        .expect("the terminal's row")
}

/// One event in a frame of its own.
fn press(s: &mut OverviewState, ev: &Event) {
    s.key(ev, None, &mut KeyTagger::default(), true);
    s.finish_keys(&mut KeyTagger::default());
}

/// The overlay with terminal 3 (another window's) selected and the
/// keyboard in the preview.
fn previewing_3() -> OverviewState {
    let mut s = open();
    s.select(row_of(&s, 3));
    s.focus = Focus::Preview;
    s.take_effects();
    s
}

/// The key event the client sends for a press of `key` that types nothing.
fn key_press(key: Key, modifiers: Modifiers) -> KeyEvent {
    key_event(key, None, modifiers, KeyKind::Press, "").expect("a key event")
}

fn send_key(term: u64, event: KeyEvent) -> Effect {
    Effect::Send(ClientMsg::Key {
        term: t(term),
        event,
    })
}

fn send_text(term: u64, text: &str) -> Effect {
    Effect::Send(ClientMsg::Text {
        term: t(term),
        text: text.into(),
    })
}

#[test]
fn focus_cycles_list_toolbar_preview() {
    assert_eq!(Focus::List.next(), Focus::Toolbar);
    assert_eq!(Focus::Toolbar.next(), Focus::Preview);
    assert_eq!(Focus::Preview.next(), Focus::List);
    assert_eq!(Focus::List.prev(), Focus::Preview);
    assert_eq!(Focus::Preview.prev(), Focus::Toolbar);
    assert_eq!(Focus::Toolbar.prev(), Focus::List);

    let mut s = open();
    assert_eq!(s.focus, Focus::List);
    let ctrl_tab = key(Key::Tab, Modifiers::CTRL);
    press(&mut s, &ctrl_tab);
    assert_eq!(s.focus, Focus::Toolbar);
    press(&mut s, &ctrl_tab);
    assert_eq!(s.focus, Focus::Preview);
    // In the preview Ctrl+Tab still cycles: it never reaches the terminal.
    press(&mut s, &ctrl_tab);
    assert_eq!(s.focus, Focus::List);
    press(&mut s, &key(Key::Tab, CTRL_SHIFT));
    assert_eq!(s.focus, Focus::Preview);
    assert_eq!(s.take_effects(), vec![]);
}

#[test]
fn only_the_preview_with_the_keys_is_typed_into() {
    let mut s = previewing_3();
    assert_eq!(s.typing_target(), Some(t(3)));
    s.focus = Focus::List;
    assert_eq!(s.typing_target(), None);
    s.focus = Focus::Toolbar;
    assert_eq!(s.typing_target(), None);
}

#[test]
fn escape_closes_only_from_list_or_toolbar() {
    let esc = key(Key::Escape, Modifiers::NONE);
    let mut s = open();
    press(&mut s, &esc);
    assert_eq!(s.take_effects(), vec![Effect::Close]);

    s.focus = Focus::Toolbar;
    press(&mut s, &esc);
    assert_eq!(s.take_effects(), vec![Effect::Close]);

    let mut s = previewing_3();
    press(&mut s, &esc);
    assert_eq!(
        s.take_effects(),
        vec![send_key(3, key_press(Key::Escape, Modifiers::NONE))]
    );
}

#[test]
fn preview_keys_go_to_the_terminal_except_overlay_chords() {
    let mut s = previewing_3();
    press(&mut s, &Event::Text("a".into()));
    press(&mut s, &key(Key::C, Modifiers::CTRL));
    // Another action's chord (Scroll Page Up) is the terminal's here.
    press(&mut s, &key(Key::PageUp, Modifiers::SHIFT));
    assert_eq!(
        s.take_effects(),
        vec![
            send_text(3, "a"),
            send_key(3, key_press(Key::C, Modifiers::CTRL)),
            send_key(3, key_press(Key::PageUp, Modifiers::SHIFT)),
        ]
    );

    // The Overview's binding toggles it through the one owner.
    press(&mut s, &key(Key::O, CTRL_SHIFT));
    assert_eq!(
        s.take_effects(),
        vec![Effect::RunAction(Action::OpenOverview)]
    );

    // Paste asks for the clipboard; the text goes to the previewed terminal.
    press(&mut s, &key(Key::V, CTRL_SHIFT));
    assert_eq!(s.take_effects(), vec![Effect::RequestPaste]);
    press(&mut s, &Event::Paste("hi".into()));
    assert_eq!(
        s.take_effects(),
        vec![Effect::Send(ClientMsg::Paste {
            term: t(3),
            text: "hi".into(),
        })]
    );
    // A paste nobody asked for is dropped.
    press(&mut s, &Event::Paste("stray".into()));
    assert_eq!(s.take_effects(), vec![]);

    // Rebound to Shift+Page Up: that chord now toggles instead of being
    // typed, and Ctrl+Shift+O is the terminal's (its engine decides what it
    // sends).
    let mut rebound: Vec<(Chord, Action)> = default_bindings()
        .into_iter()
        .filter(|(_, a)| *a != Action::OpenOverview)
        .collect();
    rebound.push((
        parse_chord("shift+pageup").expect("chord"),
        Action::OpenOverview,
    ));
    s.set_bindings(&rebound);
    press(&mut s, &key(Key::O, CTRL_SHIFT));
    press(&mut s, &key(Key::PageUp, Modifiers::SHIFT));
    assert_eq!(
        s.take_effects(),
        vec![
            send_key(3, key_press(Key::O, CTRL_SHIFT)),
            Effect::RunAction(Action::OpenOverview),
        ]
    );
}

#[test]
fn a_preview_key_goes_with_its_text_and_owes_its_release() {
    let mut s = previewing_3();
    let release = |k| Event::Key {
        key: k,
        physical_key: None,
        pressed: false,
        repeat: false,
        modifiers: Modifiers::NONE,
    };
    // One frame: the press and the text it typed are one key event.
    s.key(
        &key(Key::A, Modifiers::NONE),
        None,
        &mut KeyTagger::default(),
        true,
    );
    s.key(
        &Event::Text("a".into()),
        None,
        &mut KeyTagger::default(),
        true,
    );
    s.finish_keys(&mut KeyTagger::default());
    let a = key_event(Key::A, None, Modifiers::NONE, KeyKind::Press, "a").expect("event");
    assert_eq!(s.take_effects(), vec![send_key(3, a)]);
    assert_eq!(s.typed, Some(t(3)));

    // Its release is sent, even with the keyboard out of the preview.
    s.focus = Focus::List;
    press(&mut s, &release(Key::A));
    let a_up = key_event(Key::A, None, Modifiers::NONE, KeyKind::Release, "").expect("event");
    assert_eq!(s.take_effects(), vec![send_key(3, a_up)]);

    // A press whose preview changes before the release: the release is not
    // sent to the new preview.
    s.focus = Focus::Preview;
    press(&mut s, &key(Key::Escape, Modifiers::NONE));
    s.take_effects();
    s.select(row_of(&s, 4));
    s.take_effects();
    press(&mut s, &release(Key::Escape));
    assert_eq!(s.take_effects(), vec![]);
}

#[test]
fn selection_change_sends_preview_for_own_terminals_too() {
    let mut s = OverviewState::new(
        OverviewRequest::Show,
        Some(t(1)),
        &default_bindings(),
        by_workspace(),
    );
    s.set_view(sample());
    s.refresh(&[], mine());
    // Opened on this window's focused terminal: the server learns it is
    // the one looked at, but streams nothing it already streams.
    assert_eq!(s.preview, Some(t(1)));
    assert_eq!(
        sent(&mut s),
        vec![
            ClientMsg::SubscribeOverview { on: true },
            ClientMsg::Preview { term: Some(t(1)) },
        ]
    );
    assert!(!s.streams(t(1)));

    // Another own terminal: its preview once, and no stream stopped.
    s.select(row_of(&s, 2));
    assert_eq!(
        s.take_effects(),
        vec![Effect::Send(ClientMsg::Preview { term: Some(t(2)) })]
    );
    assert!(!s.streams(t(2)));
    s.select(row_of(&s, 2));
    assert_eq!(s.take_effects(), vec![]);

    // Another window's terminal: streamed.
    s.select(row_of(&s, 3));
    assert_eq!(
        s.take_effects(),
        vec![Effect::Send(ClientMsg::Preview { term: Some(t(3)) })]
    );
    assert!(s.streams(t(3)));
    // A new view with the same selection: nothing again.
    s.set_view(sample());
    s.refresh(&[], mine());
    assert_eq!(s.take_effects(), vec![]);

    // Back to an own terminal: 3's stream stops.
    s.select(row_of(&s, 1));
    assert_eq!(
        s.take_effects(),
        vec![
            Effect::StreamStopped(t(3)),
            Effect::Send(ClientMsg::Preview { term: Some(t(1)) }),
        ]
    );
    assert_eq!(s.streamed(), None);

    // Down from terminal 2 lands on the docs section (no preview), then 3.
    s.select(row_of(&s, 2));
    s.take_effects();
    press(&mut s, &key(Key::ArrowDown, Modifiers::NONE));
    assert_eq!(s.preview, None);
    assert_eq!(sent(&mut s), vec![ClientMsg::Preview { term: None }]);
    press(&mut s, &key(Key::ArrowDown, Modifiers::NONE));
    assert_eq!(s.preview, Some(t(3)));
    assert_eq!(sent(&mut s), vec![ClientMsg::Preview { term: Some(t(3)) }]);
}

#[test]
fn an_own_background_tab_preview_reads_the_window_copy_its_stream_feeds() {
    // Terminal 2 is in this window's workspace, in a tab that may be in the
    // background: the server streams it for the preview (it is in no
    // visible pane), and its updates go to the window's copy, which is the
    // screen the preview reads for an own terminal.
    let mut s = open();
    s.select(row_of(&s, 2));
    assert_eq!(sent(&mut s), vec![ClientMsg::Preview { term: Some(t(2)) }]);
    assert_eq!(
        route_update(t(2), true, true, s.streamed(), &[]),
        UpdateRoute::Window
    );
    let mut copy = crate::term_view::TermView::default();
    copy.apply(&update(2, 1));
    let screen = s.screen(Some(&copy)).expect("the window's copy");
    assert!(std::ptr::eq(screen, &raw const copy));
    // The resubscribe after a reconnect asks for it again.
    assert_eq!(
        s.resubscribe(),
        vec![
            ClientMsg::SubscribeOverview { on: true },
            ClientMsg::Preview { term: Some(t(2)) },
        ]
    );
}

#[test]
fn selection_follows_its_row_when_the_view_changes() {
    let mut s = open();
    s.select(row_of(&s, 4));
    s.take_effects();
    let mut v = sample();
    // A new workspace shown first moves every row down.
    v.workspaces.insert(
        0,
        ws(
            9,
            "new",
            Some(9),
            None,
            vec![tab(90, "x", vec![term(9, "x", StatusView::Idle)])],
        ),
    );
    s.set_view(v);
    s.refresh(&[], mine());
    assert_eq!(s.selected, Some(row_of(&s, 4)));
    assert_eq!(s.preview, Some(t(4)));
    assert_eq!(sent(&mut s), vec![]);
}

#[test]
fn opening_and_closing_subscribe_and_unsubscribe() {
    let mut s = OverviewState::new(
        OverviewRequest::Show,
        None,
        &default_bindings(),
        by_workspace(),
    );
    assert_eq!(
        s.take_effects(),
        vec![Effect::Send(ClientMsg::SubscribeOverview { on: true })]
    );
    assert_eq!(
        OverviewState::closing(),
        [
            ClientMsg::SubscribeOverview { on: false },
            ClientMsg::Preview { term: None },
        ]
    );
}

#[test]
fn opening_previews_the_focused_terminal_before_the_view_arrives() {
    // The server counts only the preview as looked at while the Overview is
    // open: the focused pane stays looked at from the first message on.
    let mut s = OverviewState::new(
        OverviewRequest::Show,
        Some(t(1)),
        &default_bindings(),
        by_workspace(),
    );
    assert_eq!(s.preview, Some(t(1)));
    assert_eq!(
        sent(&mut s),
        vec![
            ClientMsg::SubscribeOverview { on: true },
            ClientMsg::Preview { term: Some(t(1)) },
        ]
    );
    assert_eq!(
        s.resubscribe(),
        vec![
            ClientMsg::SubscribeOverview { on: true },
            ClientMsg::Preview { term: Some(t(1)) },
        ]
    );
    // The first selection is that terminal: nothing to send again.
    s.set_view(sample());
    s.refresh(&[], mine());
    assert_eq!(s.selected, Some(row_of(&s, 1)));
    assert_eq!(s.take_effects(), vec![]);
    assert!(!s.streams(t(1)));

    // A focused terminal the list leaves out: the first selection differs
    // and is sent.
    let mut s = OverviewState::new(
        OverviewRequest::Show,
        Some(t(1)),
        &default_bindings(),
        ListOptions {
            filter: StateFilter::Only(StatusView::NeedsYou),
            ..by_workspace()
        },
    );
    s.take_effects();
    s.set_view(sample());
    s.refresh(&[], mine());
    assert_eq!(s.preview, Some(t(3)));
    assert_eq!(sent(&mut s), vec![ClientMsg::Preview { term: Some(t(3)) }]);
}

#[test]
fn a_link_that_becomes_live_gets_the_subscription_and_preview_again() {
    // Opened before the link was live: the opening subscribe was dropped.
    let s = OverviewState::new(
        OverviewRequest::Show,
        None,
        &default_bindings(),
        by_workspace(),
    );
    assert_eq!(
        s.resubscribe(),
        vec![ClientMsg::SubscribeOverview { on: true }]
    );
    // A streamed preview is asked for again too.
    let mut s = open();
    s.select(row_of(&s, 4));
    s.take_effects();
    assert_eq!(
        s.resubscribe(),
        vec![
            ClientMsg::SubscribeOverview { on: true },
            ClientMsg::Preview { term: Some(t(4)) },
        ]
    );
}

#[test]
fn overlay_never_sends_resize() {
    let mut all = Vec::new();
    let mut s = OverviewState::new(
        OverviewRequest::Show,
        Some(t(1)),
        &default_bindings(),
        by_workspace(),
    );
    s.set_view(sample());
    s.refresh(&[], mine());
    all.extend(sent(&mut s));
    for i in 0..s.rows().len() {
        s.select(i);
        all.extend(sent(&mut s));
    }
    for k in [
        Key::ArrowUp,
        Key::ArrowDown,
        Key::PageUp,
        Key::PageDown,
        Key::Home,
        Key::End,
    ] {
        press(&mut s, &key(k, Modifiers::NONE));
        all.extend(sent(&mut s));
    }
    s.select(row_of(&s, 3));
    s.focus = Focus::Preview;
    for k in [Key::PageUp, Key::PageDown, Key::ArrowUp, Key::Enter] {
        press(&mut s, &key(k, Modifiers::NONE));
        press(&mut s, &key(k, Modifiers::SHIFT));
    }
    all.extend(sent(&mut s));
    all.extend(OverviewState::closing());
    assert!(all.contains(&ClientMsg::Preview { term: Some(t(3)) }));
    let bad: Vec<&ClientMsg> = all
        .iter()
        .filter(|m| {
            matches!(
                m,
                ClientMsg::Resize { .. }
                    | ClientMsg::Scroll { .. }
                    | ClientMsg::ScrollToBottom { .. }
                    | ClientMsg::ScrollToOffset { .. }
                    | ClientMsg::Mouse { .. }
            )
        })
        .collect();
    assert!(bad.is_empty(), "{bad:?}");
}

#[test]
fn visible_rows_keeps_the_cursor_row() {
    // The grid fits: every row.
    assert_eq!(visible_rows(10, 24, 3), 0..10);
    assert_eq!(visible_rows(24, 24, 23), 0..24);
    // Cursor near the bottom: bottom-anchored.
    assert_eq!(visible_rows(50, 20, 49), 30..50);
    assert_eq!(visible_rows(50, 20, 35), 30..50);
    assert_eq!(visible_rows(50, 20, 30), 30..50);
    // Cursor higher up: the view ends at the cursor row.
    assert_eq!(visible_rows(50, 20, 29), 10..30);
    assert_eq!(visible_rows(50, 20, 5), 0..20);
    assert_eq!(visible_rows(50, 20, 0), 0..20);
    // A cursor past the grid counts as its last row; nothing fits: nothing.
    assert_eq!(visible_rows(50, 20, 900), 30..50);
    assert_eq!(visible_rows(50, 0, 10), 0..0);
    assert_eq!(visible_rows(0, 20, 0), 0..0);
}

/// A grid of `rows` rows, row `r` reading `r` in its first cell.
fn numbered(cols: u16, rows: u16, cursor_row: u16) -> GridView {
    let mut g = GridView::new(cols, rows);
    for r in 0..rows {
        g.row_mut(r)[0].text = r.to_string();
    }
    g.cursor.row = cursor_row;
    g.cursor.col = 1;
    g.cursor.visible = true;
    g.mark_clean();
    g
}

fn first_cells(g: &GridView) -> Vec<String> {
    (0..g.rows()).map(|r| g.row(r)[0].text.clone()).collect()
}

#[test]
fn preview_grid_copies_the_rows_that_fit() {
    let src = numbered(80, 10, 9);
    let mut p = PreviewGrid::default();
    p.sync(t(3), &src, (40, 4));
    assert_eq!((p.grid.cols(), p.grid.rows()), (40, 4));
    assert_eq!(first_cells(&p.grid), ["6", "7", "8", "9"]);
    assert_eq!((p.grid.cursor.row, p.grid.cursor.col), (3, 1));
    assert!(p.grid.cursor.visible);

    // Nothing changed: nothing copied, nothing dirty.
    p.grid.mark_clean();
    p.sync(t(3), &src, (40, 4));
    assert_eq!(p.grid.dirty_rows(), [] as [u16; 0]);

    // Marked stale with every row unchanged: the rows are compared and none is taken for
    // writing, so none turns dirty (the preview copies on every frame it is stale).
    p.mark_stale();
    p.sync(t(3), &src, (40, 4));
    assert_eq!(
        p.grid.dirty_rows(),
        [] as [u16; 0],
        "unchanged rows stay clean"
    );

    // An update marks it stale: only the changed row is dirty.
    let mut src = src;
    src.row_mut(8)[0].text = "x".into();
    p.mark_stale();
    p.sync(t(3), &src, (40, 4));
    assert_eq!(p.grid.dirty_rows(), [2]);
    assert_eq!(first_cells(&p.grid), ["6", "7", "x", "9"]);

    // A cursor past the shown columns is hidden; a grid that fits is whole.
    let mut narrow = numbered(80, 3, 0);
    narrow.cursor.col = 60;
    p.sync(t(4), &narrow, (40, 4));
    assert_eq!((p.grid.cols(), p.grid.rows()), (40, 3));
    assert!(!p.grid.cursor.visible);
}

#[test]
fn confirm_quit_all_request_opens_the_list_dialog() {
    let mut s = OverviewState::new(
        OverviewRequest::ConfirmQuitAll,
        None,
        &default_bindings(),
        by_workspace(),
    );
    // The list needs the view, which follows the subscription.
    assert_eq!(s.dialog, None);
    s.set_view(sample());
    assert_eq!(
        s.dialog,
        Some(OverviewDialog::QuitAll {
            text: quit_all_text(&sample())
        })
    );
    // Only once.
    s.dialog = None;
    s.set_view(sample());
    assert_eq!(s.dialog, None);

    // Asked again while open: at once.
    let mut s = open();
    s.request(OverviewRequest::ConfirmQuitAll);
    assert!(matches!(s.dialog, Some(OverviewDialog::QuitAll { .. })));
    let mut s = open();
    s.request(OverviewRequest::Show);
    assert_eq!(s.dialog, None);
}

#[test]
fn list_keys_open_end_and_rename() {
    let mut s = open();
    // Enter on this window's terminal: reveal it and close.
    press(&mut s, &key(Key::Enter, Modifiers::NONE));
    assert_eq!(
        s.take_effects(),
        vec![
            Effect::Send(ClientMsg::Reveal {
                term: t(1),
                activation_token: None,
            }),
            Effect::Close,
        ]
    );
    // Delete on a busy terminal asks first.
    s.select(row_of(&s, 2));
    s.take_effects();
    press(&mut s, &key(Key::Delete, Modifiers::NONE));
    assert_eq!(s.take_effects(), vec![]);
    assert_eq!(
        s.dialog,
        Some(OverviewDialog::ConfirmEnd {
            text: "\"cargo watch\" is still running. End it?".into(),
            then: ClientMsg::CloseTerminal { term: t(2) },
        })
    );
    // Delete on an idle one ends it at once.
    s.dialog = None;
    s.select(row_of(&s, 1));
    s.take_effects();
    press(&mut s, &key(Key::Delete, Modifiers::NONE));
    assert_eq!(
        s.take_effects(),
        vec![Effect::Send(ClientMsg::CloseTerminal { term: t(1) })]
    );
}

#[test]
fn row_menu_opens_from_the_keyboard_and_runs_its_entry() {
    let mut s = open();
    s.select(row_of(&s, 3));
    s.take_effects();
    press(&mut s, &key(Key::Enter, Modifiers::CTRL));
    let menu = s.menu_actions().expect("the row menu is open").to_vec();
    assert_eq!(menu[0], super::RowAction::Open);
    // Escape closes the menu, not the overlay.
    press(&mut s, &key(Key::Escape, Modifiers::NONE));
    assert!(s.menu_actions().is_none());
    assert_eq!(s.take_effects(), vec![]);

    // The Menu key opens it too; Down then Enter runs the second entry.
    press(&mut s, &key(Key::Menu, Modifiers::NONE));
    let second = s.menu_actions().expect("open")[1];
    assert_eq!(second, super::RowAction::Rename);
    press(&mut s, &key(Key::ArrowDown, Modifiers::NONE));
    press(&mut s, &key(Key::Enter, Modifiers::NONE));
    assert!(s.menu_actions().is_none());
    assert_eq!(
        s.dialog,
        Some(OverviewDialog::Rename {
            tab: jetty_protocol::TabId::from(20),
            title: "claude".into(),
        })
    );
}

#[test]
fn filter_keys_change_the_filter() {
    let mut s = open();
    s.focus = Focus::Toolbar;
    s.toolbar = ToolbarItem::Show;
    press(&mut s, &key(Key::ArrowRight, Modifiers::NONE));
    assert_eq!(s.list.filter, StateFilter::Only(StatusView::NeedsYou));
    s.refresh(&[], mine());
    let terminals: Vec<TerminalId> = s
        .rows()
        .iter()
        .filter_map(|r| match r {
            Row::Terminal { id, .. } => Some(*id),
            _ => None,
        })
        .collect();
    assert_eq!(terminals, [t(3)]);
    press(&mut s, &key(Key::ArrowLeft, Modifiers::NONE));
    assert_eq!(s.list.filter, StateFilter::All);
    press(&mut s, &key(Key::ArrowLeft, Modifiers::NONE));
    assert_eq!(s.list.filter, StateFilter::Only(StatusView::NewOutput));
}

#[test]
fn rows_are_rebuilt_only_when_their_inputs_change() {
    let mut s = open();
    let built = s.rebuilds();
    s.refresh(&[], mine());
    s.refresh(&[], mine());
    assert_eq!(s.rebuilds(), built);
    s.set_filter(StateFilter::Only(StatusView::Done));
    s.refresh(&[], mine());
    assert_eq!(s.rebuilds(), built + 1);
    s.toggle_workspace(WorkspaceId::from(3));
    s.refresh(&[], mine());
    assert_eq!(s.rebuilds(), built + 2);
    s.set_view(sample());
    s.refresh(&[], mine());
    assert_eq!(s.rebuilds(), built + 3);
    s.invalidate();
    s.refresh(&[], mine());
    assert_eq!(s.rebuilds(), built + 4);
}

fn update(term: u64, seq: u64) -> TermUpdate {
    let mut b = RowBuilder::new();
    b.push_cell('$', &[], Style::default());
    let first = b.finish(0);
    let second = b.finish(1);
    let mut u = TermUpdate::default();
    u.term = t(term);
    u.seq = seq;
    u.cols = 4;
    u.rows = 2;
    u.full = true;
    u.changed = vec![first, second];
    u.cursor = CursorView::default();
    u
}

#[test]
fn the_previewed_terminal_streams_into_the_preview_view() {
    let mut s = open();
    // This window's own terminal is not streamed: its screen is here.
    assert!(!s.streams(t(1)));
    s.select(row_of(&s, 3));
    assert!(s.streams(t(3)));
    assert!(!s.streams(t(4)));
    s.apply_preview(&update(3, 7));
    let v = s.preview_view.as_ref().expect("the preview's screen");
    assert_eq!((v.grid.cols(), v.grid.rows()), (4, 2));
    assert_eq!(v.grid.row(0)[0].text, "$");
    // Another terminal selected: the old screen is dropped.
    s.select(row_of(&s, 4));
    assert!(s.preview_view.is_none());
}

#[test]
fn the_preview_is_marked_seen_after_a_focused_dwell() {
    let t0 = Instant::now();
    let mut s = open();
    s.select(row_of(&s, 4));
    s.take_effects();
    // Unfocused time does not count.
    assert_eq!(s.seen(false, t0), vec![]);
    assert_eq!(s.seen(false, t0 + SEEN_DWELL * 2), vec![]);
    let focused_at = t0 + SEEN_DWELL * 2;
    assert_eq!(s.seen(true, focused_at), vec![]);
    assert_eq!(s.dwell_left(focused_at), Some(SEEN_DWELL));
    let almost = focused_at + SEEN_DWELL.saturating_sub(Duration::from_millis(1));
    assert_eq!(s.seen(true, almost), vec![]);
    let due = focused_at + SEEN_DWELL;
    assert_eq!(s.seen(true, due), vec![ClientMsg::MarkSeen { term: t(4) }]);
    assert_eq!(s.seen(true, due), vec![]);
    assert_eq!(s.dwell_left(due), None);
    // Needs you is not cleared by looking.
    s.select(row_of(&s, 3));
    assert_eq!(s.seen(true, due + SEEN_DWELL * 2), vec![]);
}

/// The sample with a second Done terminal (5) in the detached workspace,
/// and terminal 4 as `four`.
fn two_done(four: StatusView) -> OverviewView {
    let mut v = sample();
    v.workspaces[2].tabs[0].terminals = vec![term(4, "logs", four)];
    v.workspaces[2]
        .tabs
        .push(tab(31, "tests", vec![term(5, "tests", StatusView::Done)]));
    v
}

#[test]
fn under_the_done_filter_only_the_dwelled_on_row_is_marked_seen_and_stays() {
    let t0 = Instant::now();
    let mut s = OverviewState::new(
        OverviewRequest::Show,
        Some(t(1)),
        &default_bindings(),
        by_workspace(),
    );
    s.set_view(two_done(StatusView::Done));
    s.set_filter(StateFilter::Only(StatusView::Done));
    s.refresh(&[], mine());
    s.take_effects();
    assert_eq!(s.preview, Some(t(4)));
    assert_eq!(s.seen(true, t0), vec![], "not on sight");
    let due = t0 + SEEN_DWELL;
    assert_eq!(s.seen(true, due), vec![ClientMsg::MarkSeen { term: t(4) }]);

    // The server clears it: the row stays selected (pinned), nothing moves
    // on to terminal 5, and 5 is never marked seen while not dwelled on.
    s.set_view(two_done(StatusView::Idle));
    s.refresh(&[], mine());
    assert_eq!(s.selected, Some(row_of(&s, 4)));
    assert_eq!(s.preview, Some(t(4)));
    assert_eq!(sent(&mut s), vec![], "no new preview");
    assert_eq!(s.seen(true, due + SEEN_DWELL * 5), vec![]);

    // The selection leaving it releases the pin; 5 waits for its own dwell.
    press(&mut s, &key(Key::ArrowDown, Modifiers::NONE));
    s.refresh(&[], mine());
    assert_eq!(s.preview, Some(t(5)));
    assert!(
        !s.rows()
            .iter()
            .any(|r| matches!(r, Row::Terminal { id, .. } if *id == t(4))),
        "the cleared row went with the selection"
    );
    let moved = due + SEEN_DWELL * 5;
    assert_eq!(s.seen(true, moved), vec![]);
    assert_eq!(
        s.seen(true, moved + SEEN_DWELL),
        vec![ClientMsg::MarkSeen { term: t(5) }]
    );
}

#[test]
fn a_filter_change_never_pins_the_selected_row() {
    let mut s = open();
    // Terminal 1 (Idle) is selected; Only(Done) does not keep it.
    s.set_filter(StateFilter::Only(StatusView::Done));
    s.refresh(&[], mine());
    assert!(
        !s.rows()
            .iter()
            .any(|r| matches!(r, Row::Terminal { id, .. } if *id == t(1)))
    );
    assert_eq!(s.preview, Some(t(4)));
}

#[test]
fn typing_into_the_preview_marks_it_seen_at_once() {
    let t0 = Instant::now();
    let mut s = open();
    s.select(row_of(&s, 4));
    s.focus = Focus::Preview;
    s.take_effects();
    assert_eq!(s.seen(true, t0), vec![]);
    press(&mut s, &Event::Text("x".into()));
    assert_eq!(s.take_effects(), vec![send_text(4, "x")]);
    assert_eq!(s.seen(true, t0), vec![ClientMsg::MarkSeen { term: t(4) }]);
}

#[test]
fn outcomes_task_15_carries_out_reach_named_effects() {
    // The app implements these effects' handlers.
    let mut s = open();
    s.select(row_of(&s, 3));
    s.take_effects();
    s.choose(super::RowAction::Open, true);
    assert_eq!(s.take_effects(), vec![Effect::Reveal(t(3))]);
    s.choose(super::RowAction::Open, false);
    assert_eq!(
        s.take_effects(),
        vec![Effect::Reveal(t(3)), Effect::CloseWindow]
    );

    let ops = s
        .rows()
        .iter()
        .position(|r| matches!(r, Row::Workspace { id, .. } if *id == WorkspaceId::from(3)))
        .expect("the detached workspace");
    s.select(ops);
    s.take_effects();
    s.choose(super::RowAction::OpenWorkspace, true);
    assert_eq!(
        s.take_effects(),
        vec![Effect::Launch(WindowTarget::Workspace(WorkspaceId::from(
            3
        )))]
    );
    s.choose(super::RowAction::OpenWorkspace, false);
    assert_eq!(
        s.take_effects(),
        vec![
            Effect::AttachHere(AttachTo::Workspace(WorkspaceId::from(3))),
            Effect::Close,
        ]
    );
}

#[test]
fn late_updates_of_a_stopped_preview_are_dropped_and_the_live_screen_wins() {
    let mut s = open();
    let route = |s: &OverviewState, term: u64, stopped: &[TerminalId]| {
        route_update(t(term), false, true, s.streamed(), stopped)
    };
    // A (terminal 3) is previewed: its updates go to the preview.
    s.select(row_of(&s, 3));
    s.take_effects();
    assert_eq!(route(&s, 3, &[]), UpdateRoute::Preview);
    let mut first = update(3, 1);
    first.modes.app_cursor = true;
    s.apply_preview(&first);

    // B (terminal 4) is previewed: the window learns A's stream stopped,
    // and an update for A still in flight is dropped (no copy is made).
    s.select(row_of(&s, 4));
    let effects = s.take_effects();
    assert_eq!(effects[0], Effect::StreamStopped(t(3)));
    let stopped = [t(3)];
    assert_eq!(route(&s, 3, &stopped), UpdateRoute::Drop);
    assert_eq!(route(&s, 4, &stopped), UpdateRoute::Preview);
    // A terminal whose workspace view has not arrived yet is the window's.
    assert_eq!(route(&s, 9, &stopped), UpdateRoute::Window);
    // In the workspace: always the window's.
    assert_eq!(
        route_update(t(3), true, true, Some(t(3)), &stopped),
        UpdateRoute::Window
    );
    // A window with no workspace has no copy to protect: it keeps the
    // update (maybe the first full one of a terminal joining the workspace
    // it chose).
    assert_eq!(
        route_update(t(3), false, false, s.streamed(), &stopped),
        UpdateRoute::Window
    );

    // Back to A: streamed again, so its updates are the preview's even if
    // still listed as stopped, and its screen (with its modes) is the live
    // one, not a stale copy the window may hold.
    s.select(row_of(&s, 3));
    assert_eq!(route(&s, 3, &stopped), UpdateRoute::Preview);
    s.apply_preview(&first);
    // The window passes its copy only for its own terminals, so A's screen
    // and modes are the preview's.
    let screen = s.screen(None).expect("the live preview");
    assert!(screen.modes.app_cursor);
    assert_eq!(screen.grid.row(0)[0].text, "$");
}

#[test]
fn a_paste_goes_only_to_the_terminal_it_was_asked_for() {
    let mut s = previewing_3();
    press(&mut s, &key(Key::V, CTRL_SHIFT));
    assert_eq!(s.take_effects(), vec![Effect::RequestPaste]);
    // The selection moves before the clipboard answers: dropped.
    s.select(row_of(&s, 4));
    s.take_effects();
    press(&mut s, &Event::Paste("rm -rf ~\n".into()));
    assert_eq!(s.take_effects(), vec![]);

    // Asked and answered on the same terminal: pasted raw (the server
    // frames it for the terminal's modes).
    let mut s = previewing_3();
    press(&mut s, &key(Key::V, CTRL_SHIFT));
    s.take_effects();
    press(&mut s, &Event::Paste("ls".into()));
    assert_eq!(
        s.take_effects(),
        vec![Effect::Send(ClientMsg::Paste {
            term: t(3),
            text: "ls".into(),
        })]
    );

    // Answered after the keyboard left the preview: dropped, and a later
    // paste in the preview is not taken as the answer.
    let mut s = previewing_3();
    press(&mut s, &key(Key::V, CTRL_SHIFT));
    s.focus = Focus::List;
    press(&mut s, &Event::Paste("x".into()));
    s.focus = Focus::Preview;
    press(&mut s, &Event::Paste("y".into()));
    assert_eq!(s.take_effects(), vec![Effect::RequestPaste]);
}

#[test]
fn recently_closed_folds_from_the_keyboard() {
    let closed = [super::tests::session(7, "htop", Some("/tmp"), None)];
    let mut s = OverviewState::new(
        OverviewRequest::Show,
        Some(t(1)),
        &default_bindings(),
        by_workspace(),
    );
    s.set_view(sample());
    s.refresh(&closed, mine());
    s.take_effects();
    // End lands on the closed session, Up on the header above it.
    press(&mut s, &key(Key::End, Modifiers::NONE));
    press(&mut s, &key(Key::ArrowUp, Modifiers::NONE));
    let header = |s: &OverviewState| {
        s.rows()
            .iter()
            .find_map(|r| match r {
                Row::ClosedHeader { collapsed, .. } => Some(*collapsed),
                _ => None,
            })
            .expect("the header")
    };
    assert!(matches!(
        s.rows()[s.selected.expect("selected")],
        Row::ClosedHeader { .. }
    ));
    assert_eq!(s.preview, None);
    // Leaving terminal 1 told the server nothing is previewed.
    assert_eq!(sent(&mut s), vec![ClientMsg::Preview { term: None }]);
    press(&mut s, &key(Key::ArrowLeft, Modifiers::NONE));
    s.refresh(&closed, mine());
    assert!(header(&s));
    assert!(!s.rows().iter().any(|r| matches!(r, Row::Closed { .. })));
    // Still selected after the rebuild: Right (or Enter) opens it again.
    press(&mut s, &key(Key::ArrowRight, Modifiers::NONE));
    s.refresh(&closed, mine());
    assert!(!header(&s));
    press(&mut s, &key(Key::Enter, Modifiers::NONE));
    s.refresh(&closed, mine());
    assert!(header(&s));
    assert_eq!(s.take_effects(), vec![]);
}

#[test]
fn the_status_view_holds_a_selected_row_under_its_heading_across_rebuilds() {
    let mut s = open();
    s.list.group = GroupBy::Status;
    s.set_view(sample());
    s.refresh(&[], mine());
    s.select(row_of(&s, 4));
    let under_done = |s: &OverviewState| {
        let Some(i) = s
            .rows()
            .iter()
            .position(|r| matches!(r, Row::Terminal { id, .. } if *id == t(4)))
        else {
            return false;
        };
        s.rows()[..i].iter().rev().find_map(|r| match r {
            Row::StatusHeader { status, .. } => Some(*status),
            Row::QuietHeader { .. } => Some(StatusView::Idle),
            _ => None,
        }) == Some(StatusView::Done)
    };
    assert!(under_done(&s));
    // Terminal 4 goes idle, then another update arrives.
    for n in 0..2 {
        let mut v = sample();
        v.workspaces[2].tabs[0].terminals[0].view.status = StatusView::Idle;
        v.workspaces[0].tabs[1].terminals[0].title = format!("cargo {n}");
        s.set_view(v);
        s.refresh(&[], mine());
        assert!(under_done(&s), "after update {n}");
    }
}

/// The overlay opened in window 1 in the status view (the default), with
/// terminal 1 focused, Quiet opened and its opening messages taken.
fn open_by_status() -> OverviewState {
    let mut s = OverviewState::new(
        OverviewRequest::Show,
        Some(t(1)),
        &default_bindings(),
        ListOptions::default(),
    );
    s.set_view(sample());
    s.toggle_quiet();
    s.refresh(&[], mine());
    s.take_effects();
    s
}

/// The heading terminal `id` is listed under in the status view (`Idle` for
/// Quiet), or `None` when it is not listed.
fn heading_of(s: &OverviewState, id: u64) -> Option<StatusView> {
    let i = s
        .rows()
        .iter()
        .position(|r| matches!(r, Row::Terminal { id: x, .. } if *x == t(id)))?;
    s.rows()[..i].iter().rev().find_map(|r| match r {
        Row::StatusHeader { status, .. } => Some(*status),
        Row::QuietHeader { .. } => Some(StatusView::Idle),
        _ => None,
    })
}

fn listed_terminals(s: &OverviewState) -> Vec<TerminalId> {
    s.rows()
        .iter()
        .filter_map(|r| match r {
            Row::Terminal { id, .. } => Some(*id),
            _ => None,
        })
        .collect()
}

/// The sample with terminal 4 in `four`.
fn four_is(four: StatusView) -> OverviewView {
    let mut v = sample();
    v.workspaces[2].tabs[0].terminals[0].view.status = four;
    v
}

fn none() -> Vec<TerminalId> {
    Vec::new()
}

fn ctrl_f() -> Event {
    key(Key::F, Modifiers::CTRL)
}

#[test]
fn typing_in_search_edits_the_query_and_sends_nothing() {
    let mut s = open();
    press(&mut s, &ctrl_f());
    assert_eq!((s.focus, s.toolbar), (Focus::Toolbar, ToolbarItem::Search));
    // A printable key's press is ignored: its text carries the character.
    s.key(
        &key(Key::C, Modifiers::NONE),
        None,
        &mut KeyTagger::default(),
        true,
    );
    s.key(
        &Event::Text("cla".into()),
        None,
        &mut KeyTagger::default(),
        true,
    );
    s.finish_keys(&mut KeyTagger::default());
    // Control characters are dropped.
    press(&mut s, &Event::Text("\u{7f}\t".into()));
    press(&mut s, &key(Key::Backspace, Modifiers::NONE));
    assert_eq!(s.list.query, "cl");
    let effects = s.take_effects();
    assert!(
        !effects.iter().any(|e| matches!(
            e,
            Effect::Send(ClientMsg::Text { .. } | ClientMsg::Key { .. })
        )),
        "{effects:?}"
    );
    s.refresh(&[], mine());
    assert_eq!(listed_terminals(&s), [t(3)]);

    // Down goes to the list; Ctrl+F comes back.
    press(&mut s, &key(Key::ArrowDown, Modifiers::NONE));
    assert_eq!(s.focus, Focus::List);
    press(&mut s, &ctrl_f());
    assert_eq!(s.focus, Focus::Toolbar);
    press(&mut s, &key(Key::Enter, Modifiers::NONE));
    assert_eq!(s.focus, Focus::List);
    // Text typed in the list is not a search.
    press(&mut s, &Event::Text("x".into()));
    assert_eq!(s.list.query, "cl");
    // In the preview Ctrl+F is the terminal's.
    let mut s = previewing_3();
    press(&mut s, &ctrl_f());
    assert_eq!(s.focus, Focus::Preview);
    assert_eq!(
        s.take_effects(),
        vec![send_key(3, key_press(Key::F, Modifiers::CTRL))]
    );
}

#[test]
fn the_overview_chord_still_closes_from_search() {
    let mut s = open();
    press(&mut s, &ctrl_f());
    press(&mut s, &Event::Text("cl".into()));
    s.take_effects();
    press(&mut s, &key(Key::O, CTRL_SHIFT));
    assert_eq!(
        s.take_effects(),
        vec![Effect::RunAction(Action::OpenOverview)]
    );
    assert_eq!(s.list.query, "cl");
}

#[test]
fn escape_clears_the_query_then_closes() {
    let esc = key(Key::Escape, Modifiers::NONE);
    // From Search.
    let mut s = open();
    press(&mut s, &ctrl_f());
    press(&mut s, &Event::Text("cl".into()));
    press(&mut s, &esc);
    assert_eq!(s.list.query, "");
    assert_eq!(s.take_effects(), vec![]);
    press(&mut s, &esc);
    assert_eq!(s.take_effects(), vec![Effect::Close]);

    // From the list.
    let mut s = open();
    s.set_query("cl".into());
    press(&mut s, &esc);
    assert_eq!(s.list.query, "");
    assert_eq!(s.take_effects(), vec![]);
    press(&mut s, &esc);
    assert_eq!(s.take_effects(), vec![Effect::Close]);
}

#[test]
fn group_by_toggles_and_show_appears_only_in_the_workspace_view() {
    let tab_key = key(Key::Tab, Modifiers::NONE);
    let shift_tab = key(Key::Tab, Modifiers::SHIFT);
    let mut s = open_by_status();
    press(&mut s, &ctrl_f());
    press(&mut s, &tab_key);
    assert_eq!(s.toolbar, ToolbarItem::GroupBy);
    press(&mut s, &key(Key::ArrowRight, Modifiers::NONE));
    assert_eq!(s.list.group, GroupBy::Workspace);
    press(&mut s, &tab_key);
    assert_eq!(s.toolbar, ToolbarItem::Show);
    press(&mut s, &tab_key);
    assert_eq!(s.toolbar, ToolbarItem::Search);
    press(&mut s, &shift_tab);
    assert_eq!(s.toolbar, ToolbarItem::Show);
    press(&mut s, &shift_tab);
    assert_eq!(s.toolbar, ToolbarItem::GroupBy);

    // Space and Left toggle too; back in Status, Show is not there.
    press(&mut s, &key(Key::Space, Modifiers::NONE));
    assert_eq!(s.list.group, GroupBy::Status);
    press(&mut s, &key(Key::ArrowLeft, Modifiers::NONE));
    assert_eq!(s.list.group, GroupBy::Workspace);
    press(&mut s, &key(Key::ArrowLeft, Modifiers::NONE));
    assert_eq!(s.list.group, GroupBy::Status);
    press(&mut s, &tab_key);
    assert_eq!(s.toolbar, ToolbarItem::Search);
    press(&mut s, &shift_tab);
    assert_eq!(s.toolbar, ToolbarItem::GroupBy);
    // A space typed on Group by is not a search.
    assert_eq!(s.list.query, "");
    press(&mut s, &key(Key::ArrowDown, Modifiers::NONE));
    assert_eq!(s.focus, Focus::List);
    assert_eq!(s.take_effects(), vec![]);
}

#[test]
fn the_filter_is_remembered_across_groupings() {
    let mut s = open();
    s.focus = Focus::Toolbar;
    s.toolbar = ToolbarItem::Show;
    for _ in 0..3 {
        press(&mut s, &key(Key::ArrowRight, Modifiers::NONE));
    }
    assert_eq!(s.list.filter, StateFilter::Only(StatusView::Done));
    s.set_group(GroupBy::Status);
    s.refresh(&[], mine());
    // The status view does not apply it.
    assert!(listed_terminals(&s).contains(&t(3)));
    s.set_group(GroupBy::Workspace);
    s.refresh(&[], mine());
    assert_eq!(s.list.filter, StateFilter::Only(StatusView::Done));
    assert_eq!(listed_terminals(&s), [t(4)]);
}

#[test]
fn list_options_survive_close_and_reopen() {
    let mut s = open();
    s.set_filter(StateFilter::Only(StatusView::Done));
    s.set_query("lo".into());
    let kept = s.list_options();
    let again = OverviewState::new(
        OverviewRequest::Show,
        None,
        &default_bindings(),
        kept.clone(),
    );
    assert_eq!(again.list_options(), kept);
    assert_eq!(
        kept,
        ListOptions {
            group: GroupBy::Workspace,
            filter: StateFilter::Only(StatusView::Done),
            query: "lo".into(),
        }
    );
}

#[test]
fn status_view_holds_the_selected_row_until_the_selection_moves() {
    let mut s = open_by_status();
    s.select(row_of(&s, 4));
    assert_eq!(heading_of(&s, 4), Some(StatusView::Done));
    s.set_view(four_is(StatusView::Idle));
    s.refresh(&[], mine());
    assert_eq!(heading_of(&s, 4), Some(StatusView::Done));
    assert_eq!(s.preview, Some(t(4)));
    s.move_selection(1);
    s.refresh(&[], mine());
    assert_eq!(heading_of(&s, 4), Some(StatusView::Idle));
}

#[test]
fn a_changed_grouping_filter_or_query_drops_the_pin() {
    // Status view: pinned under Done, then the grouping changes there and
    // back.
    let mut s = open_by_status();
    s.select(row_of(&s, 4));
    s.set_view(four_is(StatusView::Idle));
    s.refresh(&[], mine());
    assert_eq!(heading_of(&s, 4), Some(StatusView::Done));
    s.set_group(GroupBy::Workspace);
    s.refresh(&[], mine());
    s.set_group(GroupBy::Status);
    s.refresh(&[], mine());
    assert_eq!(heading_of(&s, 4), Some(StatusView::Idle));
    // And it stays there across a later rebuild.
    s.set_view(four_is(StatusView::Idle));
    s.refresh(&[], mine());
    assert_eq!(heading_of(&s, 4), Some(StatusView::Idle));

    // Status view: a query change.
    let mut s = open_by_status();
    s.select(row_of(&s, 4));
    s.set_view(four_is(StatusView::Idle));
    s.refresh(&[], mine());
    s.set_query("o".into());
    s.refresh(&[], mine());
    assert_eq!(heading_of(&s, 4), Some(StatusView::Idle));

    // Workspace view under Done: a query change, then a filter change.
    let mut s = open();
    s.set_filter(StateFilter::Only(StatusView::Done));
    s.refresh(&[], mine());
    s.select(row_of(&s, 4));
    s.set_view(four_is(StatusView::Idle));
    s.refresh(&[], mine());
    assert_eq!(listed_terminals(&s), [t(4)], "pinned against the filter");
    s.set_query("logs".into());
    s.refresh(&[], mine());
    assert_eq!(listed_terminals(&s), none(), "a query change never pins");

    let mut s = open();
    s.set_filter(StateFilter::Only(StatusView::Done));
    s.refresh(&[], mine());
    s.select(row_of(&s, 4));
    s.set_view(four_is(StatusView::NewOutput));
    s.refresh(&[], mine());
    assert_eq!(listed_terminals(&s), [t(4)]);
    // All lists 4 anyway; back under Done it is not pinned.
    s.set_filter(StateFilter::All);
    s.refresh(&[], mine());
    assert_eq!(s.preview, Some(t(4)));
    s.set_filter(StateFilter::Only(StatusView::Done));
    s.refresh(&[], mine());
    assert_eq!(listed_terminals(&s), none(), "a filter change never pins");
}

#[test]
fn a_pin_is_not_reused_after_the_selection_left_and_came_back() {
    let mut s = open_by_status();
    s.select(row_of(&s, 4));
    s.set_view(four_is(StatusView::Idle));
    s.refresh(&[], mine());
    assert_eq!(heading_of(&s, 4), Some(StatusView::Done));
    // Off and back before the rows are rebuilt: the pin went with the
    // selection, so 4 is listed under its status as it is now.
    s.select(row_of(&s, 3));
    s.select(row_of(&s, 4));
    s.set_view(four_is(StatusView::Idle));
    s.refresh(&[], mine());
    assert_eq!(heading_of(&s, 4), Some(StatusView::Idle));
}

#[test]
fn no_match_clears_selection_and_preview() {
    let mut s = open();
    assert_eq!(s.preview, Some(t(1)));
    s.set_query("zzz".into());
    s.refresh(&[], mine());
    assert_eq!(s.selected, None);
    assert_eq!(s.preview, None);
    assert_eq!(sent(&mut s), vec![ClientMsg::Preview { term: None }]);
    s.set_query(String::new());
    s.refresh(&[], mine());
    assert_eq!(s.selected, Some(row_of(&s, 1)));
    assert_eq!(s.preview, Some(t(1)));
    assert_eq!(sent(&mut s), vec![ClientMsg::Preview { term: Some(t(1)) }]);
}

#[test]
fn clear_all_sends_mark_all_seen_only_when_clearable() {
    let mut s = open();
    assert!(s.clearable(), "terminal 4 is Done");
    s.clear_all();
    assert_eq!(s.take_effects(), vec![Effect::Send(ClientMsg::MarkAllSeen)]);

    for status in [StatusView::Failed, StatusView::NewOutput] {
        s.set_view(four_is(status));
        assert!(s.clearable(), "{status:?}");
    }
    s.set_view(four_is(StatusView::Idle));
    assert!(!s.clearable());
    s.clear_all();
    assert_eq!(s.take_effects(), vec![]);
}

#[test]
fn single_mode_offers_no_move_to_new_window() {
    use super::RowAction::MoveToNewWindow;
    // Terminal 1 shares its workspace: Window mode offers it, Shift+Enter moves the terminal out.
    let mut s = open();
    s.select(row_of(&s, 1));
    press(&mut s, &key(Key::Enter, Modifiers::CTRL));
    assert!(s.menu_actions().expect("open").contains(&MoveToNewWindow));
    press(&mut s, &key(Key::Escape, Modifiers::NONE));
    press(&mut s, &key(Key::Enter, Modifiers::SHIFT));
    assert_eq!(
        sent(&mut s),
        vec![ClientMsg::MoveTerminalToNewWindow {
            term: jetty_protocol::TerminalId::from(1)
        }]
    );

    let mut s = open();
    s.set_window_mode(jetty_config::WindowMode::Single);
    s.select(row_of(&s, 1));
    press(&mut s, &key(Key::Enter, Modifiers::CTRL));
    let menu = s.menu_actions().expect("open").to_vec();
    assert!(!menu.contains(&MoveToNewWindow), "{menu:?}");
    press(&mut s, &key(Key::Escape, Modifiers::NONE));
    press(&mut s, &key(Key::Enter, Modifiers::SHIFT));
    assert_eq!(s.take_effects(), vec![], "Shift+Enter does nothing");
}
