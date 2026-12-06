//! The scratch terminal: a window's drop-down terminal, started by a toggle,
//! pushed only while shown, kept across detach, and promoted to a tab.

#![allow(clippy::expect_used)]
mod common;

use std::time::Duration;

use common::{TestClient, TestServer, active_terms, attach, canonical_tempdir, scratch_of};
use jetty_protocol::{ClientMsg, TerminalId};

const QUIET: Duration = Duration::from_millis(400);

/// A client whose first terminal sits in a temp dir, and that dir.
fn attach_in_tempdir(server: &TestServer) -> (TestClient, u64, tempfile::TempDir, String) {
    let (mut c, t) = attach(server);
    let (d, dir) = canonical_tempdir();
    let name = dir.rsplit('/').next().expect("folder name").to_owned();
    c.type_str(t, &format!("cd {dir}\n"));
    c.wait_workspace(|w| w.tabs[0].title == name);
    (c, t, d, dir)
}

/// Toggles the scratch terminal and returns its id once the view has it.
fn toggle_and_get(c: &mut TestClient) -> u64 {
    c.send(&ClientMsg::ToggleScratch);
    let ws = c.wait_workspace(|w| w.scratch.is_some());
    scratch_of(&ws).expect("scratch").0
}

#[test]
fn toggle_scratch_starts_it_in_the_focused_terminals_folder() {
    let server = TestServer::start();
    let (mut c, _t, _d, dir) = attach_in_tempdir(&server);
    c.send(&ClientMsg::ToggleScratch);
    let ws = c.wait_workspace(|w| w.scratch.is_some());
    let (s, shown) = scratch_of(&ws).expect("scratch");
    assert!(shown);
    c.type_str(s, "pwd\n");
    c.wait_screen(s, &dir);
}

#[test]
fn scratch_is_pushed_only_while_shown() {
    let server = TestServer::start();
    let (mut c, _t) = attach(&server);
    let s = toggle_and_get(&mut c);
    c.type_str(s, "echo shown-$((40+2))\n");
    c.wait_screen(s, "shown-42");

    c.send(&ClientMsg::ToggleScratch);
    c.wait_workspace(|w| scratch_of(w) == Some((s, false)));
    c.drain_quiet(QUIET);
    let before = c.updates.get(&s).copied().unwrap_or(0);
    c.type_str(s, "echo hidden-$((40+2))\n");
    c.drain_quiet(QUIET);
    assert_eq!(
        c.updates.get(&s).copied().unwrap_or(0),
        before,
        "a hidden scratch was pushed"
    );

    c.send(&ClientMsg::ToggleScratch);
    c.wait_update(s, |u| u.full);
    c.wait_screen(s, "hidden-42");
}

#[test]
fn hidden_scratch_keeps_running_across_detach() {
    let server = TestServer::start();
    let (mut c, _t) = attach(&server);
    let s = toggle_and_get(&mut c);
    c.type_str(s, "echo before-$((40+2))\n");
    c.wait_screen(s, "before-42");
    c.send(&ClientMsg::Detach);
    c.wait_eof();

    let mut c2 = server.connect();
    let ws = c2.wait_workspace(|w| !w.tabs.is_empty());
    assert_eq!(scratch_of(&ws), Some((s, false)));
    c2.send(&ClientMsg::ToggleScratch);
    c2.wait_workspace(|w| scratch_of(w) == Some((s, true)));
    c2.wait_screen(s, "before-42");
}

#[test]
fn promote_scratch_makes_it_a_tab_and_next_toggle_starts_fresh() {
    let server = TestServer::start();
    let (mut c, _t) = attach(&server);
    let s = toggle_and_get(&mut c);
    c.send(&ClientMsg::PromoteScratch);
    let ws = c.wait_workspace(|w| w.scratch.is_none() && w.tabs.len() == 2);
    assert_eq!(active_terms(&ws), vec![s], "the scratch is the active tab");

    let s2 = toggle_and_get(&mut c);
    assert_ne!(s2, s, "a fresh scratch terminal");
}

#[test]
fn scratch_exit_clears_it_from_the_view() {
    let server = TestServer::start();
    let (mut c, t) = attach(&server);
    let s = toggle_and_get(&mut c);
    c.type_str(s, "exit\n");
    let ws = c.wait_workspace(|w| w.scratch.is_none());
    assert!(!c.window_closed && !c.eof, "the window stays open");
    assert_eq!(active_terms(&ws), vec![t]);
}

#[test]
fn scratch_terminal_is_owned_by_its_window_only() {
    let server = TestServer::start();
    let (mut c, _t) = attach(&server);
    let s = toggle_and_get(&mut c);

    let (mut other, own) = attach(&server);
    other.send(&ClientMsg::Input {
        term: TerminalId::from(s),
        bytes: b"echo intruder-$((40+2))\n".to_vec(),
    });
    // The router handles a window's messages in order: once the intruder's
    // own terminal echoes, its input to the scratch terminal was handled.
    other.type_str(own, "echo intruder-own-$((40+2))\n");
    other.wait_screen(own, "intruder-own-42");
    // Our own marker, sent after that, shows the intruder's input was ignored.
    c.type_str(s, "echo owner-$((40+2))\n");
    c.wait_screen(s, "owner-42");
    assert!(!c.screen_text(s).contains("intruder-42"));
}
