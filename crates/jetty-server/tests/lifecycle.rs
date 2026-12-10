//! Recently closed, reopening, quitting and server exit.

mod common;

use std::time::Duration;

use common::{
    ClientOptions, Gate, GatedStore, LIVENESS, TestServer, attach, attach_with, canonical_tempdir,
    leaves, round_trip, send_hello, welcomed,
};
use jetty_platform::{accept, connect_at, listen_at, set_read_timeout};
use jetty_protocol::{
    AttachTo, ClientMsg, FrameReader, LaunchPlace, LaunchSpec, ServerMsg, SessionView, WorkspaceId,
    write_msg,
};
use jetty_server::ExitWaits;

fn closed_with_title<'a>(
    closed: Option<&'a Vec<SessionView>>,
    title: &str,
) -> Option<&'a SessionView> {
    closed.and_then(|v| v.iter().find(|s| s.title == title))
}

#[test]
fn close_tab_records_recently_closed_and_survives_restart() {
    let state = tempfile::tempdir().expect("state dir");
    let mut server = TestServer::start_with_state(state.path());
    let (mut c, _) = attach(&server);
    c.send(&ClientMsg::NewTab { cwd_from: None });
    let ws = c.wait_workspace(|w| w.tabs.len() == 2);
    let t2 = leaves(&ws.tabs[1])[0];
    c.type_str(t2, "printf '\\033]2;keep-%s\\007' $((1+1))\n");
    let ws = c.wait_workspace(|w| w.tabs.len() == 2 && w.tabs[1].title == "keep-2");

    c.send(&ClientMsg::CloseTab { tab: ws.tabs[1].id });
    c.wait_until("closed session", |c| {
        closed_with_title(c.closed.as_ref(), "keep-2").is_some()
    });
    c.send(&ClientMsg::QuitAll);
    c.wait_eof();
    server.wait_exit();

    let restarted = TestServer::start_with_state(state.path());
    let mut c = restarted.connect();
    c.wait_until("closed sessions after restart", |c| {
        closed_with_title(c.closed.as_ref(), "keep-2").is_some()
    });
}

#[test]
fn reopened_profile_session_runs_its_command() {
    let server = TestServer::start();
    let (mut c, _) = attach(&server);
    let mut spec = LaunchSpec::default();
    spec.profile = "Echo".into();
    spec.command = vec!["sh".into(), "-c".into(), "echo profile-ran; exec sh".into()];
    spec.shell_integration = false;
    c.send(&ClientMsg::Launch {
        spec: spec.clone(),
        place: LaunchPlace::NewTab,
    });
    let ws = c.wait_workspace(|w| w.tabs.len() == 2);
    c.wait_screen(leaves(&ws.tabs[1])[0], "profile-ran");

    c.send(&ClientMsg::CloseTab { tab: ws.tabs[1].id });
    c.wait_until("closed profile session", |c| {
        c.closed
            .as_ref()
            .is_some_and(|v| v.iter().any(|s| s.profile.as_deref() == Some("Echo")))
    });
    let rec = c
        .closed
        .as_ref()
        .and_then(|v| v.iter().find(|s| s.profile.as_deref() == Some("Echo")))
        .expect("record")
        .clone();

    c.send(&ClientMsg::ReopenClosed {
        session: rec.id,
        rerun: false,
        launch: Some(spec),
    });
    let ws = c.wait_workspace(|w| w.tabs.len() == 2);
    let reopened = leaves(&ws.tabs[1])[0];
    c.wait_screen(reopened, "profile-ran");
}

#[test]
fn reopen_closed_starts_in_cwd() {
    let server = TestServer::start();
    let (mut c, _) = attach(&server);
    let (_dir, path) = canonical_tempdir();
    c.send(&ClientMsg::NewTab { cwd_from: None });
    let ws = c.wait_workspace(|w| w.tabs.len() == 2);
    let t2 = leaves(&ws.tabs[1])[0];
    c.type_str(
        t2,
        &format!(
            "cd '{path}' && printf '\\033]7;file://localhost%s\\007' \"$PWD\"; printf '\\033]2;rc-%s\\007' $((2+3))\n"
        ),
    );
    let ws = c.wait_workspace(|w| w.tabs.len() == 2 && w.tabs[1].title == "rc-5");

    c.send(&ClientMsg::CloseTab { tab: ws.tabs[1].id });
    c.wait_until("closed session", |c| {
        closed_with_title(c.closed.as_ref(), "rc-5").is_some()
    });
    let rec = closed_with_title(c.closed.as_ref(), "rc-5")
        .expect("record")
        .clone();
    assert_eq!(rec.cwd.as_deref(), Some(path.as_str()));

    c.send(&ClientMsg::ReopenClosed {
        session: rec.id,
        rerun: false,
        launch: None,
    });
    let ws = c.wait_workspace(|w| w.tabs.len() == 2);
    let t3 = leaves(&ws.tabs[1])[0];
    assert_ne!(t3, t2);
    c.type_str(t3, "pwd\n");
    c.wait_screen(t3, &path);
    c.wait_until("record consumed", |c| {
        closed_with_title(c.closed.as_ref(), "rc-5").is_none()
    });
}

#[test]
fn quit_all_ends_server() {
    let mut server = TestServer::start();
    let (mut c, _) = attach(&server);
    let (mut other, _) = attach(&server);
    c.send(&ClientMsg::QuitAll);
    c.wait_eof();
    other.wait_eof();
    server.wait_exit();
    assert!(!server.sock.exists(), "socket file removed on exit");
}

#[test]
fn server_exits_when_no_terminals_and_no_clients() {
    let mut server = TestServer::start();
    let (mut c, t) = attach(&server);
    c.type_str(t, "exit\n");
    // The last terminal ended: its window closes, then the server exits.
    c.wait_eof();
    server.wait_exit();
}

/// `jetty --overview` on a fresh server (after a reboot, say): the empty
/// window keeps the server, with no terminal, until it closes (ADR-0035).
#[test]
fn an_empty_overview_window_keeps_a_server_without_terminals() {
    let mut server = TestServer::start();
    let mut empty = attach_with(&server, AttachTo::Overview);
    round_trip(&mut empty);
    empty.drain_quiet(Duration::from_millis(300));
    assert!(server.running(), "the empty window keeps it");
    assert!(empty.workspace.is_none(), "no stray workspace or shell");
    empty.send(&ClientMsg::Detach);
    empty.wait_eof();
    server.wait_exit();
}

/// The last terminal ends while an empty window shows the Overview: the
/// server stays for that window, then exits when it closes.
#[test]
fn an_empty_window_outlasts_the_last_terminal() {
    let mut server = TestServer::start();
    let (mut c, t) = attach(&server);
    let mut empty = attach_with(&server, AttachTo::Overview);
    round_trip(&mut empty);
    c.type_str(t, "exit\n");
    c.wait_eof();
    empty.drain_quiet(Duration::from_millis(300));
    assert!(server.running(), "the empty window keeps it");
    empty.send(&ClientMsg::Detach);
    empty.wait_eof();
    server.wait_exit();
}

/// Quit and End Everything from an empty window (the tray's Close All… with
/// no window open) still ends the server: the empty window keeps nothing
/// once the server is ending.
#[test]
fn quit_all_from_an_empty_window_ends_the_server() {
    let mut server = TestServer::start();
    let (mut c, _) = attach(&server);
    let mut empty = attach_with(&server, AttachTo::Overview);
    round_trip(&mut empty);
    empty.send(&ClientMsg::QuitAll);
    c.wait_eof();
    server.wait_exit();
}

/// The tray helper alone keeps nothing alive: it has no window to show.
#[test]
fn the_tray_alone_does_not_keep_a_server_without_terminals() {
    let mut server = TestServer::start();
    let _tray = attach_with(&server, AttachTo::Tray);
    server.wait_exit();
}

#[test]
fn server_exits_after_refusing_its_only_client() {
    // As `jetty --attach-workspace N` with no server: the fresh server has
    // no such workspace, refuses the window, and has nothing left to serve.
    let mut server = TestServer::start();
    let mut refused = server.connect_with(ClientOptions {
        attach: AttachTo::Workspace(WorkspaceId::from(999)),
        ..ClientOptions::default()
    });
    refused.wait_until("WindowClosed", |c| c.window_closed);
    refused.wait_eof();
    server.wait_exit();
}

#[test]
fn closing_last_terminal_sends_window_closed() {
    let mut server = TestServer::start();
    let (mut c, t) = attach(&server);
    c.type_str(t, "exit\n");
    c.wait_eof();
    assert!(c.window_closed, "WindowClosed must precede the close");
    server.wait_exit();
}

#[test]
fn quit_all_sends_window_closed() {
    let mut server = TestServer::start();
    let (mut c, _) = attach(&server);
    let (mut other, _) = attach(&server);
    c.send(&ClientMsg::QuitAll);
    c.wait_eof();
    other.wait_eof();
    assert!(c.window_closed && other.window_closed);
    server.wait_exit();
}

#[test]
fn shutdown_signal_ends_everything_and_keeps_the_layout() {
    let (mut server, shutdown) = TestServer::start_with_shutdown();
    let (mut c, t) = attach(&server);
    let (_d, dir) = canonical_tempdir();
    let name = dir.rsplit('/').next().expect("folder name").to_owned();
    // `sh` reports no folder: the server must read it from the OS before
    // the terminal ends.
    c.type_str(t, &format!("cd {dir}\n"));
    c.wait_workspace(|w| w.tabs[0].title == name);

    shutdown.send(()).expect("signal shutdown");
    c.wait_eof();
    assert!(c.window_closed, "WindowClosed must precede the close");
    server.wait_exit();
    assert!(!server.sock.exists(), "socket file removed on exit");

    // The next server restores the workspace (ADR-0034) instead of listing
    // the session in Recently closed.
    let restarted = TestServer::start_with_state(&server.state);
    let (mut c, t) = attach(&restarted);
    c.type_str(t, "pwd\n");
    c.wait_screen(t, &dir);
    c.wait_until("Recently closed", |c| c.closed.is_some());
    assert_eq!(c.closed.as_ref().map(Vec::len), Some(0));
}

#[test]
fn a_dropped_shutdown_sender_is_not_a_shutdown() {
    let (mut server, shutdown) = TestServer::start_with_shutdown();
    drop(shutdown);
    let (mut c, t) = attach(&server);
    c.type_str(t, "echo still-$((40+2))\n");
    c.wait_screen(t, "still-42");
    assert!(!c.window_closed);
    c.send(&ClientMsg::QuitAll);
    c.wait_eof();
    server.wait_exit();
}

#[test]
fn slow_store_does_not_stall_commands() {
    let (store, gate) = GatedStore::new();
    let server = TestServer::start_with_config(|cfg| cfg.store = Box::new(store));
    // Declared after `server`, so it drops first if an assertion fails.
    let _release = gate.release_on_drop();
    let (mut c, _) = attach(&server);
    c.send(&ClientMsg::NewTab { cwd_from: None });
    let ws = c.wait_workspace(|w| w.tabs.len() == 2);
    let t2 = leaves(&ws.tabs[1])[0];
    c.type_str(t2, "printf '\\033]2;slow-%s\\007' $((1+1))\n");
    let ws = c.wait_workspace(|w| w.tabs.len() == 2 && w.tabs[1].title == "slow-2");

    // The save for this close blocks in the store.
    c.send(&ClientMsg::CloseTab { tab: ws.tabs[1].id });
    c.wait_workspace(|w| w.tabs.len() == 1);

    // With a router that saved synchronously, this view would never arrive
    // while the gate is closed.
    c.send(&ClientMsg::NewTab { cwd_from: None });
    c.wait_workspace(|w| w.tabs.len() == 2);

    gate.release();
    common::poll_until("nothing was saved", || !gate.saved().is_empty());
    let saved = gate.saved();
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].len(), 1);
    assert_eq!(saved[0][0].title, "slow-2");
}

#[test]
fn the_gated_store_meets_the_store_contract_once_released() {
    use jetty_core::conformance::{Retention, session_store_conformance};
    // `save` holds until released: that is the fake's purpose, so the suite runs after the release.
    let (store, gate) = GatedStore::new();
    gate.release();
    let mut store = Some(store);
    session_store_conformance(
        || store.take().expect("the suite makes one store"),
        Retention::Discards,
    );
}

/// A store wait no test outlasts: the server stays in its exit until the
/// gate opens.
const HELD: Duration = Duration::from_secs(600);

/// A server held in its exit: its window was closed by `QuitAll`, and its
/// last save is blocked in a closed [`GatedStore`] with a long store wait.
/// Returns once a new connection is no longer welcomed, asserting that the
/// server had not returned by then. Bind `gate.release_on_drop()` after the
/// server, so a failing test lets it exit.
fn held_in_exit() -> (TestServer, Gate) {
    let (store, gate) = GatedStore::new();
    let server = TestServer::start_with_waits(
        |cfg| cfg.store = Box::new(store),
        ExitWaits {
            store: HELD,
            ..ExitWaits::default()
        },
    );
    let (mut c, _) = attach(&server);
    c.send(&ClientMsg::QuitAll);
    c.wait_eof();
    assert!(c.window_closed, "WindowClosed must precede the close");
    common::poll_until("still welcoming windows after QuitAll", || {
        !welcomed(&server.sock)
    });
    assert!(
        server.running(),
        "the server returned with its store closed"
    );
    (server, gate)
}

#[test]
fn no_window_is_welcomed_once_the_server_is_exiting() {
    let (server, gate) = held_in_exit();
    let _release = gate.release_on_drop();
    // Still held, and still refusing.
    assert!(!welcomed(&server.sock));
    assert!(
        server.running(),
        "the server returned with its store closed"
    );
}

#[test]
fn a_new_server_starts_while_the_old_one_finishes() {
    let (mut server, gate) = held_in_exit();
    let _release = gate.release_on_drop();
    // The old server has let go of the socket path (in production its lock
    // orders a new server's bind after this).
    common::poll_until("the old socket file stayed", || !server.sock.exists());
    let new = listen_at(&server.sock).expect("a new server listens on the same path");
    assert!(server.running(), "the old server is still finishing");

    gate.release();
    server.wait_exit();

    assert!(
        server.sock.exists(),
        "the old server removed the new socket file"
    );
    let _c = connect_at(&server.sock).expect("connect to the new server");
    accept(&new).expect("the new listener has the connection");
}

#[test]
fn a_shutdown_stops_listening_before_it_closes_the_windows() {
    // A shutdown records no Recently closed list (ADR-0034): what holds the
    // server in its exit is its save of the layouts.
    let (store, gate) = GatedStore::new();
    let (server, shutdown) = TestServer::start_with_shutdown_and(
        |cfg| cfg.layouts = Box::new(store),
        ExitWaits {
            store: HELD,
            ..ExitWaits::default()
        },
    );
    let _release = gate.release_on_drop();
    let (mut c, _) = attach(&server);
    shutdown.send(()).expect("signal shutdown");
    c.wait_eof();
    assert!(c.window_closed, "WindowClosed must precede the close");
    // The listener went before `WindowClosed` was queued; the server is
    // still held in its last save of the layouts.
    assert!(!server.sock.exists(), "still listening after WindowClosed");
    assert!(!welcomed(&server.sock));
    assert!(
        server.running(),
        "the server returned with its store closed"
    );
    // Queued before `WindowClosed`; the writer thread may start it a moment later.
    common::poll_until("the shutdown's save of the layouts", || {
        gate.layout_saves() == 1
    });
}

/// Its launch gave up or died: a server no client reaches exits on its own,
/// as an idle one does, removing its socket file.
#[test]
fn a_server_no_client_reaches_exits_on_its_own() {
    let mut server = TestServer::start_with_waits(
        |_| {},
        ExitWaits {
            no_client: Duration::ZERO,
            ..ExitWaits::default()
        },
    );
    server.wait_exit();
    assert!(!server.sock.exists(), "socket file removed on exit");
}

/// A window welcomed just before Quit All sends its `Attach` after the
/// server decided to exit: it is closed with `WindowClosed`, not left to
/// end-of-file.
#[test]
fn a_window_welcomed_before_the_exit_decision_is_told_it_is_closed() {
    // A handshake wait no test outlasts: the late window's handshake does
    // not run out while Quit All is handled, however loaded the machine.
    let mut server = TestServer::start_with_waits(
        |_| {},
        ExitWaits {
            handshake: HELD,
            ..ExitWaits::default()
        },
    );
    let (mut c, _) = attach(&server);
    let late = server.raw_stream();
    set_read_timeout(&late, Some(LIVENESS)).expect("timeout");
    send_hello(&late);
    let mut reader = FrameReader::new(&late);
    assert!(
        matches!(
            reader.read_msg::<ServerMsg>(),
            Ok(Some(ServerMsg::Welcome { .. }))
        ),
        "welcomed before the exit decision"
    );

    c.send(&ClientMsg::QuitAll);
    c.wait_eof();
    // The server stopped listening before it closed this window: the
    // decision is made, and the late window's `Attach` comes after it.
    assert!(c.window_closed, "WindowClosed must precede the close");
    write_msg(
        &mut &late,
        &ClientMsg::Attach {
            to: AttachTo::Default,
            launch: None,
            env: Box::default(),
        },
    )
    .expect("send Attach");

    let mut closed = false;
    while let Ok(Some(msg)) = reader.read_msg::<ServerMsg>() {
        if matches!(msg, ServerMsg::WindowClosed) {
            closed = true;
            break;
        }
    }
    assert!(closed, "end-of-file without WindowClosed");
    server.wait_exit();
}
