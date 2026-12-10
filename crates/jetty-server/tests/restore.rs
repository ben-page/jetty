//! Saved workspace layouts (ADR-0032): kept through a restart, a crash and a detach, cleared by Quit and End
//! Everything, restored as detached workspaces with fresh shells, and held commands run only when asked.

mod common;

use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use common::{LIVENESS, TestServer, attach, attach_with, canonical_tempdir, leaves};
use jetty_core::{LayoutStore, SavedLayout};
use jetty_persist::JsonLayoutStore;
use jetty_protocol::{AttachTo, ClientMsg, SplitDir, TerminalId};

/// Polls the layouts file in `state` until `pred` holds (the save is debounced on the persist thread).
fn wait_layouts(state: &Path, what: &str, pred: impl Fn(&SavedLayout) -> bool) -> SavedLayout {
    let store = JsonLayoutStore::new(state);
    let deadline = Instant::now() + LIVENESS;
    loop {
        if let Ok(l) = store.load()
            && pred(&l)
        {
            return l;
        }
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        thread::sleep(Duration::from_millis(20));
    }
}

fn terminals(l: &SavedLayout) -> usize {
    l.workspaces
        .iter()
        .flat_map(|w| &w.tabs)
        .map(|t| t.tree.terminals().len())
        .sum()
}

#[test]
fn a_restart_restores_the_split_layout_detached_with_fresh_shells() {
    let (mut server, shutdown) = TestServer::start_with_shutdown();
    let (mut c, t) = attach(&server);
    let (_d, dir) = canonical_tempdir();
    // `sh` reports no folder: the server reads it from the OS.
    c.type_str(t, &format!("cd {dir}\n"));
    let name = dir.rsplit('/').next().expect("folder name").to_owned();
    c.wait_workspace(|w| w.tabs[0].title == name);
    c.send(&ClientMsg::Split {
        term: TerminalId::from(t),
        dir: SplitDir::Right,
    });
    c.wait_workspace(|w| leaves(&w.tabs[0]).len() == 2);

    shutdown.send(()).expect("signal shutdown");
    c.wait_eof();
    server.wait_exit();
    let saved = JsonLayoutStore::new(&server.state).load().expect("load");
    assert_eq!(terminals(&saved), 2, "{saved:?}");

    let restarted = TestServer::start_with_state(&server.state);
    let mut c = restarted.connect();
    // A plain attach takes the most recently detached workspace: the restored one.
    let ws = c.wait_workspace(|w| !w.tabs.is_empty());
    assert_eq!(ws.tabs.len(), 1);
    let panes = leaves(&ws.tabs[0]);
    assert_eq!(panes.len(), 2, "the split came back");
    assert!(
        ws.terminals.iter().all(|v| v.held_command.is_none()),
        "plain shells hold nothing"
    );
    c.type_str(panes[0], "pwd\n");
    c.wait_screen(panes[0], &dir);
    c.wait_until("Recently closed", |c| c.closed.is_some());
    assert_eq!(
        c.closed.as_ref().map(Vec::len),
        Some(0),
        "a restart records nothing in Recently closed"
    );
}

#[test]
fn quit_and_end_everything_clears_the_saved_layouts() {
    let state = tempfile::tempdir().expect("state dir");
    let mut server = TestServer::start_with_state(state.path());
    let (mut c, t) = attach(&server);
    c.send(&ClientMsg::Split {
        term: TerminalId::from(t),
        dir: SplitDir::Down,
    });
    c.wait_workspace(|w| leaves(&w.tabs[0]).len() == 2);
    wait_layouts(state.path(), "the split saved", |l| terminals(l) == 2);

    c.send(&ClientMsg::QuitAll);
    c.wait_eof();
    server.wait_exit();
    let saved = JsonLayoutStore::new(state.path()).load().expect("load");
    assert_eq!(saved, SavedLayout::default());

    let restarted = TestServer::start_with_state(state.path());
    let mut c = restarted.connect();
    let ws = c.wait_workspace(|w| !w.tabs.is_empty());
    assert_eq!(
        leaves(&ws.tabs[0]).len(),
        1,
        "a new workspace, nothing restored"
    );
}

#[test]
fn closing_a_window_keeps_its_layout_saved() {
    let state = tempfile::tempdir().expect("state dir");
    let server = TestServer::start_with_state(state.path());
    let (mut c, t) = attach(&server);
    c.send(&ClientMsg::Split {
        term: TerminalId::from(t),
        dir: SplitDir::Right,
    });
    c.wait_workspace(|w| leaves(&w.tabs[0]).len() == 2);
    c.send(&ClientMsg::Detach);
    c.wait_eof();
    let l = wait_layouts(state.path(), "the detached split saved", |l| {
        terminals(l) == 2
    });
    assert_eq!(l.workspaces.len(), 1);
}

/// What a crash leaves: the layouts file of a server that never ended. One terminal's shell was running a
/// command; nothing ran it again.
fn crashed_layout(dir: &str) -> String {
    format!(
        r#"{{"version":1,"workspaces":[{{"name":"crashed","tabs":[{{"tree":{{"split":{{"dir":"right","ratio":0.3,
            "a":{{"leaf":{{"cwd":"{dir}","title":"a","running":"echo held-$((40+2))"}}}},
            "b":{{"leaf":{{"cwd":"{dir}","title":"b"}}}}}}}}}}]}}]}}"#
    )
}

#[test]
fn after_a_crash_a_held_command_runs_only_when_asked() {
    let state = tempfile::tempdir().expect("state dir");
    let (_d, dir) = canonical_tempdir();
    std::fs::write(state.path().join("layouts.json"), crashed_layout(&dir)).expect("write");
    let server = TestServer::start_with_state(state.path());
    let mut c = server.connect();
    let ws = c.wait_workspace(|w| !w.tabs.is_empty());
    let panes = leaves(&ws.tabs[0]);
    assert_eq!(panes.len(), 2);
    let held = |ws: &jetty_protocol::WorkspaceView, t: u64| {
        ws.terminals
            .iter()
            .find(|v| v.id.0 == t)
            .and_then(|v| v.held_command.clone())
    };
    assert_eq!(held(&ws, panes[0]).as_deref(), Some("echo held-$((40+2))"));
    assert_eq!(held(&ws, panes[1]), None);

    // Not run on its own: the shell answers a later command first.
    c.type_str(panes[0], "echo shell-$((1+1))\n");
    c.wait_screen(panes[0], "shell-2");
    assert!(!c.screen_text(panes[0]).contains("held-42"));

    c.send(&ClientMsg::AnswerHeld {
        term: TerminalId::from(panes[0]),
        run: true,
    });
    c.wait_screen(panes[0], "held-42");
    let ws = c.wait_workspace(|w| w.terminals.iter().all(|v| v.held_command.is_none()));
    assert_eq!(leaves(&ws.tabs[0]), panes);
    wait_layouts(state.path(), "the answered command no longer saved", |l| {
        l.workspaces
            .iter()
            .flat_map(|w| &w.tabs)
            .all(|t| t.tree.terminals().iter().all(|s| s.held.is_none()))
            && terminals(l) == 2
    });
}

#[test]
fn a_dismissed_held_command_is_dropped_unrun() {
    let state = tempfile::tempdir().expect("state dir");
    let (_d, dir) = canonical_tempdir();
    std::fs::write(state.path().join("layouts.json"), crashed_layout(&dir)).expect("write");
    let server = TestServer::start_with_state(state.path());
    let mut c = server.connect();
    let ws = c.wait_workspace(|w| !w.tabs.is_empty());
    let t = leaves(&ws.tabs[0])[0];
    c.send(&ClientMsg::AnswerHeld {
        term: TerminalId::from(t),
        run: false,
    });
    c.wait_workspace(|w| w.terminals.iter().all(|v| v.held_command.is_none()));
    c.type_str(t, "echo shell-$((1+1))\n");
    c.wait_screen(t, "shell-2");
    assert!(!c.screen_text(t).contains("held-42"));
}

#[test]
fn restored_workspaces_wait_detached_in_the_overview() {
    let state = tempfile::tempdir().expect("state dir");
    let (_d, dir) = canonical_tempdir();
    std::fs::write(state.path().join("layouts.json"), crashed_layout(&dir)).expect("write");
    let server = TestServer::start_with_state(state.path());
    let mut o = attach_with(&server, AttachTo::Overview);
    o.send(&ClientMsg::SubscribeOverview { on: true });
    let view = o.wait_overview(|v| v.workspaces.iter().any(|w| w.name == "crashed"));
    let ws = view
        .workspaces
        .iter()
        .find(|w| w.name == "crashed")
        .expect("restored");
    assert!(ws.detached_at_unix.is_some(), "detached");
    let terms: usize = ws.tabs.iter().map(|t| t.terminals.len()).sum();
    assert_eq!(terms, 2);
}

#[test]
fn a_held_command_waits_while_a_program_runs() {
    let state = tempfile::tempdir().expect("state dir");
    let (_d, dir) = canonical_tempdir();
    std::fs::write(state.path().join("layouts.json"), crashed_layout(&dir)).expect("write");
    let server = TestServer::start_with_state(state.path());
    let mut c = server.connect();
    let ws = c.wait_workspace(|w| !w.tabs.is_empty());
    let t = leaves(&ws.tabs[0])[0];
    c.type_str(t, "sleep 30\n");
    c.wait_until("the terminal busy", |c| c.busy.get(&t) == Some(&true));
    c.send(&ClientMsg::AnswerHeld {
        term: TerminalId::from(t),
        run: true,
    });
    c.wait_until("the notice", |c| {
        c.notices.iter().any(|n| n.contains("held command waits"))
    });
    let ws = c.wait_workspace(|_| true);
    assert!(
        ws.terminals
            .iter()
            .any(|v| v.id.0 == t && v.held_command.is_some()),
        "still held"
    );
}
