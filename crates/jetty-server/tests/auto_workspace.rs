//! Auto workspace per repo end to end, with a fake context service mapping
//! two folders to repos `a` and `b`: a window's workspace adopts the repo
//! its only terminal starts in or enters, a new or reopened tab goes to its
//! repo's workspace (waiting [`PLACEMENT_WAIT`] at most for the lookup), a
//! terminal that enters another repo offers a move unless it is its
//! workspace's only terminal, and "Move to *repo* workspace" follows in
//! switcher mode. With the setting off none of it happens.
//!
//! [`PLACEMENT_WAIT`]: the router's 250 ms wait for a new tab's repo.

#![allow(clippy::expect_used)]
mod common;

use std::collections::HashMap;
use std::time::{Duration, Instant};

use common::{
    Call, ClientOptions, FakeContext, FakeGate, FakeLog, FakeMap, LIVENESS, TestClient, TestServer,
    active_terms, canonical_tempdir, leaves, osc7,
};
use jetty_core::{Branch, ContextKey, GitContext, RepoId, TerminalContext};
use jetty_protocol::{
    AttachTo, BranchView, ClientMsg, ClientPrefs, LaunchCwd, LaunchPlace, LaunchSpec, MAX_TITLE,
    ServerMsg, SplitDir, TerminalId, WindowModeView, WorkspaceId, WorkspaceSummary, WorkspaceView,
    validate_server_msg,
};
use tempfile::TempDir;

const QUIET: Duration = Duration::from_millis(300);
/// The router's placement wait (ADR-0028).
const PLACEMENT_WAIT: Duration = Duration::from_millis(250);
/// The latest a fallen-back placement may appear after its `Launch`.
const PLACEMENT_LATEST: Duration = Duration::from_secs(1);

/// A git context for the repository named `name` rooted at `root`.
fn git(root: &str, name: &str, branch: &str) -> TerminalContext {
    TerminalContext {
        git: Some(GitContext {
            repo: RepoId::new(repo_id(root)),
            repo_name: name.to_owned(),
            worktree: Some(root.to_owned()),
            branch: Branch::Named(branch.to_owned()),
        }),
    }
}

/// The repo id the fake gives the repository rooted at `root`.
fn repo_id(root: &str) -> String {
    format!("{root}/.git")
}

/// A server whose fake context service maps folder `a` to repo `a` and
/// folder `b` to repo `b`; `c` is in no repository.
struct Rig {
    server: TestServer,
    log: FakeLog,
    map: FakeMap,
    gate: FakeGate,
    a: String,
    b: String,
    c: String,
    _dirs: [TempDir; 3],
}

fn rig(answer_probes: bool) -> Rig {
    rig_with(answer_probes, false)
}

/// Like [`rig`]; with `hold`, answers about terminals wait until the test
/// opens the gate.
fn rig_with(answer_probes: bool, hold: bool) -> Rig {
    let (da, a) = canonical_tempdir();
    let (db, b) = canonical_tempdir();
    let (dc, c) = canonical_tempdir();
    let (mut fake, log) = FakeContext::new(HashMap::from([
        (a.clone(), git(&a, "a", "main")),
        (b.clone(), git(&b, "b", "main")),
    ]));
    fake.answer_probes = answer_probes;
    let map = fake.map();
    let gate = fake.gate();
    if hold {
        gate.close();
    }
    let server = TestServer::start_with_config(move |cfg| cfg.context = Box::new(fake));
    Rig {
        server,
        log,
        map,
        gate,
        a,
        b,
        c,
        _dirs: [da, db, dc],
    }
}

fn spec_in(dir: &str) -> LaunchSpec {
    let mut spec = LaunchSpec::default();
    spec.cwd = LaunchCwd::Path(dir.to_owned());
    spec
}

/// Connects a window whose first terminal starts in `dir`; returns it and
/// that terminal.
fn connect_in(server: &TestServer, dir: &str) -> (TestClient, u64) {
    let mut c = server.connect_with(ClientOptions {
        launch: Some(spec_in(dir)),
        ..ClientOptions::default()
    });
    let ws = c.wait_workspace(|w| !w.tabs.is_empty());
    let t = active_terms(&ws)[0];
    (c, t)
}

fn set_prefs(c: &TestClient, mode: WindowModeView, auto: bool) {
    let mut p = ClientPrefs::default();
    p.window_mode = mode;
    p.auto_workspace_per_repo = auto;
    c.send(&ClientMsg::SetPrefs(p));
}

/// A window with auto workspace per repo on, started in `a`, once its
/// workspace adopted repo `a`; returns it, its terminal and that view.
fn adopted_window(rig: &Rig, mode: WindowModeView) -> (TestClient, u64, WorkspaceView) {
    let (mut c, t) = connect_in(&rig.server, &rig.a);
    set_prefs(&c, mode, true);
    let a_repo = repo_id(&rig.a);
    let view = c.wait_workspace(|w| w.repo.as_deref() == Some(a_repo.as_str()));
    (c, t, view)
}

fn launch_tab_in(c: &TestClient, dir: &str) {
    c.send(&ClientMsg::Launch {
        spec: spec_in(dir),
        place: LaunchPlace::NewTab,
    });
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

/// The repo a view shows for terminal `t`, if it has a git context.
fn repo_of(ws: &WorkspaceView, t: u64) -> Option<String> {
    ws.terminals
        .iter()
        .find(|v| v.id.0 == t)
        .and_then(|v| v.context.as_ref())
        .map(|c| c.repo.clone())
}

fn branch_of(ws: &WorkspaceView, t: u64) -> Option<BranchView> {
    ws.terminals
        .iter()
        .find(|v| v.id.0 == t)
        .and_then(|v| v.context.as_ref())
        .map(|c| c.branch.clone())
}

/// Splits terminal `t` (shown by `c`) with a new pane starting in `dir`;
/// returns the new pane once `c`'s view shows it.
fn split_in(c: &mut TestClient, t: u64, dir: &str) -> u64 {
    c.send(&ClientMsg::Launch {
        spec: spec_in(dir),
        place: LaunchPlace::Split {
            term: TerminalId::from(t),
            dir: SplitDir::Right,
        },
    });
    let view = c.wait_workspace(|w| w.tabs.iter().any(|tab| leaves(tab).len() == 2));
    view.tabs
        .iter()
        .flat_map(leaves)
        .find(|p| *p != t)
        .expect("the new pane")
}

/// A git context for the repository rooted at `root` whose name and branch
/// are 300 characters: more than the wire carries.
fn long_named(root: &str) -> TerminalContext {
    let long = "\u{e9}".repeat(300);
    TerminalContext {
        git: Some(GitContext {
            repo: RepoId::new(repo_id(root)),
            repo_name: long.clone(),
            worktree: Some(root.to_owned()),
            branch: Branch::Named(long),
        }),
    }
}

/// Waits until terminal `t`, which `c` shows, has run an `echo` sent after
/// everything `c` sent before (the router handles a window's messages in
/// order).
fn sync(c: &mut TestClient, t: u64, tag: &str) {
    c.type_str(t, &format!("echo {tag}-$((40+2))\n"));
    c.wait_screen(t, &format!("{tag}-42"));
}

#[test]
fn first_window_adopts_its_repo() {
    // The prefs are handled before the first context: adoption comes with
    // that context.
    let rig = rig_with(true, true);
    let (mut c, t) = connect_in(&rig.server, &rig.a);
    set_prefs(&c, WindowModeView::Window, true);
    sync(&mut c, t, "prefs");
    let before = c.workspace.clone().expect("view");
    assert_eq!(before.repo, None);
    assert_eq!(repo_of(&before, t), None, "no context yet");

    rig.gate.release();
    let a_repo = repo_id(&rig.a);
    let view = c.wait_workspace(|w| w.repo.as_deref() == Some(a_repo.as_str()));
    assert_eq!(view.id, before.id);
    assert_eq!(view.name, "a");
    // The list clients show carries the adoption too.
    wait_entry(&mut c, view.id, |s| {
        s.name == "a" && s.repo.as_deref() == Some(a_repo.as_str())
    });
}

/// The prefs are handled after the first context: adoption comes with them.
#[test]
fn first_window_adopts_its_repo_when_prefs_arrive_late() {
    let rig = rig(true);
    let (mut c, t) = connect_in(&rig.server, &rig.a);
    let a_repo = repo_id(&rig.a);
    let before = c.wait_workspace(|w| repo_of(w, t).as_deref() == Some(a_repo.as_str()));
    assert_eq!(before.repo, None, "no adoption while auto is off");

    set_prefs(&c, WindowModeView::Window, true);
    let view = c.wait_workspace(|w| w.repo.as_deref() == Some(a_repo.as_str()));
    assert_eq!(view.name, "a");
    assert_eq!(view.id, before.id);
    wait_entry(&mut c, view.id, |s| {
        s.name == "a" && s.repo.as_deref() == Some(a_repo.as_str())
    });
}

#[test]
fn cd_from_outside_any_repo_adopts_the_repo() {
    // The first context is outside any repo, so nothing is adopted; a `cd`
    // into `a`, which has no workspace, is: the repo changed and the
    // terminal is the workspace's only one. It is not offered a move.
    let rig = rig(true);
    let (mut c, t) = connect_in(&rig.server, &rig.c);
    set_prefs(&c, WindowModeView::Window, true);
    sync(&mut c, t, "prefs");
    let before = c.workspace.clone().expect("view");
    assert_eq!(before.repo, None);

    c.type_str(t, &osc7(&rig.a));
    let a_repo = repo_id(&rig.a);
    let view = c.wait_workspace(|w| w.repo.as_deref() == Some(a_repo.as_str()));
    assert_eq!(view.id, before.id);
    assert_eq!(view.name, "a");
    assert_eq!(repo_of(&view, t), Some(a_repo.clone()));
    wait_entry(&mut c, view.id, |s| {
        s.name == "a" && s.repo.as_deref() == Some(a_repo.as_str())
    });
    sync(&mut c, t, "adopted");
    c.drain_quiet(QUIET);
    assert!(c.repo_offers.is_empty(), "{:?}", c.repo_offers);
}

#[test]
fn lone_terminal_entering_a_repo_with_a_workspace_gets_nothing() {
    // `b` has a workspace in another window. A lone terminal that enters
    // `b` cannot move there (it is its workspace's only terminal), and its
    // workspace cannot adopt `b`: no offer, no adoption.
    let rig = rig(true);
    let (mut d, _u) = connect_in(&rig.server, &rig.b);
    set_prefs(&d, WindowModeView::Window, true);
    let b_repo = repo_id(&rig.b);
    d.wait_workspace(|w| w.repo.as_deref() == Some(b_repo.as_str()));

    let (mut c, t) = connect_in(&rig.server, &rig.c);
    set_prefs(&c, WindowModeView::Window, true);
    sync(&mut c, t, "prefs");
    let before = c.workspace.clone().expect("view");
    c.type_str(t, &osc7(&rig.b));
    c.wait_workspace(|w| repo_of(w, t).as_deref() == Some(b_repo.as_str()));
    sync(&mut c, t, "entered");
    c.drain_quiet(QUIET);
    assert!(c.repo_offers.is_empty(), "{:?}", c.repo_offers);
    let view = c.workspace.clone().expect("view");
    assert_eq!(view.repo, None, "adopted a repo with a workspace");
    assert_eq!(view.name, before.name);
}

#[test]
fn lone_terminal_entering_another_repo_takes_its_workspace_along() {
    // A workspace adopted `a`; its only terminal enters `b`, which has no
    // workspace: the workspace follows it to `b` (#370), with no offer.
    // Leaving every repo then keeps `b`.
    let rig = rig(true);
    let (mut c, t, before) = adopted_window(&rig, WindowModeView::Window);
    assert_eq!(before.name, "a");

    c.type_str(t, &osc7(&rig.b));
    let b_repo = repo_id(&rig.b);
    let view = c.wait_workspace(|w| w.repo.as_deref() == Some(b_repo.as_str()));
    assert_eq!(view.id, before.id);
    assert_eq!(view.name, "b");
    wait_entry(&mut c, view.id, |s| {
        s.name == "b" && s.repo.as_deref() == Some(b_repo.as_str())
    });

    c.type_str(t, &osc7(&rig.c));
    c.wait_workspace(|w| repo_of(w, t).is_none());
    sync(&mut c, t, "left");
    c.drain_quiet(QUIET);
    let view = c.workspace.clone().expect("view");
    assert_eq!(view.repo.as_deref(), Some(b_repo.as_str()));
    assert_eq!(view.name, "b");
    assert!(c.repo_offers.is_empty(), "{:?}", c.repo_offers);
}

#[test]
fn long_git_names_reach_the_window_within_the_caps() {
    let rig = rig(true);
    rig.map.insert(&rig.c, long_named(&rig.c));
    let (mut c, t) = connect_in(&rig.server, &rig.c);
    set_prefs(&c, WindowModeView::Window, true);
    let c_repo = repo_id(&rig.c);
    let view = c.wait_workspace(|w| w.repo.as_deref() == Some(c_repo.as_str()));
    assert_eq!(repo_of(&view, t), Some(c_repo.clone()));
    assert_eq!(
        validate_server_msg(&ServerMsg::Workspace(view.clone())),
        Ok(())
    );
    wait_entry(&mut c, view.id, |s| {
        s.repo.as_deref() == Some(c_repo.as_str())
    });
    let list = c.workspaces.clone().expect("list");
    assert_eq!(validate_server_msg(&ServerMsg::Workspaces(list)), Ok(()));

    // An offer for that repo carries the name cut too.
    let (mut d, u, _) = adopted_window(&rig, WindowModeView::Window);
    let pane = split_in(&mut d, u, &rig.a);
    d.type_str(pane, &osc7(&rig.c));
    d.wait_until("an offer", |d| !d.repo_offers.is_empty());
    let (term, repo, repo_name) = d.repo_offers[0].clone();
    assert_eq!((term, repo.as_str()), (pane, c_repo.as_str()));
    assert_eq!(repo_name, "\u{e9}".repeat(MAX_TITLE));
}

#[test]
fn new_tab_in_the_same_repo_stays() {
    let rig = rig(true);
    let (mut c, _t, view) = adopted_window(&rig, WindowModeView::Switcher);
    launch_tab_in(&c, &rig.a);
    let after = c.wait_workspace(|w| w.tabs.len() == 2);
    assert_eq!(after.id, view.id);
    sync(&mut c, leaves(&after.tabs[1])[0], "placed");
    c.drain_quiet(QUIET);
    assert_eq!(
        c.workspaces.as_ref().map(Vec::len),
        Some(1),
        "no new workspace"
    );
    assert!(c.opened.is_empty() && c.notices.is_empty());
}

#[test]
fn new_tab_in_another_repo_goes_to_that_repos_workspace() {
    let rig = rig(true);
    let (mut c, _t, view) = adopted_window(&rig, WindowModeView::Switcher);
    launch_tab_in(&c, &rig.b);
    let b = c.wait_workspace(|w| w.name == "b");
    assert_ne!(b.id, view.id);
    assert_eq!(b.tabs.len(), 1);
    assert_eq!(b.repo, Some(repo_id(&rig.b)));
    let placed = leaves(&b.tabs[0])[0];
    assert_eq!(repo_of(&b, placed), Some(repo_id(&rig.b)));
    wait_entry(&mut c, view.id, |s| {
        !s.shown && s.tabs == 1 && s.name == "a"
    });
    wait_entry(&mut c, b.id, |s| s.shown && s.tabs == 1);
    assert!(c.opened.is_empty(), "no OpenWindow: {:?}", c.opened);
}

#[test]
fn new_tab_in_a_terminals_folder_with_known_context_is_placed_at_once() {
    // Probes go unanswered: only the source terminal's known context can
    // send the tab to `b`'s workspace.
    // A split keeps `t` from being alone, so its workspace stays `a`'s
    // rather than following it into `b`.
    let rig = rig(false);
    let (mut c, t, view) = adopted_window(&rig, WindowModeView::Switcher);
    split_in(&mut c, t, &rig.a);
    let b_repo = repo_id(&rig.b);
    c.type_str(t, &osc7(&rig.b));
    c.wait_workspace(|w| repo_of(w, t).as_deref() == Some(b_repo.as_str()));

    let mut spec = LaunchSpec::default();
    spec.cwd = LaunchCwd::FromTerminal(TerminalId::from(t));
    c.send(&ClientMsg::Launch {
        spec,
        place: LaunchPlace::NewTab,
    });
    let b = c.wait_workspace(|w| w.name == "b");
    assert_ne!(b.id, view.id);
    assert_eq!(b.tabs.len(), 1);
    let probed = rig
        .log
        .calls()
        .iter()
        .any(|call| matches!(call, Call::Locate(ContextKey::Probe(_), _)));
    assert!(!probed, "asked for a probe: {:?}", rig.log.calls());
}

#[test]
fn new_tab_in_window_mode_opens_a_window_for_a_new_repo_workspace() {
    let rig = rig(true);
    let (mut c, t, view) = adopted_window(&rig, WindowModeView::Window);
    launch_tab_in(&c, &rig.b);
    c.wait_until("OpenWindow", |c| !c.opened.is_empty());
    assert_eq!(c.opened.len(), 1);
    let new = WorkspaceId::from(c.opened[0]);
    assert_ne!(new, view.id);
    let listed = entry(&c, new).expect("the new workspace is listed first");
    assert_eq!(listed.name, "b");
    assert_eq!(listed.repo, Some(repo_id(&rig.b)));
    assert!(!listed.shown);
    assert_eq!(listed.tabs, 1);
    sync(&mut c, t, "stayed");
    assert_eq!(c.workspace.as_ref().map(|w| w.tabs.len()), Some(1));
}

#[test]
fn new_tab_outside_any_repo_stays_in_the_current_workspace() {
    let rig = rig(true);
    let (mut c, _t, view) = adopted_window(&rig, WindowModeView::Switcher);
    launch_tab_in(&c, &rig.c);
    let after = c.wait_workspace(|w| w.tabs.len() == 2);
    assert_eq!(after.id, view.id);
    sync(&mut c, leaves(&after.tabs[1])[0], "placed");
    c.drain_quiet(QUIET);
    assert_eq!(
        c.workspaces.as_ref().map(Vec::len),
        Some(1),
        "no new workspace"
    );
    assert!(c.opened.is_empty() && c.notices.is_empty());
}

/// The upper bound does not catch a missing placement deadline in the
/// router's wake time: the 500 ms busy poll also wakes it within the bound.
#[test]
fn placement_falls_back_after_the_wait() {
    let rig = rig(false);
    let (mut c, _t, view) = adopted_window(&rig, WindowModeView::Window);
    let sent = Instant::now();
    launch_tab_in(&c, &rig.b);
    let got = c.wait_for("the placed tab", |c, _| {
        c.workspace.as_ref().is_some_and(|w| w.tabs.len() == 2)
    });
    let took = got.at.duration_since(sent);
    assert!(
        (PLACEMENT_WAIT..PLACEMENT_LATEST).contains(&took),
        "placed after {took:?}"
    );
    assert_eq!(c.workspace.as_ref().map(|w| w.id), Some(view.id));
    let probed = rig
        .log
        .calls()
        .iter()
        .any(|call| matches!(call, Call::Locate(ContextKey::Probe(_), p) if *p == rig.b));
    assert!(probed, "no probe for the folder: {:?}", rig.log.calls());
    assert!(c.opened.is_empty(), "no OpenWindow: {:?}", c.opened);
}

#[test]
fn fallback_placement_does_not_pull_the_window_back() {
    // The window shows another workspace when the wait ends: the tab goes
    // to the workspace it was asked from, and the window stays where it is.
    let rig = rig(false);
    let (mut c, _t, view) = adopted_window(&rig, WindowModeView::Switcher);
    launch_tab_in(&c, &rig.b);
    c.send(&ClientMsg::SwitchWorkspace {
        to: AttachTo::NewWorkspace {
            cwd_from: None,
            name: None,
        },
        launch: None,
    });
    let other = c.wait_workspace(|w| w.id != view.id && !w.tabs.is_empty());
    // A pull back would be queued with the list that names the placed tab.
    wait_entry(&mut c, view.id, |s| !s.shown && s.tabs == 2);
    c.drain_quiet(QUIET);
    assert_eq!(
        c.workspace.as_ref().map(|w| w.id),
        Some(other.id),
        "pulled back"
    );
    assert!(c.opened.is_empty() && c.notices.is_empty());
}

#[test]
fn placement_after_the_window_left_still_creates_the_tab() {
    let rig = rig(false);
    let (mut c, _t, view) = adopted_window(&rig, WindowModeView::Window);
    launch_tab_in(&c, &rig.b);
    c.send(&ClientMsg::Detach);
    c.wait_eof();
    // The placed tab's terminal is located once it starts: with no window
    // attached, only the placement wait can start it.
    let b = rig.b.clone();
    assert!(
        rig.log.wait_for(
            |calls| calls
                .iter()
                .any(|call| matches!(call, Call::Locate(ContextKey::Terminal(_), p) if *p == b)),
            LIVENESS,
        ),
        "the tab was never created: {:?}",
        rig.log.calls()
    );
    let mut d = rig.server.connect_with(ClientOptions {
        attach: AttachTo::Workspace(view.id),
        ..ClientOptions::default()
    });
    let after = d.wait_workspace(|w| w.id == view.id);
    assert_eq!(after.tabs.len(), 2, "{after:?}");
}

#[test]
fn reopened_session_is_placed_by_repo() {
    let rig = rig(true);
    let (mut c, _t, a_view) = adopted_window(&rig, WindowModeView::Switcher);
    launch_tab_in(&c, &rig.b);
    let b_view = c.wait_workspace(|w| w.name == "b");
    launch_tab_in(&c, &rig.b);
    let two = c.wait_workspace(|w| w.id == b_view.id && w.tabs.len() == 2);
    let closing = leaves(&two.tabs[1])[0];
    c.send(&ClientMsg::CloseTerminal {
        term: TerminalId::from(closing),
    });
    let b_dir = rig.b.clone();
    c.wait_until("the closed session", |c| {
        c.closed
            .as_ref()
            .is_some_and(|s| s.first().is_some_and(|r| r.cwd.as_deref() == Some(&b_dir)))
    });
    let session = c.closed.as_ref().expect("closed")[0].id;
    c.send(&ClientMsg::SwitchWorkspace {
        to: AttachTo::Workspace(a_view.id),
        launch: None,
    });
    c.wait_workspace(|w| w.id == a_view.id);

    c.send(&ClientMsg::ReopenClosed {
        session,
        rerun: false,
        launch: None,
    });
    let back = c.wait_workspace(|w| w.id == b_view.id);
    assert_eq!(back.tabs.len(), 2, "{back:?}");
    wait_entry(&mut c, a_view.id, |s| !s.shown && s.tabs == 1);
}

#[test]
fn cd_into_another_repo_sends_one_offer() {
    let rig = rig(true);
    let (mut c, t, _view) = adopted_window(&rig, WindowModeView::Window);
    let (a_repo, b_repo) = (repo_id(&rig.a), repo_id(&rig.b));
    // A second terminal, so `t` is not alone in its workspace and can move.
    split_in(&mut c, t, &rig.a);

    c.type_str(t, &osc7(&rig.b));
    c.wait_until("an offer", |c| !c.repo_offers.is_empty());
    assert_eq!(c.repo_offers, vec![(t, b_repo.clone(), "b".to_owned())]);

    // A branch change in the same repo offers nothing.
    rig.map.insert(&rig.b, git(&rig.b, "b", "topic"));
    c.type_str(t, "printf '\\033]133;A\\007'\n");
    c.wait_workspace(|w| branch_of(w, t) == Some(BranchView::Named("topic".into())));

    // Back into the workspace's own repo: nothing to offer.
    c.type_str(t, &osc7(&rig.a));
    c.wait_workspace(|w| repo_of(w, t).as_deref() == Some(a_repo.as_str()));

    // Into `b` again: the repo changed again.
    c.type_str(t, &osc7(&rig.b));
    c.wait_until("a second offer", |c| c.repo_offers.len() >= 2);
    c.drain_quiet(QUIET);
    assert_eq!(
        c.repo_offers,
        vec![
            (t, b_repo.clone(), "b".to_owned()),
            (t, b_repo, "b".to_owned())
        ],
        "exactly one offer per move into another repo"
    );
}

#[test]
fn move_to_repo_workspace_follows_in_switcher_mode() {
    let rig = rig(true);
    let (mut c, t, a_view) = adopted_window(&rig, WindowModeView::Switcher);
    c.send(&ClientMsg::Launch {
        spec: spec_in(&rig.b),
        place: LaunchPlace::Split {
            term: TerminalId::from(t),
            dir: SplitDir::Right,
        },
    });
    let b_repo = repo_id(&rig.b);
    let split = c.wait_workspace(|w| {
        leaves(&w.tabs[0])
            .iter()
            .any(|p| *p != t && repo_of(w, *p).as_deref() == Some(b_repo.as_str()))
    });
    let pane = leaves(&split.tabs[0])
        .into_iter()
        .find(|p| *p != t)
        .expect("the new pane");

    c.send(&ClientMsg::MoveTerminalToWorkspace {
        term: TerminalId::from(pane),
        to: jetty_protocol::WorkspaceTarget::Repo,
    });
    let b = c.wait_workspace(|w| w.name == "b");
    assert_eq!(b.tabs.len(), 1);
    assert_eq!(leaves(&b.tabs[0]), vec![pane]);
    wait_entry(&mut c, a_view.id, |s| !s.shown && s.tabs == 1);
    assert!(c.opened.is_empty(), "no OpenWindow: {:?}", c.opened);
}

#[test]
fn auto_off_never_places_or_offers() {
    let rig = rig(true);
    let (mut c, t) = connect_in(&rig.server, &rig.a);
    let (a_repo, b_repo) = (repo_id(&rig.a), repo_id(&rig.b));
    let first = c.wait_workspace(|w| repo_of(w, t).as_deref() == Some(a_repo.as_str()));

    launch_tab_in(&c, &rig.b);
    let after = c.wait_workspace(|w| w.tabs.len() == 2);
    assert_eq!(after.id, first.id);
    // The new tab is active: only its terminal's screen is sent.
    let shown = leaves(&after.tabs[1])[0];

    c.type_str(t, &osc7(&rig.b));
    c.wait_workspace(|w| repo_of(w, t).as_deref() == Some(b_repo.as_str()));
    sync(&mut c, shown, "after");
    c.drain_quiet(QUIET);
    assert!(c.repo_offers.is_empty(), "{:?}", c.repo_offers);
    let view = c.workspace.clone().expect("view");
    assert_eq!(view.repo, None, "no adoption");
    assert_ne!(view.name, "a");
    assert_eq!(c.workspaces.as_ref().map(Vec::len), Some(1));
    assert!(c.opened.is_empty() && c.notices.is_empty());
}
