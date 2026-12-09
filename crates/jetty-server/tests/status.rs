//! Terminal status end to end: program reports (OSC 7501), the capability
//! reply, program notifications to the owning window (with the flood
//! guard), command marks, `MarkSeen` and a program exit, on real shells.

#![allow(clippy::expect_used)]
mod common;

use std::sync::Arc;
use std::time::{Duration, Instant};

use common::{HomeSpawner, TestClient, TestServer, attach, leaves};
use jetty_protocol::{
    AttentionView, ClientMsg, LaunchPlace, LaunchSpec, NotifySourceView, ServerMsg, StatusView,
    TerminalId,
};
use jetty_pty::install_shell_integration;
use jetty_server::ServerConfig;
use tempfile::TempDir;

/// The server's status poll interval (`BUSY_POLL`).
const POLL: Duration = Duration::from_millis(500);

/// A bash server with a temp `HOME` (so bash reads and writes none of the
/// user's files) and shell integration installed (plain `bash` gets it
/// injected), configured by `tweak`.
/// Bind the result in this order so the server ends first.
fn bash_server(tweak: impl FnOnce(&mut ServerConfig)) -> (TempDir, TempDir, TestServer) {
    let scripts = tempfile::tempdir().expect("scripts");
    let dir = install_shell_integration(&scripts.path().join("si")).expect("install");
    let home = tempfile::tempdir().expect("home");
    let path = home.path().to_path_buf();
    let server = TestServer::start_with_config(move |cfg| {
        cfg.spawner = Arc::new(HomeSpawner { home: path });
        cfg.shell = vec!["bash".into()];
        cfg.integration_dir = Some(dir);
        tweak(cfg);
    });
    (scripts, home, server)
}

/// Runs `line` in `t` and waits for a sentinel printed after it.
fn run_and_sync(c: &mut TestClient, t: u64, line: &str, n: u32) {
    c.type_str(t, &format!("{line}; echo SYNC-$((1000+{n}))\r"));
    c.wait_screen(t, &format!("SYNC-{}", 1000 + n));
}

/// Shell text printing `OSC 7501` with `fields`.
fn osc7501(fields: &str) -> String {
    format!(r"printf '\033]7501;{fields}\033\\'")
}

#[test]
fn osc7501_blocked_reaches_tab_status() {
    let server = TestServer::start();
    let (mut c, t) = attach(&server);
    c.type_str(t, &format!("{}\r", osc7501("state=blocked:app=demo")));
    let ws = c.wait_workspace(|w| w.tabs[0].status == StatusView::NeedsYou);
    assert_eq!(ws.terminals[0].id.0, t);
    assert_eq!(ws.terminals[0].status, StatusView::NeedsYou);
    assert_eq!(ws.terminals[0].status_msg, None);
}

#[test]
fn needs_you_count_reaches_every_window() {
    let server = TestServer::start();
    let (mut a, t) = attach(&server);
    a.type_str(t, &format!("{}\r", osc7501("state=blocked:app=demo")));
    a.wait_for("NeedsYou 1", |_, m| {
        matches!(m, ServerMsg::NeedsYou { count: 1 })
    });
    // A window that attaches later is told at once.
    let mut b = server.connect();
    b.wait_until("NeedsYou 1 on attach", |c| c.needs_you == Some(1));
    // The program clears its report (typing does not: only a bell's or a
    // notification's Needs you ends on input), and every window is told.
    a.type_str(t, &format!("{}\r", osc7501("state=clear:app=demo")));
    a.wait_until("NeedsYou 0", |c| c.needs_you == Some(0));
    b.wait_until("NeedsYou 0", |c| c.needs_you == Some(0));
}

/// Two windows on two terminals that both report Needs you: window `a`
/// (with both tabs), a second window `b`, and the second tab's terminal and
/// id. Both have been told the count is 2.
fn two_needing_you(server: &TestServer) -> (TestClient, TestClient, u64, jetty_protocol::TabId) {
    let (mut a, t1) = attach(server);
    a.send(&ClientMsg::NewTab { cwd_from: None });
    let ws = a.wait_workspace(|w| w.tabs.len() == 2);
    let second = ws.tabs[1].clone();
    let t2 = leaves(&second)[0];
    for t in [t1, t2] {
        a.type_str(t, &format!("{}\r", osc7501("state=blocked:app=demo")));
    }
    a.wait_until("NeedsYou 2", |c| c.needs_you == Some(2));
    let mut b = server.connect();
    b.wait_until("NeedsYou 2 on attach", |c| c.needs_you == Some(2));
    (a, b, t2, second.id)
}

#[test]
fn muting_a_needs_you_terminal_updates_every_windows_count() {
    let server = TestServer::start();
    let (mut a, mut b, t2, _) = two_needing_you(&server);
    let set = |attention| ClientMsg::SetAttention {
        term: TerminalId::from(t2),
        attention,
    };
    b.send(&set(AttentionView::Muted));
    a.wait_until("NeedsYou 1", |c| c.needs_you == Some(1));
    b.wait_until("NeedsYou 1", |c| c.needs_you == Some(1));
    b.send(&set(AttentionView::Watched));
    a.wait_until("NeedsYou 2 again", |c| c.needs_you == Some(2));
    b.wait_until("NeedsYou 2 again", |c| c.needs_you == Some(2));
}

#[test]
fn closing_a_needs_you_terminal_updates_every_windows_count() {
    let server = TestServer::start();
    let (mut a, mut b, _, tab) = two_needing_you(&server);
    b.send(&ClientMsg::CloseTab { tab });
    a.wait_until("NeedsYou 1", |c| c.needs_you == Some(1));
    b.wait_until("NeedsYou 1", |c| c.needs_you == Some(1));
}

#[test]
fn capability_query_is_answered_in_band() {
    let (_scripts, _home, server) = bash_server(|c| c.shell = vec!["bash".into(), "--norc".into()]);
    let (mut c, t) = attach(&server);
    c.type_str(
        t,
        "printf '\\033]7501;?\\033\\\\'; read -rs -t 2 -d '\\\\' r; printf '%q\\n' \"$r\"\r",
    );
    // bash read the reply (up to its final `\`) from its own terminal.
    c.wait_screen(t, r"$'\E]7501;?\E'");
}

#[test]
fn program_notification_reaches_its_window_once_per_event() {
    let server = TestServer::start();
    let (mut a, t) = attach(&server);
    let (mut b, _) = attach(&server);
    let one = r"printf '\033]777;notify;T;B\a'";
    run_and_sync(&mut a, t, &format!("{one}; {one}"), 1);
    a.wait_until("two notifications", |c| c.notifications.len() >= 2);
    a.drain_quiet(POLL);
    assert_eq!(a.notifications.len(), 2, "{:?}", a.notifications);
    for n in &a.notifications {
        assert_eq!(n.term.0, t);
        assert_eq!(n.source, NotifySourceView::Osc777);
        assert_eq!(n.title.as_deref(), Some("T"));
        assert_eq!(n.body, "B");
    }

    // A burst of 20 from another terminal: 10 reach the window (D17).
    a.send(&ClientMsg::NewTab { cwd_from: None });
    let ws = a.wait_workspace(|w| w.tabs.len() == 2);
    let t2 = leaves(&ws.tabs[1])[0];
    let burst = format!("i=0; while [ $i -lt 20 ]; do {one}; i=$((i+1)); done");
    run_and_sync(&mut a, t2, &burst, 2);
    let from_t2 = |c: &TestClient| c.notifications.iter().filter(|n| n.term.0 == t2).count();
    a.wait_until("ten notifications", |c| from_t2(c) >= 10);
    a.drain_quiet(2 * POLL);
    assert_eq!(from_t2(&a), 10);

    b.drain_quiet(POLL);
    assert!(b.notifications.is_empty(), "{:?}", b.notifications);
}

#[test]
fn long_command_marks_reach_working_then_done() {
    let (_scripts, _home, server) = bash_server(|c| c.status.long_running = Duration::from_secs(1));
    let (mut c, t) = attach(&server);
    c.type_str(t, "sleep 2\r");
    c.wait_workspace(|w| w.tabs[0].status == StatusView::Working);
    let ws = c.wait_workspace(|w| w.tabs[0].status == StatusView::Done);
    assert_eq!(ws.terminals[0].status, StatusView::Done);
}

#[test]
fn mark_seen_clears_done_for_owner_only() {
    let server = TestServer::start();
    let (mut a, t) = attach(&server);
    a.type_str(t, &format!("{}\r", osc7501("state=done")));
    a.wait_workspace(|w| w.tabs[0].status == StatusView::Done);

    // Another window (its own connection) cannot mark `t` seen.
    let (mut b, tb) = attach(&server);
    b.send(&ClientMsg::MarkSeen {
        term: TerminalId::from(t),
    });
    // The router handles b's messages in order: once b's next input has
    // run, its MarkSeen has been applied.
    run_and_sync(&mut b, tb, "true", 1);
    a.drain_quiet(POLL);
    let ws = a.workspace.clone().expect("workspace");
    assert_eq!(ws.tabs[0].status, StatusView::Done);
    assert!(
        !b.workspace
            .expect("b's workspace")
            .terminals
            .iter()
            .any(|v| v.id.0 == t)
    );

    a.send(&ClientMsg::MarkSeen {
        term: TerminalId::from(t),
    });
    let ws = a.wait_workspace(|w| w.tabs[0].status == StatusView::Idle);
    assert_eq!(ws.terminals[0].status, StatusView::Idle);
}

#[test]
fn program_exit_drops_working() {
    let server = TestServer::start();
    let (mut c, t) = attach(&server);
    let program = r#"sh -c 'printf "\033]7501;state=working\033\\\\"; sleep 1'"#;
    c.type_str(t, &format!("{program}; echo EXIT-$((2+3))\r"));
    c.wait_workspace(|w| w.tabs[0].status == StatusView::Working);
    c.wait_screen(t, "EXIT-5");
    let back = Instant::now();
    c.wait_workspace(|w| w.tabs[0].status == StatusView::Idle);
    // Two polls, plus slack for a loaded machine.
    let limit = 2 * POLL + Duration::from_secs(2);
    assert!(back.elapsed() < limit, "took {:?}", back.elapsed());
}

/// R22: a profile's command starts through the login shell, which `exec`s it,
/// so its foreground pid is the shell's for life; it still counts as a
/// program in the foreground, and its bell in a hidden tab raises Needs you
/// (D11).
#[test]
fn profile_command_bell_in_hidden_tab_needs_you() {
    let server = TestServer::start();
    let (mut c, _) = attach(&server);
    let mut spec = LaunchSpec::default();
    spec.command = vec![
        "sh".into(),
        "-c".into(),
        r#"sleep 2; printf "\a"; sleep 5"#.into(),
    ];
    c.send(&ClientMsg::Launch {
        spec,
        place: LaunchPlace::NewTab,
    });
    c.wait_workspace(|w| w.tabs.len() == 2);
    c.send(&ClientMsg::SelectTab { index: 0 });
    let ws = c.wait_workspace(|w| {
        w.tabs.len() == 2 && w.active_tab == 0 && w.tabs[1].status == StatusView::NeedsYou
    });
    assert_eq!(ws.tabs[0].status, StatusView::Idle);
}
