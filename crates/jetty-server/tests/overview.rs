//! The Overview end to end: windows subscribe to it, connections without a
//! workspace (an empty window, the tray) always get it, who is looking at a
//! terminal follows window focus and the active tab, views are coalesced for
//! a slow reader, and workspace-less connections neither keep the server
//! alive nor act on a workspace beyond what the Overview offers.
//!
//! What the Overview offers: previewing and typing into any terminal,
//! revealing one (raising the window that shows it), attention, row actions
//! by id, an empty window choosing a workspace, and the tray receiving every
//! program notification.

#![allow(clippy::expect_used)]
mod common;

use std::time::Duration;

use common::{LIVENESS, TestClient, TestServer, active_terms, attach, attach_with, leaves};
use jetty_platform::set_read_timeout;
use jetty_protocol::{
    AttachTo, AttentionView, ClientMsg, ClientPrefs, FrameReader, LaunchSpec, NotifySourceView,
    OverviewRequest, OverviewTerminal, OverviewView, PROTO_VERSION, ServerMsg, StatusView,
    TerminalId, WindowModeView, WorkspaceId, write_msg,
};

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

fn set_mode(c: &TestClient, mode: WindowModeView) {
    let mut p = ClientPrefs::default();
    p.window_mode = mode;
    c.send(&ClientMsg::SetPrefs(p));
}

fn preview(c: &TestClient, t: Option<u64>) {
    c.send(&ClientMsg::Preview {
        term: t.map(TerminalId::from),
    });
}

/// Sends `SubscribeOverview { on: true }` and waits for the fresh view: every
/// message `c` sent before has been handled.
fn round_trip(c: &mut TestClient) {
    let before = c.overviews;
    c.send(&ClientMsg::SubscribeOverview { on: true });
    c.wait_until("a fresh Overview", |c| c.overviews > before);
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
    // Watched through the tray: a window's own subscription means its
    // Overview is open, which hides its panes.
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
fn an_open_overview_hides_its_windows_panes_from_looking() {
    let server = TestServer::start();
    // `tb`'s window stays open (unfocused) for the whole test.
    let (_b, tb) = attach(&server);
    let (a, ta) = attach(&server);
    let mut tray = attach_with(&server, AttachTo::Tray);
    a.send(&ClientMsg::WindowFocused { focused: true });
    tray.wait_overview(|v| looking(v) == [ta]);

    // The overlay opens: it covers the panes and previews nothing yet.
    a.send(&ClientMsg::SubscribeOverview { on: true });
    tray.wait_overview(|v| looking(v).is_empty());
    // Only its preview is looked at: another window's terminal, or its own.
    preview(&a, Some(tb));
    tray.wait_overview(|v| looking(v) == [tb]);
    preview(&a, Some(ta));
    tray.wait_overview(|v| looking(v) == [ta]);
    preview(&a, None);
    tray.wait_overview(|v| looking(v).is_empty());
    // Closed: its active tab is in view again.
    a.send(&ClientMsg::SubscribeOverview { on: false });
    tray.wait_overview(|v| looking(v) == [ta]);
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

    // The tray: it never previews, types, resizes or takes row actions.
    b.wait_until("first update", |c| c.size_of(tb).is_some());
    let size = b.size_of(tb);
    let tab = b.workspace.as_ref().expect("view").tabs[0].clone();
    let mut tray = attach_with(&server, AttachTo::Tray);
    let term = TerminalId::from(tb);
    tray.send(&ClientMsg::Preview { term: Some(term) });
    intrude(&tray, "tray");
    tray.send(&ClientMsg::Resize {
        term,
        cols: 100,
        rows: 40,
    });
    tray.send(&ClientMsg::RenameTab {
        tab: tab.id,
        title: Some("tray-renamed".into()),
    });
    tray.send(&ClientMsg::CloseTerminal { term });
    // Handled in order: the fresh view proves the tray is still connected.
    round_trip(&mut tray);
    assert!(!tray.eof, "the tray was dropped");
    assert_eq!(tray.size_of(tb), None, "the tray got the terminal's screen");

    // Sent after all of that, so an intruder's line would print first.
    sync(&mut b, tb, "owner");
    let ws = b.workspace.as_ref().expect("view");
    assert_eq!(ws.tabs[0].id, tab.id, "the tray closed the tab");
    assert_eq!(ws.tabs[0].title, tab.title, "the tray renamed the tab");
    assert_eq!(b.size_of(tb), size, "the tray resized the terminal");
    let screen = b.screen_text(tb);
    for tag in ["window", "stopped", "observer", "tray"] {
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

#[test]
fn preview_never_resizes() {
    let server = TestServer::start();
    let (mut b, tb) = attach(&server);
    b.wait_until("first update", |c| c.size_of(tb).is_some());
    let size = b.size_of(tb);
    let (mut a, _) = attach(&server);
    a.send(&ClientMsg::SubscribeOverview { on: true });
    preview(&a, Some(tb));
    a.wait_until("the preview's first update", |c| c.size_of(tb).is_some());
    let term = TerminalId::from(tb);
    a.send(&ClientMsg::Resize {
        term,
        cols: 100,
        rows: 40,
    });
    a.send(&ClientMsg::Scroll { term, delta: 5 });
    // Typing reaches the preview; once it echoes, the resize was handled.
    sync(&mut a, tb, "after-resize");
    b.wait_screen(tb, "after-resize-42");
    assert_eq!(b.size_of(tb), size, "the holder's terminal was resized");
    assert_eq!(a.size_of(tb), size, "the preview's terminal was resized");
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

    // A new workspace.
    e2.send(&ClientMsg::SwitchWorkspace {
        to: AttachTo::NewWorkspace { cwd_from: None },
        launch: None,
    });
    let ws = e2.wait_workspace(|w| w.tabs.len() == 1);
    assert!(ws.id != d && ws.id != ws_of(&a));
}

#[test]
fn empty_window_new_workspace_runs_the_launch_in_place() {
    let server = TestServer::start();
    let (a, _) = attach(&server);
    let mut e = attach_with(&server, AttachTo::Overview);
    round_trip(&mut e);
    let mut spec = LaunchSpec::default();
    spec.profile = "Echo".into();
    spec.command = vec![
        "sh".into(),
        "-c".into(),
        "echo profile-$((40+2)); exec sh".into(),
    ];
    spec.shell_integration = false;
    e.send(&ClientMsg::SwitchWorkspace {
        to: AttachTo::NewWorkspace { cwd_from: None },
        launch: Some(spec),
    });
    // In place: this connection gets the workspace view, no window opens.
    let ws = e.wait_workspace(|w| w.tabs.len() == 1);
    assert!(ws.id != ws_of(&a), "a new workspace");
    let t = leaves(&ws.tabs[0])[0];
    e.wait_screen(t, "profile-42");
    assert!(e.opened.is_empty() && !e.eof, "a window was opened instead");
    // It is a window now: it types into its own terminal.
    sync(&mut e, t, "attached");
}

#[test]
fn an_empty_window_previewing_a_detached_terminal_promotes_to_its_workspace() {
    let server = TestServer::start();
    let (_a, _) = attach(&server);
    let (d, td) = detached_workspace(&server);
    let mut e = attach_with(&server, AttachTo::Overview);
    e.wait_overview(|v| is_detached(v, d));
    preview(&e, Some(td));
    e.wait_until("the preview's first update", |c| c.size_of(td).is_some());
    e.type_str(td, "echo before-$((40+2))\r");
    e.wait_screen(td, "before-42");

    e.send(&ClientMsg::SwitchWorkspace {
        to: AttachTo::Workspace(d),
        launch: None,
    });
    let ws = e.wait_workspace(|w| w.id == d);
    assert_eq!(leaves(&ws.tabs[0]), [td]);
    // Still streaming, now as the window's own terminal: later output
    // appears, again and again (no frozen screen).
    for n in 1..=3 {
        e.type_str(td, &format!("echo after{n}-$((40+2))\r"));
        e.wait_screen(td, &format!("after{n}-42"));
    }
    // The window owns it now: its resize applies (a preview's never does).
    e.send(&ClientMsg::Resize {
        term: TerminalId::from(td),
        cols: 91,
        rows: 27,
    });
    e.wait_until("the window's resize", |c| c.size_of(td) == Some((91, 27)));
    e.type_str(td, "echo resized-$((40+2))\r");
    e.wait_screen(td, "resized-42");
    // And it takes the damage (its primary): a keystroke sends only the
    // rows it changed, where a preview's update carries every row.
    e.type_str(td, "x");
    e.wait_update(td, |u| u.changed.len() < usize::from(u.rows));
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

/// A launcher that reports each launch on a channel.
struct FakeLauncher(crossbeam_channel::Sender<()>);

impl jetty_server::HelperLauncher for FakeLauncher {
    fn launch(&self) -> std::io::Result<()> {
        let _ = self.0.send(());
        Ok(())
    }
}

fn server_with_helper() -> (TestServer, crossbeam_channel::Receiver<()>) {
    let (tx, rx) = crossbeam_channel::unbounded();
    let server = TestServer::start_with_config(|c| {
        c.helper = Some(std::sync::Arc::new(FakeLauncher(tx)));
    });
    (server, rx)
}

#[test]
fn helper_starts_once_per_server_lifetime() {
    // Proves once-per-lifetime only: the first window starts it, and neither
    // an empty window, the tray nor a second window starts it again. That
    // observers alone never launch is the Helper unit tests' job (a server
    // with only observers has no terminals and exits, so none can be
    // attached first), and so is the empty window promoted by choosing a
    // workspace: it reaches the same `register_client` call.
    let (server, launches) = server_with_helper();
    let (_w1, _) = attach(&server);
    assert!(
        launches.recv_timeout(LIVENESS).is_ok(),
        "the first real window starts it"
    );
    let _empty = attach_with(&server, AttachTo::Overview);
    let _tray = attach_with(&server, AttachTo::Tray);
    let (_w2, _) = attach(&server);
    assert!(
        launches.recv_timeout(QUIET).is_err(),
        "nothing else starts it"
    );
}

#[test]
fn helper_restarts_after_an_unannounced_exit() {
    let (server, launches) = server_with_helper();
    let (_w, _) = attach(&server);
    assert!(launches.recv_timeout(LIVENESS).is_ok());
    let mut tray = attach_with(&server, AttachTo::Tray);
    tray.wait_overview(|_| true);
    tray.disconnect();
    assert!(launches.recv_timeout(LIVENESS).is_ok(), "restarted");
}

#[test]
fn helper_goodbye_is_not_restarted() {
    let (server, launches) = server_with_helper();
    let (_w, _) = attach(&server);
    assert!(launches.recv_timeout(LIVENESS).is_ok());
    let mut tray = attach_with(&server, AttachTo::Tray);
    tray.wait_overview(|_| true);
    tray.send(&ClientMsg::Detach);
    tray.wait_eof();
    drop(tray);
    assert!(launches.recv_timeout(QUIET).is_err(), "said goodbye");
}
