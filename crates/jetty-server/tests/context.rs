//! Terminal context end to end, with a fake context service: a lookup when a
//! terminal's folder changes (start, OSC 7, a `cd` seen through `/proc`), a
//! refresh at each prompt, forgetting closed and exited terminals, and the
//! answers in workspace views.

#![allow(clippy::expect_used)]
mod common;

use std::collections::HashMap;
use std::time::Duration;

use common::{Call, FakeContext, FakeLog, LIVENESS, TestServer, attach, canonical_tempdir, leaves};
use jetty_core::{Branch, ContextKey, GitContext, RepoId, TerminalContext};
use jetty_protocol::{
    BranchView, ClientMsg, LaunchCwd, LaunchPlace, LaunchSpec, TerminalId, WorkspaceView,
};

/// How long a `cd` the shell does not report may take to be located: a few
/// of the router's 500 ms folder observations.
const OBSERVED_WITHIN: Duration = Duration::from_secs(2);

/// How long a `cd` in a terminal no window shows may take to be located: the
/// router looks at such terminals every 2 s.
const DETACHED_WITHIN: Duration = Duration::from_secs(6);

/// A git context for the repository at `root`, on `branch`.
fn git(root: &str, branch: &str) -> TerminalContext {
    TerminalContext {
        git: Some(GitContext {
            repo: RepoId::new(format!("{root}/.git")),
            repo_name: root.rsplit('/').next().unwrap_or(root).to_owned(),
            worktree: Some(root.to_owned()),
            branch: Branch::Named(branch.to_owned()),
        }),
    }
}

/// A server whose context service is a [`FakeContext`] answering from `map`,
/// and the log of what the router asked it.
fn server(map: HashMap<String, TerminalContext>) -> (TestServer, FakeLog) {
    let (fake, log) = FakeContext::new(map);
    let server = TestServer::start_with_config(move |c| c.context = Box::new(fake));
    (server, log)
}

/// The branch a view shows for terminal `t`, if it has a context.
fn branch_of(ws: &WorkspaceView, t: u64) -> Option<BranchView> {
    ws.terminals
        .iter()
        .find(|v| v.id.0 == t)
        .and_then(|v| v.context.as_ref())
        .map(|c| c.branch.clone())
}

fn named(b: &str) -> BranchView {
    BranchView::Named(b.to_owned())
}

/// Shell text printing an OSC 7 report of folder `path`.
fn osc7(path: &str) -> String {
    format!("printf '\\033]7;file://localhost%s\\007' '{path}'\n")
}

fn locate(t: u64, cwd: &str) -> Call {
    Call::Locate(
        ContextKey::Terminal(jetty_core::TerminalId::from(t)),
        cwd.to_owned(),
    )
}

/// Opens a second tab (so closing it keeps the window) and returns its terminal.
fn second_tab(c: &mut common::TestClient) -> u64 {
    c.send(&ClientMsg::NewTab { cwd_from: None });
    let ws = c.wait_workspace(|w| w.tabs.len() == 2);
    leaves(&ws.tabs[1])[0]
}

#[test]
fn context_reaches_the_workspace_view() {
    let (_d, dir) = canonical_tempdir();
    let (server, _log) = server(HashMap::from([(dir.clone(), git(&dir, "main"))]));
    let (mut c, _) = attach(&server);
    let mut spec = LaunchSpec::default();
    spec.cwd = LaunchCwd::Path(dir.clone());
    c.send(&ClientMsg::Launch {
        spec,
        place: LaunchPlace::NewTab,
    });
    let ws = c.wait_workspace(|w| {
        w.tabs.len() == 2 && branch_of(w, leaves(&w.tabs[1])[0]) == Some(named("main"))
    });
    let t = leaves(&ws.tabs[1])[0];
    let ctx = ws
        .terminals
        .iter()
        .find(|v| v.id.0 == t)
        .and_then(|v| v.context.clone())
        .expect("context");
    assert_eq!(ctx.repo, format!("{dir}/.git"));
    assert_eq!(ctx.worktree.as_deref(), Some(dir.as_str()));
    assert_eq!(ws.repo, None, "no repo workspace yet");
}

#[test]
fn osc7_cd_updates_the_context() {
    let (_b, b) = canonical_tempdir();
    let (_o, other) = canonical_tempdir();
    let (server, log) = server(HashMap::from([
        (b.clone(), git(&b, "topic")),
        (other.clone(), git(&other, "other")),
    ]));
    let (mut c, t) = attach(&server);
    c.type_str(t, &osc7(&b));
    assert!(
        log.wait_for(|calls| calls.contains(&locate(t, &b)), LIVENESS),
        "no locate for the reported folder: {:?}",
        log.calls()
    );
    c.wait_workspace(|w| branch_of(w, t) == Some(named("topic")));

    // The same folder again asks nothing. The router handles a terminal's
    // events in order, so once the next report's lookup is logged, the
    // repeated one has been handled.
    c.type_str(t, &osc7(&b));
    c.type_str(t, &osc7(&other));
    assert!(
        log.wait_for(|calls| calls.contains(&locate(t, &other)), LIVENESS),
        "no locate for the second folder: {:?}",
        log.calls()
    );
    assert_eq!(log.locates_of(&b), 1, "{:?}", log.calls());
    c.wait_workspace(|w| branch_of(w, t) == Some(named("other")));
}

#[test]
fn proc_observed_cd_is_located() {
    let (_d, dir) = canonical_tempdir();
    let (server, log) = server(HashMap::from([(dir.clone(), git(&dir, "main"))]));
    let (mut c, t) = attach(&server);
    // `/bin/sh` without integration reports no folder: only `/proc` sees it.
    c.type_str(t, &format!("cd '{dir}'; echo CD-$((1+1))\n"));
    c.wait_screen(t, "CD-2");
    assert!(
        log.wait_for(|calls| calls.contains(&locate(t, &dir)), OBSERVED_WITHIN),
        "no locate within {OBSERVED_WITHIN:?}: {:?}",
        log.calls()
    );
    c.wait_workspace(|w| branch_of(w, t) == Some(named("main")));
}

#[test]
fn detached_terminal_cd_is_located() {
    let (_d, dir) = canonical_tempdir();
    let (_f, flag_dir) = canonical_tempdir();
    let flag = format!("{flag_dir}/go");
    let (server, log) = server(HashMap::from([(dir.clone(), git(&dir, "main"))]));
    let (mut c, t) = attach(&server);
    let ws = c.wait_workspace(|w| !w.tabs.is_empty()).id;
    // The shell waits for the flag, then `cd`s: it reports no folder, so
    // only `/proc` sees it, and by then no window shows the terminal.
    c.type_str(
        t,
        &format!("while [ ! -e '{flag}' ]; do sleep 0.1; done; cd '{dir}'\n"),
    );
    c.send(&ClientMsg::Detach);
    c.wait_eof();
    std::fs::write(&flag, "").expect("flag");
    assert!(
        log.wait_for(|calls| calls.contains(&locate(t, &dir)), DETACHED_WITHIN),
        "no locate within {DETACHED_WITHIN:?}: {:?}",
        log.calls()
    );
    // The workspace shows the new repo when a window attaches again.
    let mut again = server.connect_with(common::ClientOptions {
        attach: jetty_protocol::AttachTo::Workspace(ws),
        ..common::ClientOptions::default()
    });
    again.wait_workspace(|w| branch_of(w, t) == Some(named("main")));
}

#[test]
fn prompt_requests_a_refresh() {
    let (server, log) = server(HashMap::new());
    let (c, t) = attach(&server);
    // Unauthenticated marks still produce a prompt event.
    c.type_str(t, "printf '\\033]133;A\\007'\n");
    let refresh = Call::Refresh(jetty_core::TerminalId::from(t));
    assert!(
        log.wait_for(|calls| calls.contains(&refresh), LIVENESS),
        "no refresh: {:?}",
        log.calls()
    );
}

#[test]
fn closing_a_terminal_forgets_its_context() {
    let (server, log) = server(HashMap::new());
    let (mut c, _) = attach(&server);
    let t = second_tab(&mut c);
    c.send(&ClientMsg::CloseTerminal {
        term: TerminalId::from(t),
    });
    let forget = Call::Forget(jetty_core::TerminalId::from(t));
    assert!(
        log.wait_for(|calls| calls.contains(&forget), LIVENESS),
        "no forget: {:?}",
        log.calls()
    );
}

#[test]
fn an_exited_terminal_is_forgotten() {
    let (server, log) = server(HashMap::new());
    let (mut c, _) = attach(&server);
    let t = second_tab(&mut c);
    c.type_str(t, "exit\n");
    c.wait_workspace(|w| w.tabs.len() == 1);
    let forget = Call::Forget(jetty_core::TerminalId::from(t));
    assert!(
        log.wait_for(|calls| calls.contains(&forget), LIVENESS),
        "no forget: {:?}",
        log.calls()
    );
}
