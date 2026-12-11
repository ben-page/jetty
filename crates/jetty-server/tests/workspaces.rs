//! Workspaces end to end: the list of every workspace sent to every client,
//! renaming, switching a window's workspace (a detached one, one shown in
//! another window, a new one), and moving tabs and terminals between
//! workspaces with delivery by window mode, including single window mode
//! (nothing opens a second window, the tray's opens go to the window used
//! most recently).

#![allow(clippy::expect_used)]
mod common;

use std::time::Duration;

use common::{
    TestClient, TestServer, active_terms, attach, attach_with, canonical_tempdir, flush, leaves,
    round_trip, set_mode,
};
use jetty_protocol::{
    AttachTo, ClientMsg, OverviewView, ServerMsg, SplitDir, TabId, TerminalId, WindowModeView,
    WorkspaceId, WorkspaceSummary, WorkspaceTarget, WorkspaceView,
};

const QUIET: Duration = Duration::from_millis(300);

/// The workspace client `c` shows.
fn shown_id(c: &TestClient) -> WorkspaceId {
    c.workspace.as_ref().expect("a workspace view").id
}

/// Client `c`'s latest list entry for workspace `id`.
fn entry(c: &TestClient, id: WorkspaceId) -> Option<WorkspaceSummary> {
    c.workspaces
        .as_ref()
        .and_then(|l| l.iter().find(|s| s.id == id).cloned())
}

/// Waits until `c`'s list holds an entry for `id` satisfying `cond`.
fn wait_entry(c: &mut TestClient, id: WorkspaceId, cond: impl Fn(&WorkspaceSummary) -> bool) {
    c.wait_until("workspace list entry", |c| {
        entry(c, id).as_ref().is_some_and(&cond)
    });
}

fn switch(c: &TestClient, to: AttachTo) {
    c.send(&ClientMsg::SwitchWorkspace { to, launch: None });
}

/// A workspace no window shows: a client attaches and detaches.
fn detached_workspace(server: &TestServer) -> (WorkspaceId, u64) {
    let (mut gone, t) = attach(server);
    let id = shown_id(&gone);
    gone.send(&ClientMsg::Detach);
    gone.wait_eof();
    (id, t)
}

/// A client whose workspace has two tabs, and that view.
fn attach_with_two_tabs(server: &TestServer) -> (TestClient, WorkspaceView) {
    let (mut c, _) = attach(server);
    c.send(&ClientMsg::NewTab { cwd_from: None });
    let view = c.wait_workspace(|w| w.tabs.len() == 2);
    (c, view)
}

/// Waits until terminal `t`, which `c` owns, has run an `echo` sent after
/// everything `c` sent before: the router handles a window's messages in
/// order, so those were handled.
fn sync(c: &mut TestClient, t: u64, tag: &str) {
    c.type_str(t, &format!("echo {tag}-$((40+2))\n"));
    c.wait_screen(t, &format!("{tag}-42"));
}

#[test]
fn workspace_list_reaches_every_client() {
    let server = TestServer::start();
    let (mut a, _) = attach(&server);
    let (mut b, _) = attach(&server);
    let ids = [shown_id(&a), shown_id(&b)];
    for c in [&mut a, &mut b] {
        c.wait_until("both workspaces listed", |c| {
            c.workspaces.as_ref().is_some_and(|l| l.len() == 2)
        });
        let list = c.workspaces.clone().expect("list");
        assert_eq!(list.iter().map(|s| s.id).collect::<Vec<_>>(), ids);
        assert!(list.iter().all(|s| s.shown), "{list:?}");
        assert!(list.iter().all(|s| s.tabs == 1), "{list:?}");
    }
}

#[test]
fn rename_workspace_updates_view_and_list() {
    let server = TestServer::start();
    let (mut a, _) = attach(&server);
    let id = shown_id(&a);
    a.send(&ClientMsg::RenameWorkspace {
        workspace: id,
        name: "build".into(),
    });
    a.wait_workspace(|w| w.name == "build");
    wait_entry(&mut a, id, |s| s.name == "build");
}

#[test]
fn switch_to_a_detached_workspace() {
    let server = TestServer::start();
    let (mut a, _) = attach(&server);
    let old = shown_id(&a);
    let (target, t) = detached_workspace(&server);

    switch(&a, AttachTo::Workspace(target));
    let view = a.wait_workspace(|w| w.id == target);
    assert_eq!(active_terms(&view), vec![t]);
    wait_entry(&mut a, old, |s| !s.shown);
    wait_entry(&mut a, target, |s| s.shown);
    // The window now owns the detached workspace's terminal.
    sync(&mut a, t, "switched");
}

#[test]
fn switch_to_a_workspace_shown_elsewhere_swaps() {
    let server = TestServer::start();
    let (mut a, a_term) = attach(&server);
    let (mut b, b_term) = attach(&server);
    let (a_id, b_id) = (shown_id(&a), shown_id(&b));

    switch(&a, AttachTo::Workspace(b_id));
    let a_view = a.wait_workspace(|w| w.id == b_id);
    let b_view = b.wait_workspace(|w| w.id == a_id);
    assert_eq!(active_terms(&a_view), vec![b_term]);
    assert_eq!(active_terms(&b_view), vec![a_term]);
    wait_entry(&mut a, a_id, |s| s.shown);
    wait_entry(&mut a, b_id, |s| s.shown);

    // `a` gave its terminal away: its input there is refused.
    a.type_str(a_term, "echo source-$((40+2))\n");
    sync(&mut a, b_term, "kept");
    // Sent after that, so the shell would have printed the source's line first.
    sync(&mut b, a_term, "claimer");
    assert!(
        !b.screen_text(a_term).contains("source-42"),
        "the source typed into a terminal it no longer shows"
    );
}

#[test]
fn switch_to_a_workspace_that_closed_is_ignored() {
    let server = TestServer::start();
    let (mut a, a_term) = attach(&server);
    let (mut b, _) = attach(&server);
    let (a_id, b_id) = (shown_id(&a), shown_id(&b));
    let b_tab = b.workspace.as_ref().expect("b's view").tabs[0].id;
    b.send(&ClientMsg::CloseTab { tab: b_tab });
    b.wait_until("WindowClosed", |c| c.window_closed);
    a.wait_until("b's workspace gone from the list", |c| {
        c.workspaces.as_ref().is_some_and(|l| l.len() == 1)
    });

    switch(&a, AttachTo::Workspace(b_id));
    switch(&a, AttachTo::Default);
    sync(&mut a, a_term, "after");
    a.drain_quiet(QUIET);
    assert_eq!(shown_id(&a), a_id, "no view change");
    assert!(!a.eof && !a.window_closed);
}

#[test]
fn switch_to_new_workspace_starts_one_tab() {
    let server = TestServer::start();
    let (mut a, a_term) = attach(&server);
    let old = shown_id(&a);
    let (_d, dir) = canonical_tempdir();
    let name = dir.rsplit('/').next().expect("folder name").to_owned();
    a.type_str(a_term, &format!("cd {dir}\n"));
    a.wait_workspace(|w| w.tabs[0].title == name);

    switch(
        &a,
        AttachTo::NewWorkspace {
            cwd_from: Some(TerminalId::from(a_term)),
            name: None,
        },
    );
    let view = a.wait_workspace(|w| w.id != old && !w.tabs.is_empty());
    assert_eq!(view.tabs.len(), 1);
    wait_entry(&mut a, old, |s| !s.shown);
    wait_entry(&mut a, view.id, |s| s.shown && s.tabs == 1);
    // It starts in the folder of the terminal it was asked for.
    let t = active_terms(&view)[0];
    a.type_str(t, "pwd\n");
    a.wait_screen(t, &dir);
}

/// A new workspace asked for with a name has it, trimmed, from its first
/// view; a blank name leaves it the generated one.
#[test]
fn switch_to_a_named_new_workspace() {
    let server = TestServer::start();
    let (mut a, _) = attach(&server);
    let old = shown_id(&a);
    switch(
        &a,
        AttachTo::NewWorkspace {
            cwd_from: None,
            name: Some("  release prep ".into()),
        },
    );
    let view = a.wait_workspace(|w| w.id != old);
    assert_eq!(view.name, "release prep");
    wait_entry(&mut a, view.id, |s| s.name == "release prep" && s.shown);

    let named = view.id;
    switch(
        &a,
        AttachTo::NewWorkspace {
            cwd_from: None,
            name: Some("   ".into()),
        },
    );
    let view = a.wait_workspace(|w| w.id != named);
    assert!(
        !view.name.trim().is_empty() && view.name != "release prep",
        "a generated name: {:?}",
        view.name
    );
}

/// A new window asked for with a name (New Workspace in window mode) shows a
/// workspace of that name.
#[test]
fn attach_to_a_named_new_workspace() {
    let server = TestServer::start();
    let mut c = attach_with(
        &server,
        AttachTo::NewWorkspace {
            cwd_from: None,
            name: Some("docs".into()),
        },
    );
    let view = c.wait_workspace(|w| !w.tabs.is_empty());
    assert_eq!(view.name, "docs");
}

#[test]
fn move_tab_to_a_workspace_shown_in_another_window() {
    let server = TestServer::start();
    let (mut a, view) = attach_with_two_tabs(&server);
    let (mut b, _) = attach(&server);
    let b_view = b.workspace.clone().expect("b's view");
    let tab = view.tabs[1].id;

    a.send(&ClientMsg::MoveTabToWorkspace {
        tab,
        to: WorkspaceTarget::Existing(b_view.id),
    });
    let b_after = b.wait_workspace(|w| w.tabs.len() == 2);
    assert_eq!(b_after.tabs[1].id, tab);
    a.wait_workspace(|w| w.tabs.len() == 1);
    a.wait_until("notice", |c| !c.notices.is_empty());
    assert_eq!(
        a.notices,
        vec![format!("Moved to {}, open in another window.", b_view.name)]
    );
    assert!(a.opened.is_empty(), "no OpenWindow: {:?}", a.opened);
}

#[test]
fn move_tab_to_new_workspace_in_window_mode_opens_a_window() {
    let server = TestServer::start();
    let (mut a, view) = attach_with_two_tabs(&server);
    let tab = view.tabs[1].id;
    set_mode(&a, WindowModeView::Window);

    a.send(&ClientMsg::MoveTabToWorkspace {
        tab,
        to: WorkspaceTarget::New,
    });
    a.wait_until("OpenWindow", |c| !c.opened.is_empty());
    assert_eq!(a.opened.len(), 1);
    let new = WorkspaceId::from(a.opened[0]);
    assert_ne!(new, view.id);
    // The list naming the new workspace was sent before `OpenWindow`.
    let listed = entry(&a, new).expect("the new workspace is listed");
    assert!(!listed.shown);
    assert_eq!(listed.tabs, 1);
    a.wait_workspace(|w| w.tabs.len() == 1);
}

#[test]
fn move_tab_in_switcher_mode_leaves_the_destination_detached() {
    let server = TestServer::start();
    let (mut a, view) = attach_with_two_tabs(&server);
    let kept = leaves(&view.tabs[0])[0];
    let tab = view.tabs[1].id;
    set_mode(&a, WindowModeView::Switcher);

    a.send(&ClientMsg::MoveTabToWorkspace {
        tab,
        to: WorkspaceTarget::New,
    });
    a.wait_workspace(|w| w.tabs.len() == 1);
    a.wait_until("a second, detached workspace", |c| {
        c.workspaces
            .as_ref()
            .is_some_and(|l| l.len() == 2 && l.iter().any(|s| !s.shown && s.tabs == 1))
    });
    sync(&mut a, kept, "stayed");
    a.drain_quiet(QUIET);
    assert!(a.opened.is_empty(), "no OpenWindow: {:?}", a.opened);
    assert_eq!(shown_id(&a), view.id, "no switch");
    assert!(a.notices.is_empty(), "{:?}", a.notices);
}

#[test]
fn move_pane_out_of_a_split() {
    let server = TestServer::start();
    let (mut a, first) = attach(&server);
    let (target, _) = detached_workspace(&server);
    set_mode(&a, WindowModeView::Switcher);
    a.send(&ClientMsg::Split {
        term: TerminalId::from(first),
        dir: SplitDir::Right,
    });
    let split = a.wait_workspace(|w| leaves(&w.tabs[0]).len() == 2);
    let moved = leaves(&split.tabs[0])
        .into_iter()
        .find(|t| *t != first)
        .expect("the new pane");
    // A shell variable proves the same shell runs after the move.
    a.type_str(moved, "PANE=pane-$((40+2))\n");
    sync(&mut a, moved, "set");

    a.send(&ClientMsg::MoveTerminalToWorkspace {
        term: TerminalId::from(moved),
        to: WorkspaceTarget::Existing(target),
    });
    let after = a.wait_workspace(|w| leaves(&w.tabs[0]) == [first]);
    assert_eq!(after.tabs.len(), 1);
    wait_entry(&mut a, target, |s| !s.shown && s.tabs == 2);

    switch(&a, AttachTo::Workspace(target));
    let there = a.wait_workspace(|w| w.id == target);
    assert_eq!(
        active_terms(&there),
        vec![moved],
        "the moved pane is active"
    );
    a.type_str(moved, "echo \"$PANE\"\n");
    a.wait_screen(moved, "\npane-42");
}

#[test]
fn move_tab_and_terminal_of_another_window_by_id() {
    let server = TestServer::start();
    let (mut a, a_view) = attach_with_two_tabs(&server);
    let (mut b, _) = attach_with_two_tabs(&server);
    b.send(&ClientMsg::NewTab { cwd_from: None });
    let b_view = b.wait_workspace(|w| w.tabs.len() == 3);

    // A tab of b's workspace into a's (the Overview resolves it by id): a
    // shows it.
    let b_tab: TabId = b_view.tabs[1].id;
    a.send(&ClientMsg::MoveTabToWorkspace {
        tab: b_tab,
        to: WorkspaceTarget::Existing(a_view.id),
    });
    let a_after = a.wait_workspace(|w| w.tabs.len() == 3);
    assert_eq!(a_after.tabs[2].id, b_tab);
    b.wait_workspace(|w| w.tabs.len() == 2);

    // A terminal of b's workspace into a new one: the requester, in window
    // mode, is told to open a window for it.
    a.send(&ClientMsg::MoveTerminalToWorkspace {
        term: TerminalId::from(leaves(&b_view.tabs[2])[0]),
        to: WorkspaceTarget::New,
    });
    a.wait_until("OpenWindow", |c| !c.opened.is_empty());
    b.wait_workspace(|w| w.tabs.len() == 1);
    assert!(a.notices.is_empty(), "{:?}", a.notices);
    assert!(b.opened.is_empty(), "the source is not told");
}

/// `c` ends workspace `id`.
fn end(c: &TestClient, id: WorkspaceId) {
    c.send(&ClientMsg::EndWorkspace { workspace: id });
}

/// Waits until `c`'s list no longer holds workspace `id`.
fn wait_gone(c: &mut TestClient, id: WorkspaceId) {
    c.wait_until("workspace gone from the list", |c| {
        c.workspaces
            .as_ref()
            .is_some_and(|l| l.iter().all(|s| s.id != id))
    });
}

#[test]
fn end_workspace_shown_elsewhere_closes_that_window() {
    let server = TestServer::start();
    let (mut a, _) = attach(&server);
    let (mut b, _) = attach_with_two_tabs(&server);
    let (a_ws, b_ws) = (shown_id(&a), shown_id(&b));
    wait_entry(&mut a, b_ws, |s| s.tabs == 2);
    let before = a.workspace.clone();
    end(&a, b_ws);
    b.wait_eof();
    assert!(b.window_closed);
    wait_gone(&mut a, b_ws);
    a.wait_until("both sessions recorded", |c| {
        c.closed.as_ref().is_some_and(|s| s.len() == 2)
    });
    assert!(!a.window_closed && !a.eof);
    assert_eq!(a.workspace, before, "A's view is unchanged");
    assert_eq!(shown_id(&a), a_ws);
}

#[test]
fn end_detached_workspace_closes_no_window() {
    let server = TestServer::start();
    let (mut a, _) = attach(&server);
    let (d, _) = detached_workspace(&server);
    wait_entry(&mut a, d, |s| !s.shown);
    end(&a, d);
    wait_gone(&mut a, d);
    a.wait_until("its session recorded", |c| {
        c.closed.as_ref().is_some_and(|s| s.len() == 1)
    });
    a.drain_quiet(QUIET);
    assert!(!a.window_closed && !a.eof);
}

#[test]
fn end_workspace_in_switcher_mode_keeps_the_window() {
    let server = TestServer::start();
    let (mut a, _) = attach(&server);
    let own = shown_id(&a);
    let (d, _) = detached_workspace(&server);
    set_mode(&a, WindowModeView::Switcher);
    wait_entry(&mut a, d, |s| !s.shown);
    end(&a, own);
    a.wait_workspace(|w| w.id == d);
    wait_gone(&mut a, own);
    a.drain_quiet(QUIET);
    assert!(!a.window_closed && !a.eof);
    assert_eq!(shown_id(&a), d);
}

#[test]
fn end_workspace_in_switcher_mode_without_another_closes_the_window() {
    let server = TestServer::start();
    let (mut a, _) = attach(&server);
    let own = shown_id(&a);
    let mut keep = attach(&server).0;
    set_mode(&a, WindowModeView::Switcher);
    end(&a, own);
    a.wait_eof();
    assert!(a.window_closed);
    wait_gone(&mut keep, own);
}

#[test]
fn end_own_workspace_in_window_mode_closes_the_window() {
    let server = TestServer::start();
    let (mut a, _) = attach(&server);
    let (mut b, _) = attach(&server);
    let own = shown_id(&a);
    set_mode(&a, WindowModeView::Window);
    end(&a, own);
    a.wait_eof();
    assert!(a.window_closed);
    wait_gone(&mut b, own);
}

#[test]
fn end_unknown_workspace_does_nothing() {
    let server = TestServer::start();
    let (mut a, t) = attach(&server);
    end(&a, WorkspaceId::from(9999));
    sync(&mut a, t, "alive");
    assert!(!a.window_closed && !a.eof);
}

#[test]
fn end_workspace_records_last_folders() {
    let (_d, dir) = canonical_tempdir();
    let server = TestServer::start();
    let (mut a, t) = attach(&server);
    let (mut b, _) = attach(&server);
    // `/bin/sh` without integration reports no folder: only `/proc` sees it.
    a.type_str(t, &format!("cd '{dir}'; echo CD-$((1+1))\n"));
    a.wait_screen(t, "CD-2");
    end(&b, shown_id(&a));
    b.wait_until("the folder recorded", |c| {
        c.closed
            .as_ref()
            .is_some_and(|s| s.iter().any(|r| r.cwd.as_deref() == Some(dir.as_str())))
    });
}

// Single window mode (ADR-0031): nothing opens a second window; a delivery
// that would open one switches the window used instead, and a move picked
// from a menu leaves the window where it is, as in switcher mode.

/// A workspace no window shows, with two tabs (the second active), and the
/// first tab's terminal.
fn detached_with_two_tabs(server: &TestServer) -> (WorkspaceId, u64) {
    let (mut gone, t) = attach(server);
    gone.send(&ClientMsg::NewTab { cwd_from: None });
    let view = gone.wait_workspace(|w| w.tabs.len() == 2 && w.active_tab == 1);
    gone.send(&ClientMsg::Detach);
    gone.wait_eof();
    (view.id, t)
}

/// Whether the Overview shows workspace `id` detached.
fn is_detached(v: &OverviewView, id: WorkspaceId) -> bool {
    v.workspaces
        .iter()
        .any(|w| w.id == id && w.window.is_none())
}

#[test]
fn single_mode_new_workspace_switches_this_window() {
    let server = TestServer::start();
    let (mut a, _) = attach(&server);
    let old = shown_id(&a);
    set_mode(&a, WindowModeView::Single);

    switch(
        &a,
        AttachTo::NewWorkspace {
            cwd_from: None,
            name: None,
        },
    );
    let view = a.wait_workspace(|w| w.id != old && !w.tabs.is_empty());
    assert_eq!(view.tabs.len(), 1);
    wait_entry(&mut a, old, |s| !s.shown);
    flush(&mut a);
    assert!(a.opened.is_empty(), "no OpenWindow: {:?}", a.opened);
}

#[test]
fn single_mode_menu_move_tab_to_new_workspace_stays_here() {
    let server = TestServer::start();
    let (mut a, view) = attach_with_two_tabs(&server);
    let kept = leaves(&view.tabs[0])[0];
    let tab = view.tabs[1].id;
    set_mode(&a, WindowModeView::Single);

    a.send(&ClientMsg::MoveTabToWorkspace {
        tab,
        to: WorkspaceTarget::New,
    });
    // As in switcher mode: a move picked from a menu leaves the window
    // where it is and the new workspace detached.
    a.wait_workspace(|w| w.tabs.len() == 1);
    a.wait_until("a second, detached workspace", |c| {
        c.workspaces
            .as_ref()
            .is_some_and(|l| l.len() == 2 && l.iter().any(|s| !s.shown && s.tabs == 1))
    });
    sync(&mut a, kept, "stayed");
    a.drain_quiet(QUIET);
    assert!(a.opened.is_empty(), "no OpenWindow: {:?}", a.opened);
    assert_eq!(shown_id(&a), view.id, "no switch");
    assert!(a.notices.is_empty(), "{:?}", a.notices);
}

#[test]
fn single_mode_menu_move_pane_to_new_workspace_stays_here() {
    let server = TestServer::start();
    let (mut a, first) = attach(&server);
    let ws = shown_id(&a);
    set_mode(&a, WindowModeView::Single);
    a.send(&ClientMsg::Split {
        term: TerminalId::from(first),
        dir: SplitDir::Right,
    });
    let split = a.wait_workspace(|w| leaves(&w.tabs[0]).len() == 2);
    let moved = leaves(&split.tabs[0])
        .into_iter()
        .find(|t| *t != first)
        .expect("the new pane");

    a.send(&ClientMsg::MoveTerminalToWorkspace {
        term: TerminalId::from(moved),
        to: WorkspaceTarget::New,
    });
    a.wait_workspace(|w| leaves(&w.tabs[0]) == [first]);
    a.wait_until("a second, detached workspace", |c| {
        c.workspaces
            .as_ref()
            .is_some_and(|l| l.len() == 2 && l.iter().any(|s| !s.shown && s.tabs == 1))
    });
    sync(&mut a, first, "stayed");
    a.drain_quiet(QUIET);
    assert!(a.opened.is_empty(), "no OpenWindow: {:?}", a.opened);
    assert_eq!(shown_id(&a), ws, "no switch");
}

#[test]
fn single_mode_reveal_of_a_detached_terminal_switches_here() {
    let server = TestServer::start();
    // Before the detached one: a plain attach takes a detached workspace.
    let (mut a, _) = attach(&server);
    let (d, td) = detached_with_two_tabs(&server);
    set_mode(&a, WindowModeView::Single);

    a.send(&ClientMsg::Reveal {
        term: TerminalId::from(td),
        activation_token: None,
    });
    // Switched here, with the revealed terminal's tab (the first) active.
    let view = a.wait_workspace(|w| w.id == d);
    assert_eq!(view.active_tab, 0);
    assert_eq!(active_terms(&view), [td]);
    flush(&mut a);
    assert!(a.opened.is_empty(), "no OpenWindow: {:?}", a.opened);
    // It owns the terminal now.
    sync(&mut a, td, "revealed");
}

#[test]
fn single_mode_tray_open_goes_to_the_last_focused_window() {
    let server = TestServer::start();
    // Before the detached one: a plain attach takes a detached workspace.
    let (mut a, _) = attach(&server);
    let (mut b, _) = attach(&server);
    let (a_ws, b_ws) = (shown_id(&a), shown_id(&b));
    let (d, td) = detached_with_two_tabs(&server);
    for c in [&a, &b] {
        set_mode(c, WindowModeView::Single);
    }
    // b gained focus last.
    a.send(&ClientMsg::WindowFocused { focused: true });
    flush(&mut a);
    a.send(&ClientMsg::WindowFocused { focused: false });
    b.send(&ClientMsg::WindowFocused { focused: true });
    flush(&mut b);
    let mut tray = attach_with(&server, AttachTo::Tray);
    tray.wait_overview(|v| is_detached(v, d));

    tray.send(&ClientMsg::Reveal {
        term: TerminalId::from(td),
        activation_token: Some("tok".into()),
    });
    // b shows it (the revealed tab active), then is raised with the token.
    b.wait_for("Raise", |_, m| matches!(m, ServerMsg::Raise { .. }));
    let view = b.workspace.clone().expect("b's view");
    assert_eq!(view.id, d, "the view came before the Raise");
    assert_eq!(active_terms(&view), [td]);
    assert_eq!(b.raises, [Some("tok".to_owned())]);
    wait_entry(&mut b, b_ws, |s| !s.shown);

    round_trip(&mut tray);
    flush(&mut a);
    flush(&mut b);
    assert!(tray.opened.is_empty(), "no OpenWindow: {:?}", tray.opened);
    assert!(a.opened.is_empty() && b.opened.is_empty());
    assert!(a.raises.is_empty(), "a is not raised");
    assert_eq!(shown_id(&a), a_ws, "a stays where it is");
}

#[test]
fn single_mode_tray_reopen_goes_to_the_last_focused_window() {
    let server = TestServer::start();
    let (mut a, a_view) = attach_with_two_tabs(&server);
    let (mut b, _) = attach(&server);
    let b_ws = shown_id(&b);
    for c in [&a, &b] {
        set_mode(c, WindowModeView::Single);
    }
    // A closed session to reopen.
    a.send(&ClientMsg::CloseTab {
        tab: a_view.tabs[1].id,
    });
    a.wait_workspace(|w| w.tabs.len() == 1);
    // b gained focus last.
    a.send(&ClientMsg::WindowFocused { focused: true });
    flush(&mut a);
    a.send(&ClientMsg::WindowFocused { focused: false });
    b.send(&ClientMsg::WindowFocused { focused: true });
    flush(&mut b);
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
    // b shows the reopened session's new workspace, then is raised (the
    // request carried no token).
    b.wait_for("Raise", |_, m| matches!(m, ServerMsg::Raise { .. }));
    let view = b.workspace.clone().expect("b's view");
    assert!(view.id != b_ws && view.id != a_view.id, "a new workspace");
    assert_eq!(view.tabs.len(), 1);
    assert_eq!(b.raises, [None]);
    wait_entry(&mut b, b_ws, |s| !s.shown);

    round_trip(&mut tray);
    flush(&mut a);
    flush(&mut b);
    assert!(tray.opened.is_empty(), "no OpenWindow: {:?}", tray.opened);
    assert!(a.opened.is_empty() && b.opened.is_empty());
    assert!(a.raises.is_empty(), "a is not raised");
    assert_eq!(shown_id(&a), a_view.id, "a stays where it is");
}

#[test]
fn single_mode_tray_open_can_go_to_an_empty_window() {
    let server = TestServer::start();
    let (d, td) = detached_with_two_tabs(&server);
    let mut e = attach_with(&server, AttachTo::Overview);
    set_mode(&e, WindowModeView::Single);
    e.send(&ClientMsg::WindowFocused { focused: true });
    round_trip(&mut e);
    let mut tray = attach_with(&server, AttachTo::Tray);
    tray.wait_overview(|v| is_detached(v, d));

    tray.send(&ClientMsg::Reveal {
        term: TerminalId::from(td),
        activation_token: Some("tok".into()),
    });
    // The empty window shows it in place, then is raised.
    e.wait_for("Raise", |_, m| matches!(m, ServerMsg::Raise { .. }));
    let view = e.workspace.clone().expect("e's view");
    assert_eq!(view.id, d, "the view came before the Raise");
    assert_eq!(active_terms(&view), [td]);
    assert_eq!(e.raises, [Some("tok".to_owned())]);
    round_trip(&mut tray);
    assert!(tray.opened.is_empty(), "no OpenWindow: {:?}", tray.opened);
}

#[test]
fn single_mode_tray_open_without_a_window_opens_one() {
    let server = TestServer::start();
    // A single-mode window came and went: with no window connected, the
    // tray opens one.
    let (mut a, _) = attach(&server);
    set_mode(&a, WindowModeView::Single);
    let (d, td) = detached_with_two_tabs(&server);
    a.send(&ClientMsg::Detach);
    a.wait_eof();
    let mut tray = attach_with(&server, AttachTo::Tray);
    tray.wait_overview(|v| is_detached(v, d));

    tray.send(&ClientMsg::Reveal {
        term: TerminalId::from(td),
        activation_token: Some("tok".into()),
    });
    tray.wait_until("OpenWindow", |c| !c.opened.is_empty());
    assert_eq!(tray.opened, [d.0]);
}

#[test]
fn end_workspace_in_single_mode_keeps_the_window() {
    let server = TestServer::start();
    let (mut a, _) = attach(&server);
    let own = shown_id(&a);
    let (d, _) = detached_workspace(&server);
    set_mode(&a, WindowModeView::Single);
    wait_entry(&mut a, d, |s| !s.shown);
    end(&a, own);
    a.wait_workspace(|w| w.id == d);
    wait_gone(&mut a, own);
    flush(&mut a);
    assert!(!a.window_closed && !a.eof);
    assert_eq!(shown_id(&a), d);
}
