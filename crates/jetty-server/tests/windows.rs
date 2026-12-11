//! Which workspace a window opens (the `Attach` target of the handshake),
//! and moving tabs between windows: "Move Tab to New Window" and a tab
//! dropped outside its window, claimed by another or opened in a new one (in
//! single window mode, left in a new detached workspace instead); "Move to New
//! Window" for one terminal; a launch's
//! handoff to the window used most recently (single window mode).

mod common;

use std::time::Duration;

use common::{
    ClientOptions, TestClient, TestServer, active_terms, attach, attach_with, canonical_tempdir,
    flush, leaves, round_trip, scratch_of, set_mode,
};
use jetty_protocol::{
    AttachTo, ClientMsg, HandoffRequest, SplitDir, TabId, TerminalId, WindowModeView, WorkspaceId,
    WorkspaceView,
};

/// Longer than the server's 300 ms claim window: a drop has resolved by then.
const PAST_CLAIM_WINDOW: Duration = Duration::from_millis(600);

fn tab_ids(view: &WorkspaceView) -> Vec<TabId> {
    view.tabs.iter().map(|t| t.id).collect()
}

/// A client whose workspace has two tabs, and that view.
fn attach_with_two_tabs(server: &TestServer) -> (TestClient, WorkspaceView) {
    let (mut c, _) = attach(server);
    c.send(&ClientMsg::NewTab { cwd_from: None });
    let view = c.wait_workspace(|w| w.tabs.len() == 2);
    (c, view)
}

/// The id of a client's only tab.
fn only_tab(c: &TestClient) -> TabId {
    let tabs = c.workspace.as_ref().map_or_default(tab_ids);
    assert_eq!(tabs.len(), 1, "one tab: {tabs:?}");
    tabs[0]
}

/// Waits until `c` is offered `tab`, and nothing else.
fn wait_offer(c: &mut TestClient, tab: TabId) {
    c.wait_until("TabDropOffered", |c| !c.offers.is_empty());
    assert_eq!(c.offers, vec![tab.0]);
}

#[test]
fn attach_to_a_named_workspace_shows_it() {
    let server = TestServer::start();
    let (mut first, _) = attach(&server);
    let (mut second, _) = attach(&server);
    let first_view = first.workspace.clone().expect("first workspace");
    second.send(&ClientMsg::NewTab { cwd_from: None });
    let second_view = second.wait_workspace(|w| w.tabs.len() == 2);
    assert_ne!(first_view.id, second_view.id);
    // `extra` detaches after `second`, so a default launch would get its
    // workspace, not the second's.
    let (mut extra, _) = attach(&server);
    let extra_id = extra.workspace.as_ref().expect("extra workspace").id;
    second.send(&ClientMsg::Detach);
    second.wait_eof();
    extra.send(&ClientMsg::Detach);
    extra.wait_eof();

    let mut named = server.connect_with(ClientOptions {
        attach: AttachTo::Workspace(second_view.id),
        ..ClientOptions::default()
    });
    let named_view = named.wait_workspace(|w| !w.tabs.is_empty());
    assert_eq!(named_view.id, second_view.id);
    assert_eq!(tab_ids(&named_view), tab_ids(&second_view), "sees its tabs");
    first.drain_quiet(Duration::from_millis(200));
    assert_eq!(first.workspace.as_ref().map(|w| w.id), Some(first_view.id));

    // The second workspace is shown again: a default launch gets extra's.
    let (later, _) = attach(&server);
    assert_eq!(later.workspace.as_ref().map(|w| w.id), Some(extra_id));
}

/// Detaches window `c`, leaving its workspace detached, and returns that workspace.
#[allow(clippy::expect_used)]
fn detach(mut c: TestClient) -> WorkspaceView {
    let view = c.workspace.clone().expect("workspace");
    c.send(&ClientMsg::Detach);
    c.wait_eof();
    view
}

#[test]
fn a_launch_that_reattaches_says_how_many_more_are_detached() {
    let server = TestServer::start();
    let (mut keep, _) = attach(&server);
    // Both attached first, so each gets a workspace of its own.
    let (first, _) = attach(&server);
    let (second, _) = attach(&server);
    let older = detach(first);
    let newest = detach(second);
    // A plain launch reattaches the newest and names the other.
    let (mut a, _) = attach(&server);
    assert_eq!(a.workspace.as_ref().map(|w| w.id), Some(newest.id));
    a.wait_until("the reattach notice", |c| !c.notices.is_empty());
    assert_eq!(
        a.notices,
        [format!("Reattached {} (1 more detached)", newest.name)]
    );
    // The last detached one: reattached with no notice, nothing else waits.
    let (mut b, _) = attach(&server);
    assert_eq!(b.workspace.as_ref().map(|w| w.id), Some(older.id));
    round_trip(&mut b);
    assert!(b.notices.is_empty(), "{:?}", b.notices);
    // A new workspace says nothing either; nor does the window that was there.
    let (mut c, _) = attach(&server);
    round_trip(&mut c);
    assert!(c.notices.is_empty(), "{:?}", c.notices);
    flush(&mut keep);
    assert!(keep.notices.is_empty(), "{:?}", keep.notices);
}

#[test]
fn attach_to_a_shown_workspace_is_refused() {
    let server = TestServer::start();
    let (mut first, term) = attach(&server);
    let first_id = first.workspace.as_ref().expect("first workspace").id;

    let mut refused = server.connect_with(ClientOptions {
        attach: AttachTo::Workspace(first_id),
        ..ClientOptions::default()
    });
    refused.wait_until("WindowClosed", |c| c.window_closed);
    refused.wait_eof();
    assert!(
        refused.workspace.is_none(),
        "the refused window got no workspace"
    );

    // The first window is unaffected.
    first.type_str(term, "echo still$((20+2))\n");
    first.wait_screen(term, "still22");
    assert!(!first.window_closed && !first.eof);
}

#[test]
fn attach_to_a_new_workspace_starts_in_the_given_folder_and_skips_detached() {
    let server = TestServer::start();
    let (mut a, t) = attach(&server);
    let a_id = a.workspace.as_ref().expect("a's workspace").id;
    let (_d, dir) = canonical_tempdir();
    let name = dir.rsplit('/').next().expect("folder name").to_owned();
    // `sh` reports no folder (no OSC 7): the server reads it from the OS.
    a.type_str(t, &format!("cd {dir}\n"));
    a.wait_workspace(|w| w.tabs[0].title == name);
    let (mut gone, _) = attach(&server);
    let detached = gone.workspace.as_ref().expect("detached workspace").id;
    gone.send(&ClientMsg::Detach);
    gone.wait_eof();

    let mut fresh = server.connect_with(ClientOptions {
        attach: AttachTo::NewWorkspace {
            cwd_from: Some(TerminalId::from(t)),
            name: None,
        },
        ..ClientOptions::default()
    });
    let view = fresh.wait_workspace(|w| !w.tabs.is_empty());
    assert_ne!(view.id, a_id);
    assert_ne!(view.id, detached, "never a detached workspace");
    assert_eq!(view.tabs.len(), 1);
    assert_eq!(view.tabs[0].title, name, "named after the inherited folder");
    let term = active_terms(&view)[0];
    fresh.type_str(term, "pwd\n");
    fresh.wait_screen(term, &dir);

    // The detached workspace stays detached: a default launch gets it.
    let (later, _) = attach(&server);
    assert_eq!(later.workspace.as_ref().map(|w| w.id), Some(detached));
}

#[test]
fn move_tab_to_new_window_sends_open_window() {
    let server = TestServer::start();
    let (mut a, view) = attach_with_two_tabs(&server);
    let (kept, moved) = (view.tabs[0].id, view.tabs[1].id);

    a.send(&ClientMsg::MoveTabToNewWindow { tab: moved });
    let after = a.wait_workspace(|w| w.tabs.len() == 1);
    assert_eq!(tab_ids(&after), vec![kept]);
    a.wait_until("OpenWindow", |c| !c.opened.is_empty());
    assert_eq!(a.opened.len(), 1);
    let new = a.opened[0];
    assert_ne!(new, view.id.0);

    let mut b = server.connect_with(ClientOptions {
        attach: AttachTo::Workspace(WorkspaceId::from(new)),
        ..ClientOptions::default()
    });
    let b_view = b.wait_workspace(|w| !w.tabs.is_empty());
    assert_eq!(b_view.id.0, new);
    assert_eq!(tab_ids(&b_view), vec![moved]);
    let term = active_terms(&b_view)[0];
    b.type_str(term, "echo moved$((40+2))\n");
    b.wait_screen(term, "moved42");
}

/// A client whose only tab is split in two, the view and the new pane.
#[allow(clippy::expect_used)]
fn attach_with_a_split(server: &TestServer) -> (TestClient, WorkspaceView, u64) {
    let (mut c, first) = attach(server);
    c.send(&ClientMsg::Split {
        term: TerminalId::from(first),
        dir: SplitDir::Right,
    });
    let view = c.wait_workspace(|w| leaves(&w.tabs[0]).len() == 2);
    let pane = leaves(&view.tabs[0])
        .into_iter()
        .find(|t| *t != first)
        .expect("the new pane");
    (c, view, pane)
}

#[test]
fn move_terminal_to_new_window_moves_only_that_pane() {
    // In window and switcher mode alike: the pane leaves its split for a new
    // workspace, its sibling stays, and the requester opens a window on it.
    for mode in [WindowModeView::Window, WindowModeView::Switcher] {
        let server = TestServer::start();
        let (mut a, view, pane) = attach_with_a_split(&server);
        set_mode(&a, mode);
        a.send(&ClientMsg::MoveTerminalToNewWindow {
            term: TerminalId::from(pane),
        });
        let after = a.wait_workspace(|w| leaves(&w.tabs[0]).len() == 1);
        assert_eq!(
            after.id, view.id,
            "{mode:?}: the window keeps its workspace"
        );
        assert!(!leaves(&after.tabs[0]).contains(&pane), "{mode:?}");
        a.wait_until("OpenWindow", |c| !c.opened.is_empty());
        let new = a.opened[0];
        assert_ne!(new, view.id.0);
        let mut b = server.connect_with(ClientOptions {
            attach: AttachTo::Workspace(WorkspaceId::from(new)),
            ..ClientOptions::default()
        });
        let b_view = b.wait_workspace(|w| !w.tabs.is_empty());
        assert_eq!(active_terms(&b_view), vec![pane], "{mode:?}");
    }
}

#[test]
fn move_terminal_to_new_window_leaves_a_workspaces_only_terminal() {
    let server = TestServer::start();
    let (mut a, first) = attach(&server);
    let before = a.workspace.clone().expect("workspace");
    a.send(&ClientMsg::MoveTerminalToNewWindow {
        term: TerminalId::from(first),
    });
    a.drain_quiet(PAST_CLAIM_WINDOW);
    assert!(a.opened.is_empty(), "no OpenWindow: {:?}", a.opened);
    assert_eq!(a.workspace.as_ref(), Some(&before), "view unchanged");
}

#[test]
fn single_mode_move_terminal_to_new_window_detaches_without_opening() {
    let server = TestServer::start();
    let (mut a, view, pane) = attach_with_a_split(&server);
    set_mode(&a, WindowModeView::Single);
    a.send(&ClientMsg::MoveTerminalToNewWindow {
        term: TerminalId::from(pane),
    });
    let after = a.wait_workspace(|w| leaves(&w.tabs[0]).len() == 1);
    assert_eq!(after.id, view.id);
    a.wait_until("a new detached workspace", |c| {
        c.workspaces
            .as_ref()
            .is_some_and(|l| l.iter().any(|s| s.id != view.id && !s.shown))
    });
    flush(&mut a);
    assert!(a.opened.is_empty(), "no OpenWindow: {:?}", a.opened);
}

#[test]
fn move_only_tab_to_new_window_is_refused() {
    let server = TestServer::start();
    let (mut a, _) = attach(&server);
    let before = a.workspace.clone().expect("workspace");

    a.send(&ClientMsg::MoveTabToNewWindow { tab: only_tab(&a) });
    a.drain_quiet(PAST_CLAIM_WINDOW);
    assert!(a.opened.is_empty(), "no OpenWindow: {:?}", a.opened);
    assert_eq!(a.workspace.as_ref(), Some(&before), "view unchanged");
}

#[test]
fn claimed_drop_moves_the_tab_to_the_claiming_window() {
    let server = TestServer::start();
    let (mut a, view) = attach_with_two_tabs(&server);
    let (mut b, _) = attach(&server);
    let b_tab = only_tab(&b);
    let tab = view.tabs[1].id;

    a.send(&ClientMsg::DropTabOutside { tab });
    wait_offer(&mut b, tab);
    b.send(&ClientMsg::ClaimDroppedTab {
        tab,
        index: Some(0),
    });
    let b_view = b.wait_workspace(|w| w.tabs.len() == 2);
    assert_eq!(tab_ids(&b_view), vec![tab, b_tab], "first");
    assert_eq!(b_view.active_tab, 0, "and active");
    let term = active_terms(&b_view)[0];
    b.type_str(term, "echo claimed$((40+3))\n");
    b.wait_screen(term, "claimed43");

    let a_view = a.wait_workspace(|w| w.tabs.len() == 1);
    assert!(!tab_ids(&a_view).contains(&tab));
    a.drain_quiet(PAST_CLAIM_WINDOW);
    assert!(a.opened.is_empty(), "no OpenWindow: {:?}", a.opened);
    assert!(a.offers.is_empty(), "the source is not offered its own tab");
}

#[test]
fn source_window_cannot_type_into_a_tab_it_gave_away() {
    let server = TestServer::start();
    let (mut a, view) = attach_with_two_tabs(&server);
    let (mut b, _) = attach(&server);
    let kept = leaves(&view.tabs[0])[0];
    let moved = leaves(&view.tabs[1])[0];
    let tab = view.tabs[1].id;

    a.send(&ClientMsg::DropTabOutside { tab });
    wait_offer(&mut b, tab);
    b.send(&ClientMsg::ClaimDroppedTab { tab, index: None });
    b.wait_workspace(|w| w.tabs.len() == 2);
    a.wait_workspace(|w| w.tabs.len() == 1);

    a.type_str(moved, "echo source-$((40+2))\n");
    // The router handles a window's messages in order: once a terminal `a`
    // still owns echoes, its input to the moved terminal was handled.
    a.type_str(kept, "echo source-kept-$((40+2))\n");
    a.wait_screen(kept, "source-kept-42");
    // Sent after that, so the shell would have printed the source's line first.
    b.type_str(moved, "echo claimer-$((40+2))\n");
    b.wait_screen(moved, "claimer-42");
    assert!(
        !b.screen_text(moved).contains("source-42"),
        "the source typed into a terminal it no longer shows"
    );
}

#[test]
fn claimed_drop_of_the_only_tab_closes_the_source_window() {
    let server = TestServer::start();
    let (mut a, _) = attach(&server);
    let (mut b, _) = attach(&server);
    let b_tab = only_tab(&b);
    let tab = only_tab(&a);

    a.send(&ClientMsg::DropTabOutside { tab });
    wait_offer(&mut b, tab);
    b.send(&ClientMsg::ClaimDroppedTab { tab, index: None });
    a.wait_until("WindowClosed", |c| c.window_closed);
    let b_view = b.wait_workspace(|w| w.tabs.len() == 2);
    assert_eq!(tab_ids(&b_view), vec![b_tab, tab], "appended");
    assert_eq!(b_view.active_tab, 1, "and active");
}

#[test]
fn claimed_drop_of_the_only_tab_saves_the_sources_scratch_in_recently_closed() {
    let server = TestServer::start();
    let (mut a, t) = attach(&server);
    let (_d, dir) = canonical_tempdir();
    let name = dir.rsplit('/').next().expect("folder name").to_owned();
    a.type_str(t, &format!("cd {dir}\n"));
    a.wait_workspace(|w| w.tabs[0].title == name);
    // The scratch starts in the focused terminal's folder.
    a.send(&ClientMsg::ToggleScratch);
    a.wait_workspace(|w| w.scratch.is_some());
    let (mut b, _) = attach(&server);
    let tab = only_tab(&a);

    a.send(&ClientMsg::DropTabOutside { tab });
    wait_offer(&mut b, tab);
    b.send(&ClientMsg::ClaimDroppedTab { tab, index: None });
    a.wait_until("WindowClosed", |c| c.window_closed);
    let scratch_saved = |c: &TestClient| {
        c.closed
            .as_ref()
            .is_some_and(|s| s.iter().any(|r| r.cwd.as_deref() == Some(dir.as_str())))
    };
    b.wait_until("ClosedSessions with the scratch", scratch_saved);
}

#[test]
fn unclaimed_drop_opens_a_new_window() {
    let server = TestServer::start();
    let (mut a, view) = attach_with_two_tabs(&server);
    let (mut b, _) = attach(&server);
    let tab = view.tabs[1].id;

    a.send(&ClientMsg::DropTabOutside { tab });
    wait_offer(&mut b, tab);
    a.wait_until("OpenWindow", |c| !c.opened.is_empty());
    assert_eq!(a.opened.len(), 1);
    let a_view = a.wait_workspace(|w| w.tabs.len() == 1);
    assert_eq!(tab_ids(&a_view), vec![view.tabs[0].id]);
}

#[test]
fn drop_with_no_other_window_opens_a_new_window() {
    let server = TestServer::start();
    let (mut a, view) = attach_with_two_tabs(&server);
    let tab = view.tabs[1].id;

    a.send(&ClientMsg::DropTabOutside { tab });
    a.wait_until("OpenWindow", |c| !c.opened.is_empty());
    assert_eq!(a.opened.len(), 1);
    let a_view = a.wait_workspace(|w| w.tabs.len() == 1);
    assert_eq!(tab_ids(&a_view), vec![view.tabs[0].id]);
}

#[test]
fn unclaimed_drop_of_the_only_tab_does_nothing() {
    let server = TestServer::start();
    let (mut a, _) = attach(&server);
    let (mut b, _) = attach(&server);
    let tab = only_tab(&a);

    a.send(&ClientMsg::DropTabOutside { tab });
    wait_offer(&mut b, tab);
    a.drain_quiet(PAST_CLAIM_WINDOW);
    assert!(a.opened.is_empty(), "no OpenWindow: {:?}", a.opened);
    assert!(!a.window_closed);
    assert_eq!(only_tab(&a), tab, "still has its tab");
}

#[test]
fn second_claim_is_ignored() {
    let server = TestServer::start();
    let (mut a, view) = attach_with_two_tabs(&server);
    let (mut b, _) = attach(&server);
    let (mut c, _) = attach(&server);
    let tab = view.tabs[1].id;

    a.send(&ClientMsg::DropTabOutside { tab });
    wait_offer(&mut b, tab);
    wait_offer(&mut c, tab);
    let claim = ClientMsg::ClaimDroppedTab { tab, index: None };
    b.send(&claim);
    c.send(&claim);
    a.wait_workspace(|w| w.tabs.len() == 1);
    for client in [&mut a, &mut b, &mut c] {
        client.drain_quiet(PAST_CLAIM_WINDOW);
    }
    let has_tab = |c: &TestClient| tab_ids(c.workspace.as_ref().expect("view")).contains(&tab);
    let tabs = |c: &TestClient| c.workspace.as_ref().expect("view").tabs.len();
    assert!(
        has_tab(&b) != has_tab(&c),
        "exactly one claimer has the tab"
    );
    let (winner, loser) = if has_tab(&b) { (&b, &c) } else { (&c, &b) };
    assert_eq!(tabs(winner), 2);
    assert_eq!(tabs(loser), 1, "the other's tab count is unchanged");
    assert!(a.opened.is_empty(), "no OpenWindow: {:?}", a.opened);
}

#[test]
fn claim_from_the_source_window_is_ignored() {
    let server = TestServer::start();
    let (mut a, view) = attach_with_two_tabs(&server);
    let (mut b, _) = attach(&server);
    let tab = view.tabs[1].id;

    a.send(&ClientMsg::DropTabOutside { tab });
    wait_offer(&mut b, tab);
    a.send(&ClientMsg::ClaimDroppedTab {
        tab,
        index: Some(0),
    });
    // The claim did not count, so the drop expires unclaimed: a new window.
    a.wait_until("OpenWindow", |c| !c.opened.is_empty());
    assert_eq!(a.opened.len(), 1);
    a.wait_workspace(|w| w.tabs.len() == 1);
    b.drain_quiet(PAST_CLAIM_WINDOW);
    assert_eq!(b.workspace.as_ref().map(|w| w.tabs.len()), Some(1));
}

#[test]
fn source_leaving_cancels_the_drop() {
    let server = TestServer::start();
    let (mut a, view) = attach_with_two_tabs(&server);
    let (mut b, _) = attach(&server);
    let tab = view.tabs[1].id;

    a.send(&ClientMsg::DropTabOutside { tab });
    wait_offer(&mut b, tab);
    a.send(&ClientMsg::Detach);
    // EOF comes after the router dropped the client: the claim follows it.
    a.wait_eof();
    b.send(&ClientMsg::ClaimDroppedTab { tab, index: None });
    b.drain_quiet(PAST_CLAIM_WINDOW);
    assert_eq!(b.workspace.as_ref().map(|w| w.tabs.len()), Some(1));
    assert!(a.opened.is_empty() && b.opened.is_empty());

    let mut again = server.connect_with(ClientOptions {
        attach: AttachTo::Workspace(view.id),
        ..ClientOptions::default()
    });
    let again_view = again.wait_workspace(|w| !w.tabs.is_empty());
    assert_eq!(tab_ids(&again_view), tab_ids(&view), "the tab stayed");
}

#[test]
fn drop_of_a_tab_from_another_workspace_is_ignored() {
    let server = TestServer::start();
    let (mut a, _) = attach(&server);
    let (mut b, b_view) = attach_with_two_tabs(&server);
    let foreign = b_view.tabs[1].id;

    a.send(&ClientMsg::DropTabOutside { tab: foreign });
    a.drain_quiet(PAST_CLAIM_WINDOW);
    b.drain_quiet(Duration::from_millis(200));
    assert!(b.offers.is_empty(), "no offer: {:?}", b.offers);
    assert!(a.offers.is_empty() && a.opened.is_empty() && b.opened.is_empty());
    assert_eq!(b.workspace.as_ref().map(tab_ids), Some(tab_ids(&b_view)));
}

#[test]
fn only_tab_drop_refused_while_source_scratch_is_busy() {
    let server = TestServer::start();
    let (mut a, _) = attach(&server);
    a.send(&ClientMsg::ToggleScratch);
    let view = a.wait_workspace(|w| w.scratch.is_some());
    let (scratch, _) = scratch_of(&view).expect("scratch terminal");
    // Ended when the server drops: `TestServer`'s drop quits everything.
    a.type_str(scratch, "sleep 30\n");
    a.wait_until("the scratch terminal busy", |c| {
        c.busy.get(&scratch) == Some(&true)
    });
    let (mut b, _) = attach(&server);
    let b_tab = only_tab(&b);
    let tab = only_tab(&a);

    a.send(&ClientMsg::DropTabOutside { tab });
    wait_offer(&mut b, tab);
    b.send(&ClientMsg::ClaimDroppedTab { tab, index: None });
    a.wait_until("Notice", |c| !c.notices.is_empty());
    assert_eq!(
        a.notices,
        vec![
            "The scratch terminal is running a program; close it or promote it to a tab first."
                .to_owned()
        ]
    );
    a.drain_quiet(PAST_CLAIM_WINDOW);
    b.drain_quiet(Duration::from_millis(200));
    assert!(!a.window_closed, "the source window stays open");
    assert_eq!(only_tab(&a), tab, "the source keeps its tab");
    assert_eq!(
        scratch_of(a.workspace.as_ref().expect("view")).map(|(t, _)| t),
        Some(scratch),
        "and its scratch terminal"
    );
    assert_eq!(b.workspace.as_ref().map(tab_ids), Some(vec![b_tab]));
    assert!(a.opened.is_empty() && b.opened.is_empty());
    assert!(b.notices.is_empty(), "only the source is told");
}

#[test]
fn single_mode_move_tab_to_new_window_detaches_without_opening() {
    let server = TestServer::start();
    let (mut a, view) = attach_with_two_tabs(&server);
    let (kept, moved) = (view.tabs[0].id, view.tabs[1].id);
    set_mode(&a, WindowModeView::Single);

    a.send(&ClientMsg::MoveTabToNewWindow { tab: moved });
    let after = a.wait_workspace(|w| w.tabs.len() == 1);
    assert_eq!(after.id, view.id, "the window still shows its workspace");
    assert_eq!(tab_ids(&after), vec![kept]);
    // The tab is alone in a new, detached workspace.
    a.wait_until("a new detached workspace", |c| {
        c.workspaces
            .as_ref()
            .is_some_and(|l| l.iter().any(|s| s.id != view.id && !s.shown && s.tabs == 1))
    });
    flush(&mut a);
    assert!(a.opened.is_empty(), "no OpenWindow: {:?}", a.opened);
    assert_eq!(a.workspace.as_ref().map(|w| w.id), Some(view.id));
    let new = a
        .workspaces
        .as_ref()
        .and_then(|l| l.iter().find(|s| s.id != view.id))
        .map(|s| s.id)
        .expect("the new workspace");
    // It holds the moved tab: a window attaching to it shows it.
    let mut b = server.connect_with(ClientOptions {
        attach: AttachTo::Workspace(new),
        ..ClientOptions::default()
    });
    let b_view = b.wait_workspace(|w| !w.tabs.is_empty());
    assert_eq!(tab_ids(&b_view), vec![moved]);
}

#[test]
fn single_mode_drop_with_no_other_window_detaches_without_opening() {
    let server = TestServer::start();
    let (mut a, view) = attach_with_two_tabs(&server);
    let tab = view.tabs[1].id;
    set_mode(&a, WindowModeView::Single);

    a.send(&ClientMsg::DropTabOutside { tab });
    let a_view = a.wait_workspace(|w| w.tabs.len() == 1);
    assert_eq!(a_view.id, view.id);
    assert_eq!(tab_ids(&a_view), vec![view.tabs[0].id]);
    a.wait_until("a new detached workspace", |c| {
        c.workspaces
            .as_ref()
            .is_some_and(|l| l.iter().any(|s| s.id != view.id && !s.shown && s.tabs == 1))
    });
    flush(&mut a);
    assert!(a.opened.is_empty(), "no OpenWindow: {:?}", a.opened);
}

/// A launch's handoff attach (single window mode) asking for `request`, with the token "tok".
fn handoff(request: HandoffRequest) -> AttachTo {
    AttachTo::Handoff {
        request,
        activation_token: Some("tok".into()),
    }
}

/// The workspace a window shows.
fn shown(c: &TestClient) -> WorkspaceId {
    let Some(view) = &c.workspace else {
        panic!("no workspace view");
    };
    view.id
}

/// Marks window `c` focused (in single window mode) and waits until the server has it.
fn focus_single(c: &mut TestClient) {
    set_mode(c, WindowModeView::Single);
    c.send(&ClientMsg::WindowFocused { focused: true });
    flush(c);
}

/// A new detached workspace: a window attaches to a new one, then detaches.
fn detached_workspace(server: &TestServer) -> WorkspaceId {
    let mut d = attach_with(
        server,
        AttachTo::NewWorkspace {
            cwd_from: None,
            name: None,
        },
    );
    let id = d.wait_workspace(|w| !w.tabs.is_empty()).id;
    d.send(&ClientMsg::Detach);
    // The server ends the connection once the router has detached it.
    d.wait_eof();
    id
}

#[test]
fn handoff_raises_the_last_focused_window() {
    let server = TestServer::start();
    let (mut a, _) = attach(&server);
    let (mut b, _) = attach(&server);
    let b_ws = shown(&b);
    focus_single(&mut a);
    a.send(&ClientMsg::WindowFocused { focused: false });
    focus_single(&mut b);

    let mut h = attach_with(&server, handoff(HandoffRequest::Raise));
    h.wait_until("HandedOff", |c| c.handed_off);
    h.wait_eof();
    assert!(h.workspace.is_none(), "the launch shows no window");
    b.wait_until("Raise", |c| !c.raises.is_empty());
    assert_eq!(b.raises, [Some("tok".to_owned())]);
    flush(&mut b);
    assert_eq!(shown(&b), b_ws, "a plain launch only raises");
    flush(&mut a);
    assert!(a.raises.is_empty(), "only the window used most recently");
}

#[test]
fn handoff_new_workspace_switches_it() {
    let server = TestServer::start();
    let (mut a, _) = attach(&server);
    let old = shown(&a);
    focus_single(&mut a);

    let mut h = attach_with(
        &server,
        handoff(HandoffRequest::NewWorkspace { cwd_from: None }),
    );
    h.wait_until("HandedOff", |c| c.handed_off);
    let view = a.wait_workspace(|w| w.id != old && !w.tabs.is_empty());
    a.wait_until("Raise", |c| !c.raises.is_empty());
    assert_eq!(a.raises, [Some("tok".to_owned())]);
    // The old workspace stays, detached.
    a.wait_until("the old workspace detached", |c| {
        c.workspaces.as_ref().is_some_and(|l| {
            l.iter().any(|s| s.id == old && !s.shown)
                && l.iter().any(|s| s.id == view.id && s.shown)
        })
    });
    h.wait_eof();
    assert!(h.workspace.is_none());
}

#[test]
fn handoff_attaches_an_overview_only_window() {
    let server = TestServer::start();
    let id = detached_workspace(&server);
    let mut e = attach_with(&server, AttachTo::Overview);
    e.send(&ClientMsg::WindowFocused { focused: true });
    round_trip(&mut e);

    let mut h = attach_with(&server, handoff(HandoffRequest::Workspace(id)));
    h.wait_until("HandedOff", |c| c.handed_off);
    let view = e.wait_workspace(|w| w.id == id);
    assert_ne!(view.tabs.len(), 0);
    e.wait_until("Raise", |c| !c.raises.is_empty());
    assert_eq!(e.raises, [Some("tok".to_owned())]);
    h.wait_eof();
}

#[test]
fn handoff_raise_attaches_an_overview_only_window_by_default() {
    let server = TestServer::start();
    let older = detached_workspace(&server);
    let newer = detached_workspace(&server);
    assert_ne!(older, newer);
    let mut e = attach_with(&server, AttachTo::Overview);
    e.send(&ClientMsg::WindowFocused { focused: true });
    round_trip(&mut e);

    let mut h = attach_with(&server, handoff(HandoffRequest::Raise));
    h.wait_until("HandedOff", |c| c.handed_off);
    // As a default attach: the most recently detached workspace.
    let view = e.wait_workspace(|w| !w.tabs.is_empty());
    assert_eq!(view.id, newer, "the most recently detached workspace");
    e.wait_until("Raise", |c| !c.raises.is_empty());
    assert_eq!(e.raises, [Some("tok".to_owned())]);
    h.wait_eof();
    assert!(h.workspace.is_none(), "the launch shows no window");
}

#[test]
fn handoff_without_a_window_attaches_normally() {
    let server = TestServer::start();
    let id = detached_workspace(&server);
    // Detached later, so a default attach would take it instead.
    let newer = detached_workspace(&server);
    assert_ne!(id, newer);
    // The tray is no window: the launch still opens one.
    let mut tray = attach_with(&server, AttachTo::Tray);
    round_trip(&mut tray);

    let mut h = attach_with(&server, handoff(HandoffRequest::Workspace(id)));
    let view = h.wait_workspace(|w| !w.tabs.is_empty());
    assert_eq!(view.id, id, "the requested workspace");
    flush(&mut h);
    assert!(!h.handed_off && !h.eof, "a normal window");
    assert!(tray.opened.is_empty() && tray.raises.is_empty());

    // A plain launch with no window attaches by default: a new workspace.
    h.send(&ClientMsg::Detach);
    h.wait_eof();
    let mut plain = attach_with(&server, handoff(HandoffRequest::Raise));
    let view = plain.wait_workspace(|w| !w.tabs.is_empty());
    assert_eq!(
        view.id, id,
        "by default: the most recently detached workspace"
    );
    assert!(!plain.handed_off);
}
