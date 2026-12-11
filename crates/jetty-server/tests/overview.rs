//! The Overview end to end: windows subscribe to it, connections without a
//! workspace (an empty window, the tray) always get it, who is looking at a
//! terminal follows window focus and the active tab, views are coalesced for
//! a slow reader, and workspace-less connections neither keep the server
//! alive nor act on a workspace beyond what the Overview offers.
//!
//! What the Overview offers: previewing, typing into and resizing any
//! terminal (the window showing it is told when the preview lets go),
//! revealing one (raising the window that shows it), raising a workspace's
//! window as it is, attention, row actions by id, Clear all (every
//! workspace), an empty window choosing a workspace, and the tray receiving
//! every program notification. While a window's Overview is open, only its
//! preview counts as looked at (#128).

#![allow(clippy::expect_used)]
mod common;

use std::time::Duration;

use common::{
    ClientOptions, LIVENESS, TestClient, TestServer, active_terms, attach, attach_with, flush,
    leaves, round_trip, set_mode,
};
use jetty_platform::set_read_timeout;
use jetty_protocol::{
    AttachTo, AttentionView, ClientEnv, ClientMsg, FrameReader, KeyCode, KeyEvent, KeyKind,
    KeyName, NotifySourceView, OverviewRequest, OverviewTerminal, OverviewView, PROTO_VERSION,
    ServerMsg, SplitDir, StatusView, TerminalId, WindowModeView, WorkspaceId, WorkspaceView,
    write_msg,
};
use jetty_server::{HelperEnd, HelperExit, LiveSettings};

const QUIET: Duration = Duration::from_millis(300);
/// Longer than the status poll (500 ms), so a poll has run.
const PAST_POLL: Duration = Duration::from_millis(1200);
/// A program notification titled "Build" with the body "done".
const NOTIFY: &str = r"printf '\033]777;notify;Build;done\007'";

/// Every terminal in the Overview (tabs only).
fn terminals(v: &OverviewView) -> impl Iterator<Item = &OverviewTerminal> {
    v.workspaces
        .iter()
        .flat_map(|w| w.tabs.iter().flat_map(|t| t.terminals.iter()))
}

/// Terminal `t` in the Overview.
fn terminal(v: &OverviewView, t: u64) -> Option<&OverviewTerminal> {
    terminals(v).find(|o| o.view.id.0 == t)
}

/// Types a line printing `{tag}-42` into `t` and waits for it on `c`'s screen of `t`.
fn sync(c: &mut TestClient, t: u64, tag: &str) {
    c.type_str(t, &format!("echo {tag}-$((40+2))\r"));
    c.wait_screen(t, &format!("{tag}-42"));
}

/// Whether a row of `c`'s screen of `t` is exactly `line` (output, not the typed command).
fn has_line(c: &TestClient, t: u64, line: &str) -> bool {
    c.screen_rows(t).iter().any(|r| r.trim_end() == line)
}

/// A window with a second tab, which is active; returns it and its first tab's terminal.
fn attach_two_tabs(server: &TestServer) -> (TestClient, u64) {
    let (mut c, t) = attach(server);
    c.send(&ClientMsg::NewTab { cwd_from: None });
    c.wait_workspace(|w| w.tabs.len() == 2 && w.active_tab == 1);
    (c, t)
}

/// A workspace no window shows (a window attached and left), and its terminal.
fn detached_workspace(server: &TestServer) -> (WorkspaceId, u64) {
    let (mut c, t) = attach(server);
    let id = c.workspace.as_ref().expect("view").id;
    c.send(&ClientMsg::Detach);
    c.wait_eof();
    (id, t)
}

/// The workspace in `c`'s window.
fn ws_of(c: &TestClient) -> WorkspaceId {
    c.workspace.as_ref().expect("view").id
}

/// Whether the Overview shows workspace `id` detached.
fn is_detached(v: &OverviewView, id: WorkspaceId) -> bool {
    v.workspaces
        .iter()
        .any(|w| w.id == id && w.window.is_none())
}

fn preview(c: &TestClient, t: Option<u64>) {
    c.send(&ClientMsg::Preview {
        term: t.map(TerminalId::from),
    });
}

/// Terminals the Overview says someone is looking at, in view order.
fn looking(v: &OverviewView) -> Vec<u64> {
    v.workspaces
        .iter()
        .flat_map(|w| w.tabs.iter().flat_map(|t| t.terminals.iter()))
        .filter(|t| t.looking)
        .map(|t| t.view.id.0)
        .collect()
}

/// Whether any tab in the Overview has this title.
fn has_tab_titled(v: &OverviewView, title: &str) -> bool {
    v.workspaces
        .iter()
        .flat_map(|w| w.tabs.iter())
        .any(|t| t.title == title)
}

#[test]
fn subscribed_window_sees_every_workspace() {
    let server = TestServer::start();
    let (mut a, _) = attach(&server);
    let (mut b, _) = attach(&server);
    let a_ws = a.workspace.as_ref().expect("view").id;
    let b_ws = b.workspace.as_ref().expect("view").id;
    b.send(&ClientMsg::Detach);
    b.wait_eof();

    a.send(&ClientMsg::SubscribeOverview { on: true });
    let v = a.wait_overview(|v| {
        v.workspaces.len() == 2 && v.workspaces.iter().any(|w| w.window.is_none())
    });
    let shown = v.workspaces.iter().find(|w| w.id == a_ws).expect("a's");
    let gone = v.workspaces.iter().find(|w| w.id == b_ws).expect("b's");
    assert!(shown.window.is_some());
    assert_eq!(gone.window, None);
    assert!(gone.detached_at_unix.is_some());
    assert_eq!(gone.tabs.len(), 1);

    // Unsubscribed, a rename reaches the window's workspace view only.
    a.send(&ClientMsg::SubscribeOverview { on: false });
    let tab = a.workspace.as_ref().expect("view").tabs[0].id;
    a.send(&ClientMsg::RenameTab {
        tab,
        title: Some("renamed".into()),
    });
    a.wait_workspace(|w| w.tabs[0].title == "renamed");
    a.drain_quiet(QUIET);
    assert!(
        !a.overview
            .as_ref()
            .is_some_and(|v| has_tab_titled(v, "renamed")),
        "no Overview after unsubscribing"
    );
}

#[test]
fn empty_window_and_tray_do_not_keep_the_server_alive() {
    let mut server = TestServer::start();
    let (real, _) = attach(&server);
    let mut empty = attach_with(&server, AttachTo::Overview);
    let mut tray = attach_with(&server, AttachTo::Tray);
    // Both are subscribed from the start and see the real window's workspace.
    empty.wait_overview(|v| v.workspaces.len() == 1);
    tray.wait_overview(|v| v.workspaces.len() == 1);
    empty.wait_until("Recently closed", |c| c.closed.is_some());

    real.send(&ClientMsg::QuitAll);
    server.wait_exit();
    empty.wait_eof();
    tray.wait_eof();
}

#[test]
fn looking_follows_window_focus_and_active_tab() {
    let server = TestServer::start();
    let (mut a, t1) = attach(&server);
    // Watched from the tray: a window's own Overview covers its panes (#128).
    let mut tray = attach_with(&server, AttachTo::Tray);
    let v = tray.wait_overview(|v| v.workspaces.len() == 1);
    assert_eq!(looking(&v), Vec::<u64>::new(), "an unfocused window");

    a.send(&ClientMsg::WindowFocused { focused: true });
    tray.wait_overview(|v| looking(v) == [t1]);

    a.send(&ClientMsg::NewTab { cwd_from: None });
    let ws = a.wait_workspace(|w| w.tabs.len() == 2);
    let t2 = active_terms(&ws)[0];
    tray.wait_overview(|v| looking(v) == [t2]);

    a.send(&ClientMsg::SelectTab { index: 0 });
    tray.wait_overview(|v| looking(v) == [t1]);

    // An empty window, focused, previews nothing: it looks at nothing.
    let mut empty = attach_with(&server, AttachTo::Overview);
    empty.send(&ClientMsg::WindowFocused { focused: true });
    a.send(&ClientMsg::WindowFocused { focused: false });
    tray.wait_overview(|v| looking(v).is_empty());
    empty.wait_overview(|v| looking(v).is_empty());
}

#[test]
fn views_are_coalesced() {
    const TABS: usize = 16;
    const RENAMES: usize = 50;
    let server = TestServer::start();
    let (mut a, _) = attach(&server);
    for _ in 1..TABS {
        a.send(&ClientMsg::NewTab { cwd_from: None });
    }
    let ws = a.wait_workspace(|w| w.tabs.len() == TABS);
    // Big titles make each Overview large (about 1 KiB a tab), so a reader
    // that has stopped fills the socket and the views wait in the outbox.
    let big = |i: usize| format!("{i:03}{}", "\u{1f600}".repeat(253));
    for (i, tab) in ws.tabs.iter().enumerate() {
        a.send(&ClientMsg::RenameTab {
            tab: tab.id,
            title: Some(big(900 + i)),
        });
    }
    let last_setup = big(900 + TABS - 1);
    a.wait_workspace(|w| w.tabs[TABS - 1].title == last_setup);

    // A subscriber that reads its first Overview (so it is attached), then
    // nothing until every rename is applied.
    let stream = server.raw_stream();
    let hello = ClientMsg::Hello {
        proto: PROTO_VERSION,
        client_version: "test".into(),
    };
    write_msg(&mut &stream, &hello).expect("hello");
    let attach_msg = ClientMsg::Attach {
        to: AttachTo::Overview,
        launch: None,
        env: Box::default(),
    };
    write_msg(&mut &stream, &attach_msg).expect("attach");
    set_read_timeout(&stream, Some(LIVENESS)).expect("timeout");
    let mut reader = FrameReader::new(&stream);
    while !matches!(
        reader.read_msg::<ServerMsg>().expect("read").expect("eof"),
        ServerMsg::Overview(_)
    ) {}

    let tab0 = ws.tabs[0].id;
    for i in 0..RENAMES {
        a.send(&ClientMsg::RenameTab {
            tab: tab0,
            title: Some(big(i)),
        });
    }
    let last = big(RENAMES - 1);
    a.wait_workspace(|w| w.tabs[0].title == last);

    let mut overviews = 0;
    loop {
        if let ServerMsg::Overview(v) = reader.read_msg::<ServerMsg>().expect("read").expect("eof")
        {
            overviews += 1;
            if v.workspaces[0].tabs[0].title == last {
                break;
            }
        }
    }
    assert!(
        overviews <= RENAMES / 2,
        "{overviews} Overviews for {RENAMES} renames"
    );
}

#[test]
fn empty_window_commands_for_workspaces_are_ignored() {
    let server = TestServer::start();
    let (mut a, t) = attach(&server);
    a.wait_until("first update", |c| c.size_of(t).is_some());
    let size = a.size_of(t);
    let mut empty = attach_with(&server, AttachTo::Overview);
    empty.wait_overview(|v| v.workspaces.len() == 1);
    let term = TerminalId::from(t);
    empty.send(&ClientMsg::NewTab { cwd_from: None });
    empty.send(&ClientMsg::Resize {
        term,
        cols: 100,
        rows: 40,
    });
    empty.send(&ClientMsg::Scroll { term, delta: 5 });
    // Answered after the commands above: the window is still connected.
    let before = empty.overviews;
    empty.send(&ClientMsg::SubscribeOverview { on: true });
    empty.wait_until("a fresh Overview", |c| c.overviews > before);
    assert!(!empty.eof && !empty.window_closed);
    let v = empty.overview.clone().expect("overview");
    assert_eq!(v.workspaces.len(), 1, "no workspace was made");
    assert_eq!(v.workspaces[0].tabs.len(), 1, "no tab was added");
    a.drain_quiet(QUIET);
    assert_eq!(a.workspace.as_ref().expect("view").tabs.len(), 1);
    assert_eq!(a.size_of(t), size, "not resized");
}

#[test]
fn preview_streams_screen_and_typing_reaches_it() {
    let server = TestServer::start();
    let (mut b, tb) = attach(&server);
    let (mut a, _) = attach(&server);
    a.send(&ClientMsg::SubscribeOverview { on: true });
    preview(&a, Some(tb));
    a.wait_until("the preview's first update", |c| c.size_of(tb).is_some());

    a.type_str(tb, "echo preview-ok\r");
    a.wait_until("output on the preview", |c| has_line(c, tb, "preview-ok"));
    b.wait_until("output in the holder", |c| has_line(c, tb, "preview-ok"));

    // An empty window previews and types the same way.
    let mut e = attach_with(&server, AttachTo::Overview);
    preview(&e, Some(tb));
    e.wait_until("the preview's first update", |c| c.size_of(tb).is_some());
    e.type_str(tb, "echo empty-$((40+2))\r");
    e.wait_screen(tb, "empty-42");
    b.wait_screen(tb, "empty-42");
}

#[test]
fn input_to_a_terminal_neither_shown_nor_previewed_is_dropped() {
    let server = TestServer::start();
    let (mut b, tb) = attach(&server);
    let (mut a, ta) = attach(&server);
    let intrude = |c: &TestClient, tag: &str| {
        c.type_str(tb, &format!("echo {tag}-$((40+2))\r"));
        c.send(&ClientMsg::Paste {
            term: TerminalId::from(tb),
            text: format!("echo {tag}-paste-$((40+2))\r"),
        });
    };

    // A window that neither shows nor previews `tb`.
    intrude(&a, "window");
    // One that previewed it and stopped.
    a.send(&ClientMsg::SubscribeOverview { on: true });
    preview(&a, Some(tb));
    preview(&a, None);
    intrude(&a, "stopped");
    // The router handles a connection's messages in order: once `a`'s own
    // terminal echoes, its input above was handled.
    sync(&mut a, ta, "a-sync");

    // An empty window previewing another terminal.
    let e = attach_with(&server, AttachTo::Overview);
    preview(&e, Some(ta));
    intrude(&e, "observer");
    e.type_str(ta, "echo e-sync-$((40+2))\r");
    a.wait_screen(ta, "e-sync-42");

    // Sent after all of that, so an intruder's line would print first.
    sync(&mut b, tb, "owner");
    let screen = b.screen_text(tb);
    for tag in ["window", "stopped", "observer"] {
        assert!(
            !screen.contains(&format!("{tag}-42")),
            "{tag} typed:\n{screen}"
        );
        assert!(
            !screen.contains(&format!("{tag}-paste-42")),
            "{tag} pasted:\n{screen}"
        );
    }
}

/// Types `s` into terminal `t` as key events, the way the client types; `\r` is Enter.
fn key_str(c: &TestClient, t: u64, s: &str) {
    for ch in s.chars() {
        let event = if ch == '\r' {
            KeyEvent::new(KeyCode::Named(KeyName::Enter), KeyKind::Press)
        } else {
            let mut e = KeyEvent::new(KeyCode::Char(ch), KeyKind::Press);
            e.text = ch.to_string();
            e
        };
        c.send(&ClientMsg::Key {
            term: TerminalId::from(t),
            event,
        });
    }
}

#[test]
fn key_events_and_text_reach_a_previewed_terminal_only() {
    let server = TestServer::start();
    let (mut b, tb) = attach(&server);
    let (mut a, _) = attach(&server);
    let text = |c: &TestClient, s: &str| {
        c.send(&ClientMsg::Text {
            term: TerminalId::from(tb),
            text: s.into(),
        });
        key_str(c, tb, "\r");
    };

    // Neither shown nor previewed: dropped.
    key_str(&a, tb, "echo keys-out-$((40+2))\r");
    text(&a, "echo text-out-$((40+2))");

    a.send(&ClientMsg::SubscribeOverview { on: true });
    preview(&a, Some(tb));
    a.wait_until("the preview's first update", |c| c.size_of(tb).is_some());
    key_str(&a, tb, "echo keys-in-$((40+2))\r");
    b.wait_screen(tb, "keys-in-42");
    text(&a, "echo text-in-$((40+2))");
    b.wait_screen(tb, "text-in-42");

    // `a` sent the dropped input first, so it would have printed first.
    let screen = b.screen_text(tb);
    assert!(!screen.contains("keys-out-42"), "keys typed:\n{screen}");
    assert!(!screen.contains("text-out-42"), "text typed:\n{screen}");
}

/// The size a preview resizes to in these tests: not a window's default.
const BIG: (u16, u16) = (100, 40);

fn resize(c: &TestClient, t: u64, (cols, rows): (u16, u16)) {
    c.send(&ClientMsg::Resize {
        term: TerminalId::from(t),
        cols,
        rows,
    });
}

fn release(c: &TestClient, t: u64) {
    c.send(&ClientMsg::ReleasePreviewSize {
        term: TerminalId::from(t),
    });
}

/// `c` opens its Overview, previews `t` and has the preview's first update.
fn preview_shown(c: &mut TestClient, t: u64) {
    c.send(&ClientMsg::SubscribeOverview { on: true });
    preview(c, Some(t));
    c.wait_until("the preview's first update", |c| c.size_of(t).is_some());
}

/// `a` previews terminal `t` and resizes it to `BIG`, and sees the new size.
fn hold(a: &mut TestClient, t: u64) {
    preview_shown(a, t);
    resize(a, t, BIG);
    a.wait_until("the preview at its size", |c| c.size_of(t) == Some(BIG));
}

/// `b` showing `tb`, and `a` holding a preview resize on it; both see the new size.
fn held(server: &TestServer) -> (TestClient, TestClient, u64) {
    let (mut b, tb) = attach(server);
    let (mut a, _) = attach(server);
    hold(&mut a, tb);
    b.wait_until("the window at the preview's size", |c| {
        c.size_of(tb) == Some(BIG)
    });
    (a, b, tb)
}

#[test]
fn a_preview_resize_reaches_the_terminal() {
    let server = TestServer::start();
    let (mut b, tb) = attach(&server);
    b.wait_until("first update", |c| c.size_of(tb).is_some());
    assert_ne!(b.size_of(tb), Some(BIG), "the test's size is the default");
    let (mut a, _) = attach(&server);
    hold(&mut a, tb);
    b.wait_until("the window at the preview's size", |c| {
        c.size_of(tb) == Some(BIG)
    });
}

#[test]
fn releasing_tells_the_owner() {
    let server = TestServer::start();
    let (mut a, mut b, tb) = held(&server);
    release(&a, tb);
    b.wait_until("SizeReleased", |c| !c.size_released.is_empty());
    flush(&mut b);
    assert_eq!(b.size_released, [tb]);
    flush(&mut a);
    assert!(a.size_released.is_empty(), "{:?}", a.size_released);
}

#[test]
fn moving_the_preview_releases() {
    let server = TestServer::start();
    let (mut a, mut b, tb) = held(&server);
    let ta = active_terms(a.workspace.as_ref().expect("view"))[0];
    preview(&a, Some(ta));
    b.wait_until("SizeReleased", |c| !c.size_released.is_empty());
    flush(&mut b);
    assert_eq!(b.size_released, [tb]);
    flush(&mut a);
    assert!(a.size_released.is_empty(), "{:?}", a.size_released);
}

#[test]
fn disconnecting_releases() {
    let server = TestServer::start();
    let (a, mut b, tb) = held(&server);
    a.disconnect();
    b.wait_until("SizeReleased", |c| !c.size_released.is_empty());
    flush(&mut b);
    assert_eq!(b.size_released, [tb]);
}

#[test]
fn closing_the_holders_window_releases() {
    let server = TestServer::start();
    let (mut a, mut b, tb) = held(&server);
    a.send(&ClientMsg::EndWorkspace {
        workspace: ws_of(&a),
    });
    a.wait_until("WindowClosed", |c| c.window_closed);
    b.wait_until("SizeReleased", |c| !c.size_released.is_empty());
    flush(&mut b);
    assert_eq!(b.size_released, [tb]);
}

#[test]
fn a_release_from_a_former_holder_is_ignored() {
    let server = TestServer::start();
    let (mut a, mut b, tb) = held(&server);
    let (mut c, _) = attach(&server);
    preview_shown(&mut c, tb);
    resize(&c, tb, (90, 30));
    b.wait_until("the second preview's size", |b| {
        b.size_of(tb) == Some((90, 30))
    });
    release(&a, tb);
    flush(&mut a);
    flush(&mut b);
    assert!(b.size_released.is_empty(), "{:?}", b.size_released);

    release(&c, tb);
    b.wait_until("SizeReleased", |b| !b.size_released.is_empty());
    flush(&mut b);
    assert_eq!(b.size_released, [tb]);
}

#[test]
fn hold_follows_the_owner_at_release() {
    let server = TestServer::start();
    let (mut b, tb) = attach_two_tabs(&server);
    let (mut a, _) = attach(&server);
    hold(&mut a, tb);
    let tab = b.workspace.as_ref().expect("view").tabs[0].id;
    b.send(&ClientMsg::MoveTabToNewWindow { tab });
    b.wait_until("OpenWindow", |c| !c.opened.is_empty());
    let mut d = server.connect_with(ClientOptions {
        attach: AttachTo::Workspace(WorkspaceId::from(b.opened[0])),
        ..ClientOptions::default()
    });
    let view = d.wait_workspace(|w| !w.tabs.is_empty());
    assert_eq!(active_terms(&view), [tb]);

    release(&a, tb);
    d.wait_until("SizeReleased", |c| !c.size_released.is_empty());
    flush(&mut d);
    assert_eq!(d.size_released, [tb]);
    flush(&mut b);
    assert!(b.size_released.is_empty(), "{:?}", b.size_released);
}

#[test]
fn exited_terminal_clears_its_hold() {
    let server = TestServer::start();
    let (mut b, tb) = attach_two_tabs(&server);
    let (mut a, _) = attach(&server);
    hold(&mut a, tb);
    b.type_str(tb, "exit\n");
    b.wait_workspace(|w| w.tabs.len() == 1);
    release(&a, tb);
    flush(&mut a);
    flush(&mut b);
    assert!(a.size_released.is_empty(), "{:?}", a.size_released);
    assert!(b.size_released.is_empty(), "{:?}", b.size_released);
}

#[test]
fn a_detached_terminal_resizes_and_releases_quietly() {
    let server = TestServer::start();
    let (_, t) = detached_workspace(&server);
    let (mut a, _) = attach(&server);
    hold(&mut a, t);
    release(&a, t);
    flush(&mut a);
    assert!(a.size_released.is_empty(), "{:?}", a.size_released);
}

#[test]
fn an_empty_window_preview_resizes_releases_and_leaves() {
    let server = TestServer::start();
    let (mut b, tb) = attach(&server);
    let mut e = attach_with(&server, AttachTo::Overview);
    preview(&e, Some(tb));
    e.wait_until("the preview's first update", |c| c.size_of(tb).is_some());
    resize(&e, tb, BIG);
    b.wait_until("the preview's size", |c| c.size_of(tb) == Some(BIG));
    release(&e, tb);
    b.wait_until("SizeReleased", |c| c.size_released.len() == 1);

    resize(&e, tb, (90, 30));
    b.wait_until("the preview's size", |c| c.size_of(tb) == Some((90, 30)));
    e.disconnect();
    b.wait_until("SizeReleased", |c| c.size_released.len() == 2);
    flush(&mut b);
    assert_eq!(b.size_released, [tb, tb]);
}

#[test]
fn a_resize_of_a_terminal_not_previewed_is_still_dropped() {
    let server = TestServer::start();
    let (mut b, tb) = attach(&server);
    b.type_str(tb, "seq 1 300\n");
    b.wait_until("the last line", |c| has_line(c, tb, "300"));
    let size = b.size_of(tb).expect("first update");
    let (mut a, _) = attach(&server);
    let term = TerminalId::from(tb);
    resize(&a, tb, BIG);
    flush(&mut a);
    // Scrolling stays with the window showing the terminal, preview or not.
    preview_shown(&mut a, tb);
    a.send(&ClientMsg::Scroll { term, delta: 50 });
    flush(&mut a);

    // The window scrolls one line itself: the first offset it sees is its own.
    b.send(&ClientMsg::Scroll { term, delta: 1 });
    let (_, u) = b.wait_update(tb, |u| u.display_offset != 0);
    assert_eq!(u.display_offset, 1, "the preview scrolled the terminal");
    assert_eq!((u.cols, u.rows), size, "a window not previewing resized");
}

#[test]
fn a_previewed_terminal_stays_visible_when_its_window_looks_away() {
    let server = TestServer::start();
    let (mut b, tb) = attach(&server);
    let (mut a, _) = attach(&server);
    a.send(&ClientMsg::SubscribeOverview { on: true });
    preview(&a, Some(tb));
    a.wait_until("the preview's first update", |c| c.size_of(tb).is_some());
    // `tb` leaves its window's active tab; the preview still shows it.
    b.send(&ClientMsg::NewTab { cwd_from: None });
    b.wait_workspace(|w| w.tabs.len() == 2 && w.active_tab == 1);

    a.type_str(tb, "echo seen-$((40+2))\r");
    a.wait_screen(tb, "seen-42");
    b.drain_quiet(PAST_POLL);
    let tab0 = |c: &TestClient| c.workspace.as_ref().expect("view").tabs[0].status;
    assert_eq!(
        tab0(&b),
        StatusView::Idle,
        "output in a previewed terminal is seen"
    );

    // Without the preview the same output is new.
    preview(&a, None);
    round_trip(&mut a);
    b.type_str(tb, "echo unseen-$((40+2))\r");
    b.wait_until("new output", |c| tab0(c) == StatusView::NewOutput);
}

#[test]
fn reveal_raises_the_other_window_with_the_token() {
    let server = TestServer::start();
    let (mut b, tb) = attach_two_tabs(&server);
    let (mut a, ta) = attach(&server);
    a.send(&ClientMsg::Reveal {
        term: TerminalId::from(tb),
        activation_token: Some("tok".into()),
    });
    b.wait_for("Raise", |_, m| matches!(m, ServerMsg::Raise { .. }));
    let ws = b.workspace.as_ref().expect("view");
    assert_eq!(ws.active_tab, 0, "the view came before the Raise");
    assert_eq!(b.raises, [Some("tok".to_owned())]);
    sync(&mut a, ta, "after");
    a.drain_quiet(QUIET);
    assert!(a.raises.is_empty(), "the requester is not raised");
}

#[test]
fn reveal_in_own_window_raises_nothing() {
    let server = TestServer::start();
    let (mut a, ta) = attach_two_tabs(&server);
    let (mut b, _) = attach(&server);
    a.send(&ClientMsg::Reveal {
        term: TerminalId::from(ta),
        activation_token: Some("tok".into()),
    });
    a.wait_workspace(|w| w.active_tab == 0);
    sync(&mut a, ta, "after");
    a.drain_quiet(QUIET);
    b.drain_quiet(QUIET);
    assert!(a.raises.is_empty() && b.raises.is_empty());
    assert!(a.opened.is_empty() && a.notices.is_empty());
}

/// A window whose active tab is split into [a, b] with `b` focused, and a
/// second tab after it; returns it, a and b.
fn attach_split_focused_second(server: &TestServer) -> (TestClient, u64, u64) {
    let (mut c, a) = attach(server);
    c.send(&ClientMsg::Split {
        term: TerminalId::from(a),
        dir: SplitDir::Right,
    });
    let ws = c.wait_workspace(|w| w.tabs.first().is_some_and(|t| leaves(t).len() == 2));
    let b = leaves(&ws.tabs[0])
        .into_iter()
        .find(|t| *t != a)
        .expect("the split's new pane");
    c.send(&ClientMsg::NewTab { cwd_from: None });
    c.wait_workspace(|w| w.tabs.len() == 2 && w.active_tab == 1);
    c.send(&ClientMsg::SelectTab { index: 0 });
    c.send(&ClientMsg::Focus {
        term: TerminalId::from(b),
    });
    c.wait_workspace(|w| w.active_tab == 0 && w.tabs[0].focused == TerminalId::from(b));
    (c, a, b)
}

#[test]
fn raise_workspace_raises_its_window_and_changes_nothing_in_it() {
    let server = TestServer::start();
    let (mut b, _, b2) = attach_split_focused_second(&server);
    let ws_b = ws_of(&b);
    let raise = |token: &str| ClientMsg::RaiseWorkspace {
        workspace: ws_b,
        activation_token: Some(token.to_owned()),
    };
    let (mut a, ta) = attach(&server);
    let unchanged = |c: &TestClient| {
        let ws = c.workspace.as_ref().expect("view");
        (ws.active_tab, ws.tabs[0].focused)
    };

    // From another window: raised with the token, its tab and focus kept.
    a.send(&raise("tok"));
    b.wait_for("Raise", |_, m| matches!(m, ServerMsg::Raise { .. }));
    assert_eq!(b.raises, [Some("tok".to_owned())]);
    assert_eq!(unchanged(&b), (0, TerminalId::from(b2)), "its focus moved");
    sync(&mut a, ta, "after");
    a.drain_quiet(QUIET);
    assert!(a.raises.is_empty(), "the requester is not raised");

    // From a window with no workspace: the same.
    let e = attach_with(&server, AttachTo::Overview);
    e.send(&raise("tok-e"));
    b.wait_until("a second Raise", |c| c.raises.len() == 2);
    assert_eq!(b.raises[1], Some("tok-e".to_owned()));
    assert_eq!(unchanged(&b), (0, TerminalId::from(b2)), "its focus moved");

    // Its own window: nothing.
    b.send(&raise("tok-b"));
    b.drain_quiet(QUIET);
    assert_eq!(b.raises.len(), 2, "{:?}", b.raises);
    assert!(b.opened.is_empty() && b.notices.is_empty());
}

#[test]
fn raise_workspace_of_a_detached_workspace_opens_it_as_reveal_does() {
    let server = TestServer::start();
    // Before the detached one: a plain attach takes a detached workspace.
    let (mut a, _) = attach(&server);
    let (d, _) = detached_workspace(&server);
    a.send(&ClientMsg::RaiseWorkspace {
        workspace: d,
        activation_token: None,
    });
    a.wait_until("OpenWindow", |c| !c.opened.is_empty());
    assert_eq!(a.opened, [d.0]);
}

#[test]
fn reveal_of_a_detached_terminal_asks_the_requester_to_open_it() {
    let server = TestServer::start();
    // Before the detached one: a plain attach takes a detached workspace.
    let (mut a, _) = attach(&server);
    let (d, td) = detached_workspace(&server);
    let reveal = ClientMsg::Reveal {
        term: TerminalId::from(td),
        activation_token: None,
    };
    // Window mode: open a window for it.
    a.send(&reveal);
    a.wait_until("OpenWindow", |c| !c.opened.is_empty());
    assert_eq!(a.opened, [d.0]);

    // Switcher mode: the window switches to it in place.
    set_mode(&a, WindowModeView::Switcher);
    a.send(&reveal);
    a.wait_workspace(|w| w.id == d);
    assert_eq!(a.opened, [d.0]);

    // An empty window attaches it in place.
    a.send(&ClientMsg::Detach);
    a.wait_eof();
    let mut e = attach_with(&server, AttachTo::Overview);
    e.wait_overview(|v| is_detached(v, d));
    e.send(&reveal);
    e.wait_workspace(|w| w.id == d);
    assert!(e.opened.is_empty(), "{:?}", e.opened);

    // The tray is told to open a window.
    e.send(&ClientMsg::Detach);
    e.wait_eof();
    let mut tray = attach_with(&server, AttachTo::Tray);
    tray.wait_overview(|v| is_detached(v, d));
    tray.send(&reveal);
    tray.wait_until("OpenWindow", |c| !c.opened.is_empty());
    assert_eq!(tray.opened, [d.0]);
}

#[test]
fn empty_window_attaches_a_chosen_workspace() {
    let server = TestServer::start();
    // Before the detached one: a plain attach takes a detached workspace.
    let (a, _) = attach(&server);
    let (d, td) = detached_workspace(&server);

    let mut e = attach_with(&server, AttachTo::Overview);
    e.wait_overview(|v| is_detached(v, d));
    e.send(&ClientMsg::SwitchWorkspace {
        to: AttachTo::Workspace(d),
        launch: None,
    });
    e.wait_workspace(|w| w.id == d);
    // It is a window now: it types into its own terminal.
    sync(&mut e, td, "attached");

    // Workspaces shown in a window are refused: it stays empty.
    let mut e2 = attach_with(&server, AttachTo::Overview);
    for to in [d, ws_of(&a)] {
        let before = e2.notices.len();
        e2.send(&ClientMsg::SwitchWorkspace {
            to: AttachTo::Workspace(to),
            launch: None,
        });
        e2.wait_until("a Notice", |c| c.notices.len() > before);
    }
    round_trip(&mut e2);
    assert!(e2.workspace.is_none() && !e2.eof, "still an empty window");

    // A new workspace, with the name the user gave it.
    e2.send(&ClientMsg::SwitchWorkspace {
        to: AttachTo::NewWorkspace {
            cwd_from: None,
            name: Some("from the overview".into()),
        },
        launch: None,
    });
    let ws = e2.wait_workspace(|w| w.tabs.len() == 1);
    assert!(ws.id != d && ws.id != ws_of(&a));
    assert_eq!(ws.name, "from the overview");
}

#[test]
fn show_overview_goes_to_the_last_focused_window_or_back() {
    let server = TestServer::start();
    let _keep = detached_workspace(&server);
    let mut tray = attach_with(&server, AttachTo::Tray);
    tray.send(&ClientMsg::ShowOverview {
        activation_token: Some("t1".into()),
        request: OverviewRequest::Show,
    });
    tray.wait_until("OpenOverview", |c| !c.open_overviews.is_empty());
    assert_eq!(tray.open_overviews, [OverviewRequest::Show]);

    let (mut a, ta) = attach(&server);
    let (mut b, tb) = attach(&server);
    let looking = |v: &OverviewView| -> Vec<u64> {
        terminals(v)
            .filter(|t| t.looking)
            .map(|t| t.view.id.0)
            .collect()
    };
    a.send(&ClientMsg::WindowFocused { focused: true });
    tray.wait_overview(|v| looking(v) == [ta]);
    a.send(&ClientMsg::WindowFocused { focused: false });
    b.send(&ClientMsg::WindowFocused { focused: true });
    tray.wait_overview(|v| looking(v) == [tb]);

    tray.send(&ClientMsg::ShowOverview {
        activation_token: Some("tok".into()),
        request: OverviewRequest::ConfirmQuitAll,
    });
    b.wait_until("OverviewRequest", |c| !c.overview_requests.is_empty());
    assert_eq!(b.raises, [Some("tok".to_owned())], "raised first");
    assert_eq!(b.overview_requests, [OverviewRequest::ConfirmQuitAll]);
    a.drain_quiet(QUIET);
    assert!(a.raises.is_empty() && a.overview_requests.is_empty());
    assert_eq!(tray.open_overviews.len(), 1);
}

#[test]
fn program_notification_reaches_the_tray() {
    let server = TestServer::start();
    let (a, ta) = attach(&server);
    let mut tray = attach_with(&server, AttachTo::Tray);
    tray.wait_overview(|v| v.workspaces.len() == 1);
    a.type_str(ta, &format!("{NOTIFY}\r"));
    tray.wait_until("a notification", |c| !c.notifications.is_empty());
    tray.drain_quiet(QUIET);
    assert_eq!(tray.notifications.len(), 1, "{:?}", tray.notifications);
    let n = &tray.notifications[0];
    assert_eq!(n.term.0, ta);
    assert_eq!(n.title.as_deref(), Some("Build"));
    assert_eq!(n.body, "done");
    assert_eq!(n.source, NotifySourceView::Osc777);
}

/// Types into `t` a line that waits for `go` to exist, then prints `then`.
fn when_file(c: &TestClient, t: u64, go: &std::path::Path, then: &str) {
    let go = go.to_str().expect("utf-8 path");
    c.type_str(
        t,
        &format!("while [ ! -e '{go}' ]; do sleep 0.05; done; {then}\r"),
    );
}

#[test]
fn program_notification_of_a_detached_terminal_reaches_the_tray() {
    let dir = tempfile::tempdir().expect("tempdir");
    let go = dir.path().join("go");
    let server = TestServer::start();
    let (mut a, ta) = attach(&server);
    let id = ws_of(&a);
    let mut tray = attach_with(&server, AttachTo::Tray);
    when_file(&a, ta, &go, NOTIFY);
    a.send(&ClientMsg::Detach);
    a.wait_eof();
    tray.wait_overview(|v| is_detached(v, id));

    std::fs::write(&go, b"").expect("go");
    tray.wait_until("a notification", |c| !c.notifications.is_empty());
    let n = &tray.notifications[0];
    assert_eq!(n.term.0, ta);
    assert_eq!(n.title.as_deref(), Some("Build"));
    assert_eq!(n.body, "done");
}

#[test]
fn program_notification_without_a_tray_is_dropped_quietly() {
    let dir = tempfile::tempdir().expect("tempdir");
    let go = dir.path().join("go");
    let server = TestServer::start();
    let (mut a, ta) = attach(&server);
    let id = ws_of(&a);
    let (mut b, _) = attach(&server);
    b.send(&ClientMsg::SubscribeOverview { on: true });
    // The title after the notification proves it was handled.
    when_file(
        &a,
        ta,
        &go,
        &format!(r"{NOTIFY}; printf '\033]2;after-notify\007'"),
    );
    a.send(&ClientMsg::Detach);
    a.wait_eof();
    b.wait_overview(|v| is_detached(v, id));

    std::fs::write(&go, b"").expect("go");
    b.wait_overview(|v| terminal(v, ta).is_some_and(|t| t.title == "after-notify"));
    b.drain_quiet(QUIET);
    assert!(!b.eof && !b.window_closed, "the window stays connected");
    assert!(b.notifications.is_empty(), "{:?}", b.notifications);
    // Nothing was held for a tray that comes later.
    let mut tray = attach_with(&server, AttachTo::Tray);
    tray.wait_overview(|v| v.workspaces.len() == 2);
    tray.drain_quiet(QUIET);
    assert!(tray.notifications.is_empty(), "{:?}", tray.notifications);
}

#[test]
fn program_notification_flood_is_capped_for_the_tray() {
    let server = TestServer::start();
    let (mut a, ta) = attach(&server);
    let mut tray = attach_with(&server, AttachTo::Tray);
    tray.wait_overview(|v| v.workspaces.len() == 1);
    let burst = format!("i=0; while [ $i -lt 20 ]; do {NOTIFY}; i=$((i+1)); done");
    a.type_str(ta, &format!("{burst}; echo burst-$((40+2))\r"));
    a.wait_screen(ta, "burst-42");
    tray.wait_until("ten notifications", |c| c.notifications.len() >= 10);
    tray.drain_quiet(PAST_POLL);
    assert_eq!(tray.notifications.len(), 10);
}

#[test]
fn desktop_hint_is_one_notice_and_is_held_without_a_window() {
    let server = TestServer::start();
    let _keep = detached_workspace(&server);
    let mut tray = attach_with(&server, AttachTo::Tray);
    tray.send(&ClientMsg::DesktopServices {
        tray_host: false,
        notification_service: true,
        hint: Some("Install a tray host".into()),
    });
    let v = tray.wait_overview(|v| v.desktop.checked);
    assert!(!v.desktop.tray_host && v.desktop.notification_service);

    // Held for the next window, then dropped.
    let (mut a, ta) = attach(&server);
    a.wait_until("the hint", |c| !c.notices.is_empty());
    let (mut b, _) = attach(&server);
    b.drain_quiet(QUIET);
    a.drain_quiet(QUIET);
    assert_eq!(a.notices, ["Install a tray host"]);
    assert!(b.notices.is_empty(), "{:?}", b.notices);

    // With a window open, to the most recently focused one.
    a.send(&ClientMsg::WindowFocused { focused: true });
    tray.wait_overview(|v| terminal(v, ta).is_some_and(|t| t.looking));
    tray.send(&ClientMsg::DesktopServices {
        tray_host: false,
        notification_service: false,
        hint: Some("Install a notification service".into()),
    });
    a.wait_until("the second hint", |c| c.notices.len() == 2);
    b.drain_quiet(QUIET);
    assert!(b.notices.is_empty(), "{:?}", b.notices);
}

#[test]
fn attention_is_in_the_view() {
    let server = TestServer::start();
    let (mut a, ta) = attach(&server);
    a.send(&ClientMsg::SubscribeOverview { on: true });
    a.send(&ClientMsg::SetAttention {
        term: TerminalId::from(ta),
        attention: AttentionView::Muted,
    });
    a.wait_overview(|v| terminal(v, ta).is_some_and(|t| t.attention == AttentionView::Muted));
    let tray = attach_with(&server, AttachTo::Tray);
    tray.send(&ClientMsg::SetAttention {
        term: TerminalId::from(ta),
        attention: AttentionView::Watched,
    });
    a.wait_overview(|v| terminal(v, ta).is_some_and(|t| t.attention == AttentionView::Watched));
}

#[test]
fn row_actions_act_by_id() {
    let server = TestServer::start();
    let (mut a, _) = attach(&server);
    for _ in 0..4 {
        a.send(&ClientMsg::NewTab { cwd_from: None });
    }
    let ws = a.wait_workspace(|w| w.tabs.len() == 5);
    let tab = |i: usize| ws.tabs[i].id;

    // From another window.
    let (b, _) = attach(&server);
    b.send(&ClientMsg::RenameTab {
        tab: tab(0),
        title: Some("by-b".into()),
    });
    a.wait_workspace(|w| w.tabs[0].title == "by-b");
    b.send(&ClientMsg::CloseTab { tab: tab(1) });
    a.wait_workspace(|w| w.tabs.len() == 4);

    // From an empty window.
    let mut e = attach_with(&server, AttachTo::Overview);
    e.send(&ClientMsg::RenameTab {
        tab: tab(0),
        title: Some("by-e".into()),
    });
    a.wait_workspace(|w| w.tabs[0].title == "by-e");
    e.send(&ClientMsg::CloseTerminal {
        term: TerminalId::from(leaves(&ws.tabs[2])[0]),
    });
    a.wait_workspace(|w| w.tabs.len() == 3);
    e.send(&ClientMsg::MoveTabToNewWindow { tab: tab(3) });
    e.wait_until("OpenWindow", |c| !c.opened.is_empty());
    a.wait_workspace(|w| w.tabs.len() == 2);

    // Reopening from an empty window shows it there.
    e.wait_until("closed sessions", |c| {
        c.closed.as_ref().is_some_and(|l| l.len() == 2)
    });
    let session = e.closed.as_ref().expect("closed")[0].id;
    e.send(&ClientMsg::ReopenClosed {
        session,
        rerun: false,
        launch: None,
    });
    let reopened = e.wait_workspace(|w| w.tabs.len() == 1);
    assert_ne!(reopened.id, ws.id);
    // From the tray: a window is opened for it.
    let mut tray = attach_with(&server, AttachTo::Tray);
    tray.wait_until("closed sessions", |c| {
        c.closed.as_ref().is_some_and(|l| l.len() == 1)
    });
    let session = tray.closed.as_ref().expect("closed")[0].id;
    tray.send(&ClientMsg::ReopenClosed {
        session,
        rerun: false,
        launch: None,
    });
    tray.wait_until("OpenWindow", |c| !c.opened.is_empty());
}

#[test]
fn quit_all_from_an_empty_window_ends_everything() {
    let mut server = TestServer::start();
    let (mut a, _) = attach(&server);
    let mut e = attach_with(&server, AttachTo::Overview);
    e.wait_overview(|v| v.workspaces.len() == 1);
    e.send(&ClientMsg::QuitAll);
    server.wait_exit();
    a.wait_eof();
    assert!(a.window_closed);
    e.wait_eof();
}

#[test]
fn empty_window_can_end_a_workspace() {
    let server = TestServer::start();
    let (_a, _) = attach(&server);
    let (d, _) = detached_workspace(&server);
    let mut e = attach_with(&server, AttachTo::Overview);
    e.wait_overview(|v| is_detached(v, d));
    e.send(&ClientMsg::EndWorkspace { workspace: d });
    e.wait_overview(|v| v.workspaces.iter().all(|w| w.id != d));
    assert!(!e.eof && !e.window_closed, "still an empty window");
}

#[test]
fn end_workspace_from_the_tray_is_ignored() {
    let server = TestServer::start();
    let (mut a, ta) = attach(&server);
    let mut tray = attach_with(&server, AttachTo::Tray);
    tray.send(&ClientMsg::EndWorkspace {
        workspace: ws_of(&a),
    });
    round_trip(&mut tray);
    sync(&mut a, ta, "alive");
    assert!(!a.window_closed && !a.eof);
}

#[test]
fn quit_all_from_the_tray_is_ignored() {
    let server = TestServer::start();
    let (mut a, ta) = attach(&server);
    let mut tray = attach_with(&server, AttachTo::Tray);
    tray.send(&ClientMsg::QuitAll);
    round_trip(&mut tray);
    sync(&mut a, ta, "alive");
    assert!(!a.window_closed && !a.eof);
}

#[test]
fn mark_all_seen_from_the_tray_is_ignored() {
    let server = TestServer::start();
    let (mut a, four) = four_to_clear(&server);
    let mut tray = attach_with(&server, AttachTo::Tray);
    tray.wait_overview(|v| {
        four.iter()
            .all(|t| status_in(v, *t) != Some(StatusView::Idle))
    });
    tray.send(&ClientMsg::MarkAllSeen);
    round_trip(&mut tray);
    // Past a status poll, so a Clear all would show.
    tray.drain_quiet(PAST_POLL);
    let v = tray.overview.clone().expect("overview");
    for t in four {
        assert_ne!(status_in(&v, t), Some(StatusView::Idle), "{t} cleared");
    }
    sync(&mut a, four[0], "alive");
}

#[test]
fn detach_from_an_observer_closes_it() {
    let server = TestServer::start();
    let (mut a, ta) = attach(&server);
    for to in [AttachTo::Overview, AttachTo::Tray] {
        let mut o = attach_with(&server, to);
        o.wait_overview(|v| v.workspaces.len() == 1);
        o.send(&ClientMsg::Detach);
        o.wait_eof();
    }
    sync(&mut a, ta, "alive");
}

#[test]
fn a_slow_tray_gets_the_notification_before_the_overview_it_caused() {
    const TABS: usize = 32;
    const RENAMES: usize = 50;
    let server = TestServer::start();
    let (mut a, ta) = attach(&server);
    for _ in 1..TABS {
        a.send(&ClientMsg::NewTab { cwd_from: None });
    }
    let ws = a.wait_workspace(|w| w.tabs.len() == TABS);
    // Big titles make each Overview large (about 1 KiB a tab).
    let big = |i: usize| format!("{i:03}{}", "\u{1f600}".repeat(253));
    for (i, tab) in ws.tabs.iter().enumerate() {
        a.send(&ClientMsg::RenameTab {
            tab: tab.id,
            title: Some(big(900 + i)),
        });
    }
    let last_setup = big(900 + TABS - 1);
    a.wait_workspace(|w| w.tabs[TABS - 1].title == last_setup);
    a.send(&ClientMsg::SubscribeOverview { on: true });

    // A tray that reads its first Overview, then nothing for a while.
    let stream = server.raw_stream();
    let hello = ClientMsg::Hello {
        proto: PROTO_VERSION,
        client_version: "test".into(),
    };
    write_msg(&mut &stream, &hello).expect("hello");
    let attach_msg = ClientMsg::Attach {
        to: AttachTo::Tray,
        launch: None,
        env: Box::default(),
    };
    write_msg(&mut &stream, &attach_msg).expect("attach");
    set_read_timeout(&stream, Some(LIVENESS)).expect("timeout");
    let mut reader = FrameReader::new(&stream);
    while !matches!(
        reader.read_msg::<ServerMsg>().expect("read").expect("eof"),
        ServerMsg::Overview(_)
    ) {}

    // Far more view bytes than a socket buffer holds: the tray's session is
    // stuck writing, with a later view waiting to be written.
    let tab0 = ws.tabs[0].id;
    for i in 0..RENAMES {
        a.send(&ClientMsg::RenameTab {
            tab: tab0,
            title: Some(big(i)),
        });
    }
    let last = big(RENAMES - 1);
    a.wait_workspace(|w| w.tabs[0].title == last);
    // The notification, then a title: the view showing the title is caused
    // after the notification.
    let title = r"printf '\033]2;after-notify\007'";
    a.type_str(ta, &format!("{NOTIFY}; {title}\r"));
    a.wait_overview(|v| terminal(v, ta).is_some_and(|t| t.title == "after-notify"));

    let mut notified = false;
    loop {
        match reader.read_msg::<ServerMsg>().expect("read").expect("eof") {
            ServerMsg::TerminalNotification(n) => {
                assert_eq!(n.body, "done");
                notified = true;
            }
            ServerMsg::Overview(v)
                if terminal(&v, ta).is_some_and(|t| t.title == "after-notify") =>
            {
                assert!(notified, "the Overview came before the notification");
                break;
            }
            _ => {}
        }
    }
}

#[test]
fn a_preview_of_a_terminal_that_ends_is_cleared() {
    let server = TestServer::start();
    let (mut b, tb) = attach(&server);
    let (mut a, _) = attach(&server);
    a.send(&ClientMsg::SubscribeOverview { on: true });
    let updates = |c: &TestClient, t: u64| c.updates.get(&t).copied().unwrap_or(0);

    // Killed (closed by its window), then exited (typed `exit` through the
    // preview).
    let mut ended = vec![tb];
    for how in ["killed", "exited"] {
        b.send(&ClientMsg::NewTab { cwd_from: None });
        let ws = b.wait_workspace(|w| !ended.contains(&active_terms(w)[0]));
        let t = active_terms(&ws)[0];
        ended.push(t);
        preview(&a, Some(t));
        a.wait_until("the preview's first update", |c| c.size_of(t).is_some());
        if how == "killed" {
            b.send(&ClientMsg::CloseTerminal {
                term: TerminalId::from(t),
            });
        } else {
            a.type_str(t, "exit\r");
        }
        a.wait_overview(|v| terminal(v, t).is_none());
        let seen = updates(&a, t);
        a.type_str(t, "echo stale-$((40+2))\r");
        round_trip(&mut a);
        a.drain_quiet(QUIET);
        assert_eq!(updates(&a, t), seen, "{how}: the preview still streams");
        assert!(!a.eof && !a.window_closed, "{how}");
    }
    // The preview works again afterwards, and nothing typed above reached
    // a live terminal.
    preview(&a, Some(tb));
    sync(&mut a, tb, "again");
    assert!(!b.screen_text(tb).contains("stale-42"));
}

/// A program report that its task is done (OSC 7501).
const DONE: &str = r"printf '\033]7501;state=done\033\\'";

/// Terminal `t`'s status in the Overview.
fn status_in(v: &OverviewView, t: u64) -> Option<StatusView> {
    terminal(v, t).map(|o| o.view.status)
}

/// Gives window `c` a second tab, then makes its first tab's terminal Done
/// and the second tab's terminal New output (output while hidden); returns
/// both, with the first tab active.
fn done_and_new_output(c: &mut TestClient) -> (u64, u64) {
    let done = active_terms(c.workspace.as_ref().expect("view"))[0];
    c.send(&ClientMsg::NewTab { cwd_from: None });
    let ws = c.wait_workspace(|w| w.tabs.len() == 2 && w.active_tab == 1);
    let new = active_terms(&ws)[0];
    c.type_str(done, &format!("{DONE}\r"));
    c.send(&ClientMsg::SelectTab { index: 0 });
    c.wait_workspace(|w| w.active_tab == 0);
    c.type_str(new, "echo out-$((40+2))\r");
    let status =
        |w: &WorkspaceView, t: u64| w.terminals.iter().find(|v| v.id.0 == t).map(|v| v.status);
    c.wait_workspace(|w| {
        status(w, done) == Some(StatusView::Done) && status(w, new) == Some(StatusView::NewOutput)
    });
    (done, new)
}

/// Window `a` with a Done and a New output terminal, and a detached
/// workspace with the same; returns `a` and the four terminals.
fn four_to_clear(server: &TestServer) -> (TestClient, [u64; 4]) {
    // `a` first: a window attaching later would take the detached workspace.
    let (mut a, _) = attach(server);
    let (a1, a2) = done_and_new_output(&mut a);
    let (mut b, _) = attach(server);
    let (b1, b2) = done_and_new_output(&mut b);
    b.send(&ClientMsg::Detach);
    b.wait_eof();
    (a, [a1, a2, b1, b2])
}

#[test]
fn mark_all_seen_clears_every_workspace() {
    let server = TestServer::start();
    let (mut a, four) = four_to_clear(&server);
    a.send(&ClientMsg::SubscribeOverview { on: true });
    a.wait_overview(|v| {
        four.iter()
            .all(|t| status_in(v, *t) != Some(StatusView::Idle))
    });

    a.send(&ClientMsg::MarkAllSeen);
    a.wait_overview(|v| {
        four.iter()
            .all(|t| status_in(v, *t) == Some(StatusView::Idle))
    });
}

#[test]
fn mark_all_seen_from_an_empty_window() {
    let server = TestServer::start();
    let (_a, four) = four_to_clear(&server);
    let mut e = attach_with(&server, AttachTo::Overview);
    e.wait_overview(|v| {
        four.iter()
            .all(|t| status_in(v, *t) != Some(StatusView::Idle))
    });

    e.send(&ClientMsg::MarkAllSeen);
    e.wait_overview(|v| {
        four.iter()
            .all(|t| status_in(v, *t) == Some(StatusView::Idle))
    });
}

/// A focused window showing two terminals side by side, with its Overview
/// open on the first; returns it and both terminals.
fn split_window_previewing_its_first(server: &TestServer) -> (TestClient, u64, u64) {
    let (mut a, t1) = attach(server);
    a.send(&ClientMsg::Split {
        term: TerminalId::from(t1),
        dir: SplitDir::Right,
    });
    let ws = a.wait_workspace(|w| leaves(&w.tabs[0]).len() == 2);
    let t2 = leaves(&ws.tabs[0])[1];
    a.send(&ClientMsg::WindowFocused { focused: true });
    // Subscribes; its first view comes before the preview.
    round_trip(&mut a);
    preview(&a, Some(t1));
    // Waits for the state, not for a count: the shells' own output (a title,
    // a prompt) publishes Overviews of their own, and one sent before the
    // preview reached the server would satisfy a `round_trip` (#302).
    a.wait_overview(|v| looking(v) == [t1]);
    (a, t1, t2)
}

#[test]
fn subscribed_window_panes_are_not_looked_at() {
    let server = TestServer::start();
    let (mut a, t1, t2) = split_window_previewing_its_first(&server);

    a.type_str(t2, "echo behind-$((40+2))\r");
    let v = a.wait_overview(|v| status_in(v, t2) == Some(StatusView::NewOutput));
    assert_eq!(looking(&v), [t1], "only the preview is looked at");
}

#[test]
fn closing_the_overview_restores_looked_at() {
    let server = TestServer::start();
    let (a, t1, t2) = split_window_previewing_its_first(&server);
    let mut tray = attach_with(&server, AttachTo::Tray);
    tray.wait_overview(|v| looking(v) == [t1]);

    a.send(&ClientMsg::SubscribeOverview { on: false });
    preview(&a, None);
    tray.wait_overview(|v| looking(v) == [t1, t2]);
}

/// Reads `c` until nothing arrives for `QUIET`, counting full updates of
/// terminal `t`.
fn full_updates_until_quiet(c: &mut TestClient, t: u64) -> usize {
    let mut n = 0;
    while let Some(r) = c.next(QUIET) {
        if matches!(&r.msg, ServerMsg::TermUpdate(u) if u.term.0 == t && u.full) {
            n += 1;
        }
    }
    n
}

#[test]
fn previewing_an_own_terminal_does_not_restream_it() {
    let server = TestServer::start();
    let (_b, tb) = attach(&server);
    let (mut a, t1) = attach(&server);
    a.wait_until("first update", |c| c.size_of(t1).is_some());
    a.send(&ClientMsg::SubscribeOverview { on: true });
    a.drain_quiet(QUIET);

    preview(&a, Some(t1));
    assert_eq!(
        full_updates_until_quiet(&mut a, t1),
        0,
        "own terminal re-streamed"
    );
    // The count sees a stream starting: another window's terminal starts with one.
    preview(&a, Some(tb));
    assert_eq!(full_updates_until_quiet(&mut a, tb), 1, "foreign preview");
}

#[test]
fn previewing_an_own_background_terminal_streams_it_until_closed() {
    let server = TestServer::start();
    let (mut a, t) = attach_two_tabs(&server);
    let shown = active_terms(a.workspace.as_ref().expect("view"))[0];
    a.send(&ClientMsg::SubscribeOverview { on: true });
    a.drain_quiet(QUIET);

    // A terminal in the window's own background tab is not on its screen.
    preview(&a, Some(t));
    assert_eq!(full_updates_until_quiet(&mut a, t), 1, "background preview");

    a.send(&ClientMsg::SubscribeOverview { on: false });
    preview(&a, None);
    // Messages are handled in order: once the shown terminal echoes, the
    // preview has stopped.
    sync(&mut a, shown, "closed");
    let seen = a.updates.get(&t).copied().unwrap_or(0);
    // Output in `t`, typed through another preview.
    let mut e = attach_with(&server, AttachTo::Overview);
    preview(&e, Some(t));
    sync(&mut e, t, "after");
    a.drain_quiet(QUIET);
    assert_eq!(
        a.updates.get(&t).copied().unwrap_or(0),
        seen,
        "the closed preview still streams"
    );
}

struct HelperServer {
    server: TestServer,
    launches: crossbeam_channel::Receiver<HelperExit>,
    /// The session bus address of each launch, in order.
    buses: crossbeam_channel::Receiver<Option<String>>,
    fail: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl HelperServer {
    fn start() -> Self {
        let (tx, launches) = crossbeam_channel::unbounded();
        let (bus_tx, buses) = crossbeam_channel::unbounded();
        let fail = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let fake = common::FakeLauncher {
            launches: tx,
            buses: bus_tx,
            fail: fail.clone(),
        };
        let server = TestServer::start_with_config(|c| {
            c.helper = Some(std::sync::Arc::new(fake));
        });
        Self {
            server,
            launches,
            buses,
            fail,
        }
    }

    /// As [`Self::start`], with settings that follow the returned sender.
    fn start_live() -> (Self, crossbeam_channel::Sender<LiveSettings>) {
        Self::start_live_from(false)
    }

    /// As [`Self::start_live`], with the file wanting a helper at start as `wanted`.
    fn start_live_from(wanted: bool) -> (Self, crossbeam_channel::Sender<LiveSettings>) {
        let (tx, launches) = crossbeam_channel::unbounded();
        let (bus_tx, buses) = crossbeam_channel::unbounded();
        let fail = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let fake = common::FakeLauncher {
            launches: tx,
            buses: bus_tx,
            fail: fail.clone(),
        };
        let (server, live) = TestServer::start_live(|c| {
            c.helper = Some(std::sync::Arc::new(fake));
            c.helper_wanted = wanted;
        });
        (
            Self {
                server,
                launches,
                buses,
                fail,
            },
            live,
        )
    }

    /// The next launch, within [`LIVENESS`].
    fn launched(&self, why: &str) -> HelperExit {
        self.launches
            .recv_timeout(LIVENESS)
            .unwrap_or_else(|_| panic!("not launched: {why}"))
    }

    /// The session bus address the next launch not yet read was given, within [`LIVENESS`].
    fn bus_of_launch(&self) -> Option<String> {
        self.buses
            .recv_timeout(LIVENESS)
            .expect("a launch's address")
    }

    /// No launch within [`QUIET`].
    fn quiet(&self, why: &str) {
        assert!(
            self.launches.recv_timeout(QUIET).is_err(),
            "launched: {why}"
        );
    }
}

fn crashed() -> HelperEnd {
    HelperEnd::Failed {
        how: "signal: 11 (SIGSEGV)".into(),
    }
}

#[test]
fn a_running_helper_is_started_once() {
    // The first window starts it; while it runs, neither an empty window,
    // the tray connecting nor a second window starts another. That
    // observers alone never launch is the Helper unit tests' job.
    let h = HelperServer::start();
    let (_w1, _) = attach(&h.server);
    let _running = h.launched("the first real window starts it");
    let _empty = attach_with(&h.server, AttachTo::Overview);
    let _tray = attach_with(&h.server, AttachTo::Tray);
    let (_w2, _) = attach(&h.server);
    h.quiet("one is running");
}

/// A window with a workspace that sends `bus` as its session bus address.
fn attach_on_bus(server: &TestServer, bus: Option<&str>) -> TestClient {
    let mut env = ClientEnv::default();
    env.session_bus = bus.map(str::to_owned);
    let mut c = server.connect_with(ClientOptions {
        env,
        ..ClientOptions::default()
    });
    c.wait_workspace(|w| !w.tabs.is_empty());
    c
}

#[test]
fn a_windows_session_bus_reaches_the_helper_launch() {
    let h = HelperServer::start();
    let _w = attach_on_bus(&h.server, Some("unix:path=/run/user/1000/bus"));
    let exit = h.launched("the window starts it");
    assert_eq!(
        h.bus_of_launch().as_deref(),
        Some("unix:path=/run/user/1000/bus")
    );
    // A second window on another bus does not restart it; the next launch uses the latest address, and a window
    // that sends none leaves it.
    let _w2 = attach_on_bus(&h.server, Some("unix:path=/run/user/1001/bus"));
    let _w3 = attach_on_bus(&h.server, None);
    h.quiet("one is running");
    exit.ended(crashed());
    let _again = h.launched("restarted after the crash");
    assert_eq!(
        h.bus_of_launch().as_deref(),
        Some("unix:path=/run/user/1001/bus")
    );
}

#[test]
fn a_helper_that_crashes_before_connecting_is_restarted() {
    let h = HelperServer::start();
    let (_w, _) = attach(&h.server);
    h.launched("first").ended(crashed());
    let _again = h.launched("restarted after the crash");
}

#[test]
fn a_connected_helper_that_crashes_is_restarted() {
    let h = HelperServer::start();
    let (_w, _) = attach(&h.server);
    let exit = h.launched("first");
    let mut tray = attach_with(&h.server, AttachTo::Tray);
    tray.wait_overview(|_| true);
    tray.disconnect();
    exit.ended(crashed());
    let _again = h.launched("restarted after the crash");
}

/// Tabs a stuck reader's workspace view grows by, and renames that fill its
/// queue, in the overflow tests.
const TABS: usize = 32;
const RENAMES: usize = 50;

/// A server with a fake helper launcher and a small bytes budget for a
/// client's queue, and the receiver of its launches' exit reporters. The
/// budget is above what a window that reads legitimately queues (an
/// `Activity` message for each of its terminals, 64 bytes each, when its
/// session lags) and below four of the notifications [`NOTIFY_THEN_TITLE`]
/// sends, so only a connection that reads nothing crosses it. (A message
/// budget of two is crossed by a window that is merely slow.)
fn overflow_server() -> (TestServer, crossbeam_channel::Receiver<HelperExit>) {
    let (tx, launches) = crossbeam_channel::unbounded();
    let fake = common::FakeLauncher {
        launches: tx,
        buses: crossbeam_channel::unbounded().0,
        fail: std::sync::Arc::default(),
    };
    let server = TestServer::start_with_config(|c| {
        c.helper = Some(std::sync::Arc::new(fake));
        c.queue_budget.bytes = 8192;
    });
    (server, launches)
}

/// A title big enough that a few views fill a socket buffer.
fn big_title(i: usize) -> String {
    format!("{i:03}{}", "\u{1f600}".repeat(253))
}

/// Eight program notifications with the longest body (about 2 KB each, the
/// most the server keeps; ten a terminal are allowed in ten seconds), then a
/// title change that follows them.
const NOTIFY_THEN_TITLE: &str = concat!(
    r"B=$(head -c 3000 /dev/zero | tr '\0' x); ",
    r#"for i in 1 2 3 4 5 6 7 8; do printf '\033]777;notify;Build;%s\007' "$B"; done; "#,
    r"printf '\033]2;after-notify\007'"
);

/// A raw connection that has said hello and attached to `to`, with a read
/// timeout: the test reads what it wants and then reads nothing, so the
/// server's session for it gets stuck writing.
fn raw_attach(server: &TestServer, to: AttachTo) -> jetty_platform::Stream {
    let stream = server.raw_stream();
    common::send_hello(&stream);
    write_msg(
        &mut &stream,
        &ClientMsg::Attach {
            to,
            launch: None,
            env: Box::default(),
        },
    )
    .expect("attach");
    set_read_timeout(&stream, Some(LIVENESS)).expect("timeout");
    stream
}

#[test]
fn an_overflowing_tray_reaches_the_helper() {
    let (dir, _) = common::canonical_tempdir();
    let flag = dir.path().join("go");
    let (server, launches) = overflow_server();
    let (mut a, ta) = attach(&server);
    let exit = launches.recv_timeout(LIVENESS).expect("first launch");
    for _ in 1..TABS {
        a.send(&ClientMsg::NewTab { cwd_from: None });
    }
    let ws = a.wait_workspace(|w| w.tabs.len() == TABS);

    // A tray that reads its first Overview, then nothing: big Overviews
    // leave its session stuck writing.
    let stream = raw_attach(&server, AttachTo::Tray);
    let mut reader = FrameReader::new(&stream);
    while !matches!(
        reader.read_msg::<ServerMsg>().expect("read").expect("eof"),
        ServerMsg::Overview(_)
    ) {}
    // Every tab, so that the views fill the tray's socket buffer however
    // much of them the server coalesces.
    for tab in &ws.tabs {
        for i in 0..RENAMES {
            a.send(&ClientMsg::RenameTab {
                tab: tab.id,
                title: Some(big_title(i)),
            });
        }
    }
    let last = big_title(RENAMES - 1);
    a.wait_workspace(|w| w.tabs.iter().all(|t| t.title == last));

    // The terminal notifies once `go` exists, with no window to take them:
    // only the tray's queue fills.
    a.type_str(
        ta,
        &format!(
            "until [ -e {} ]; do :; done; {NOTIFY_THEN_TITLE}\r",
            flag.display()
        ),
    );
    a.send(&ClientMsg::Detach);
    a.wait_eof();
    let mut e = attach_with(&server, AttachTo::Overview);
    e.wait_overview(|_| true);
    std::fs::write(&flag, b"").expect("flag");
    e.wait_overview(|v| terminal(v, ta).is_some_and(|t| t.title == "after-notify"));

    // The router handled the notifications before the title, so it has
    // dropped the tray by now.
    exit.ended(HelperEnd::Exited);
    let _again = launches
        .recv_timeout(LIVENESS)
        .expect("started again after the drop");
}

#[test]
fn an_overflowing_window_starts_no_helper() {
    let (server, launches) = overflow_server();
    // A window that reads up to a workspace of many tabs, then nothing:
    // big workspace views leave its session stuck writing.
    let stream = raw_attach(&server, AttachTo::Default);
    let mut reader = FrameReader::new(&stream);
    let mut view = |want: usize| loop {
        match reader.read_msg::<ServerMsg>().expect("read").expect("eof") {
            ServerMsg::Workspace(ws) if ws.tabs.len() >= want => break ws,
            _ => {}
        }
    };
    let first = view(1);
    let ta = leaves(&first.tabs[0])[0];
    let exit = launches.recv_timeout(LIVENESS).expect("first launch");
    for _ in 1..TABS {
        write_msg(&mut &stream, &ClientMsg::NewTab { cwd_from: None }).expect("tab");
    }
    let ws = view(TABS);
    for tab in &ws.tabs {
        for i in 0..RENAMES {
            let rename = ClientMsg::RenameTab {
                tab: tab.id,
                title: Some(big_title(i)),
            };
            write_msg(&mut &stream, &rename).expect("rename");
        }
    }
    // The window now reads nothing. Its terminal notifies, which counts
    // against its queue; a window that watches the Overview sees the title
    // that follows, so the router has dropped the window by then.
    let input = ClientMsg::Input {
        term: TerminalId::from(ta),
        bytes: format!("{NOTIFY_THEN_TITLE}\r").into_bytes(),
    };
    write_msg(&mut &stream, &input).expect("type");
    let mut e = attach_with(&server, AttachTo::Overview);
    e.wait_overview(|v| terminal(v, ta).is_some_and(|t| t.title == "after-notify"));

    // A window is not the tray: the helper ending cleanly is not a restart.
    exit.ended(HelperEnd::Exited);
    assert!(
        launches.recv_timeout(QUIET).is_err(),
        "started again for a window that was dropped"
    );
}

#[test]
fn a_launch_that_failed_is_retried_by_the_next_window() {
    let h = HelperServer::start();
    h.fail.store(true, std::sync::atomic::Ordering::SeqCst);
    let (_w1, _) = attach(&h.server);
    h.quiet("the launch failed");
    h.fail.store(false, std::sync::atomic::Ordering::SeqCst);
    let (_w2, _) = attach(&h.server);
    let _now = h.launched("the next window retries");
}

#[test]
fn helper_goodbye_is_not_restarted() {
    let h = HelperServer::start();
    let (_w, _) = attach(&h.server);
    let exit = h.launched("first");
    let mut tray = attach_with(&h.server, AttachTo::Tray);
    tray.wait_overview(|_| true);
    tray.send(&ClientMsg::Detach);
    tray.wait_eof();
    drop(tray);
    exit.ended(HelperEnd::Exited);
    h.quiet("said goodbye");
    let (_w2, _) = attach(&h.server);
    h.quiet("said goodbye, even for a new window");
}

/// What the test server starts with, and `helper_wanted` as given.
fn live(helper_wanted: bool) -> LiveSettings {
    LiveSettings {
        shell: vec!["/bin/sh".into()],
        fallback_shells: Vec::new(),
        scrollback: 1000,
        kitty_keyboard: true,
        shell_integration: true,
        status: jetty_core::StatusThresholds::default(),
        helper_wanted,
    }
}

#[test]
fn tray_off_then_on_restarts_the_helper_once() {
    let (h, settings) = HelperServer::start_live();
    let (_w, _) = attach(&h.server);
    let exit = h.launched("first");
    let mut tray = attach_with(&h.server, AttachTo::Tray);
    tray.wait_overview(|_| true);
    tray.send(&ClientMsg::Detach);
    tray.wait_eof();
    drop(tray);
    exit.ended(HelperEnd::Exited);
    h.quiet("said goodbye");
    settings.send(live(false)).expect("the router takes it");
    h.quiet("off launches nothing");
    settings.send(live(true)).expect("the router takes it");
    let _again = h.launched("the file turned it back on");
    settings.send(live(true)).expect("the router takes it");
    h.quiet("a second true with no goodbye in between");
}

#[test]
fn jetty_tray_0_wins() {
    // No launcher is configured (`JETTY_TRAY=0`): nothing launches, and the server goes on.
    let (server, settings) = TestServer::start_live(|_| {});
    let (_w, _) = attach(&server);
    settings.send(live(true)).expect("the router takes it");
    let (_w2, _) = attach(&server);
}

#[test]
fn reloads_that_leave_it_on_do_not_restart_the_helper() {
    let (h, settings) = HelperServer::start_live_from(true);
    let (_w, _) = attach(&h.server);
    let exit = h.launched("first");
    let mut tray = attach_with(&h.server, AttachTo::Tray);
    tray.wait_overview(|_| true);
    tray.send(&ClientMsg::Detach);
    tray.wait_eof();
    drop(tray);
    exit.ended(HelperEnd::Exited);
    for scrollback in [500, 600] {
        let mut s = live(true);
        s.scrollback = scrollback;
        settings.send(s).expect("the router takes it");
    }
    h.quiet("an unrelated change is not the file turning it on");
}

#[test]
fn a_toggle_with_no_window_open_waits_for_the_next_window() {
    let (h, settings) = HelperServer::start_live();
    let (mut w, _) = attach(&h.server);
    let exit = h.launched("first");
    let mut tray = attach_with(&h.server, AttachTo::Tray);
    tray.wait_overview(|_| true);
    tray.send(&ClientMsg::Detach);
    tray.wait_eof();
    drop(tray);
    exit.ended(HelperEnd::Exited);
    // The workspace stays; no window shows it.
    w.send(&ClientMsg::Detach);
    w.wait_eof();
    settings.send(live(false)).expect("the router takes it");
    settings.send(live(true)).expect("the router takes it");
    h.quiet("no window is open");
    let (_w2, _) = attach(&h.server);
    let _now = h.launched("the next window starts it");
}
