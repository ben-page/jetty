//! The Overview end to end: windows subscribe to it, connections without a
//! workspace (an empty window, the tray) always get it, who is looking at a
//! terminal follows window focus and the active tab, views are coalesced for
//! a slow reader, and workspace-less connections neither keep the server
//! alive nor act on a workspace.

#![allow(clippy::expect_used)]
mod common;

use std::time::Duration;

use common::{LIVENESS, TestServer, active_terms, attach, attach_with};
use jetty_platform::set_read_timeout;
use jetty_protocol::{
    AttachTo, ClientMsg, FrameReader, OverviewView, PROTO_VERSION, ServerMsg, TerminalId, write_msg,
};

const QUIET: Duration = Duration::from_millis(300);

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
    a.send(&ClientMsg::SubscribeOverview { on: true });
    let v = a.wait_overview(|v| v.workspaces.len() == 1);
    assert_eq!(looking(&v), Vec::<u64>::new(), "an unfocused window");

    a.send(&ClientMsg::WindowFocused { focused: true });
    a.wait_overview(|v| looking(v) == [t1]);

    a.send(&ClientMsg::NewTab { cwd_from: None });
    let ws = a.wait_workspace(|w| w.tabs.len() == 2);
    let t2 = active_terms(&ws)[0];
    a.wait_overview(|v| looking(v) == [t2]);

    a.send(&ClientMsg::SelectTab { index: 0 });
    a.wait_overview(|v| looking(v) == [t1]);

    // An empty window, focused, previews nothing: it looks at nothing.
    let mut empty = attach_with(&server, AttachTo::Overview);
    empty.send(&ClientMsg::WindowFocused { focused: true });
    a.send(&ClientMsg::WindowFocused { focused: false });
    a.wait_overview(|v| looking(v).is_empty());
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
