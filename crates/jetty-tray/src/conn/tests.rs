#![allow(clippy::unwrap_used, clippy::expect_used)]

use super::*;
use std::path::{Path, PathBuf};
use std::time::Instant;

use crossbeam_channel::RecvTimeoutError;
use jetty_platform::{accept, connect_at, listen_at, runtime_dir_in, socket_path_in};
use jetty_protocol::{OverviewView, WorkspaceView};
use jetty_server::{AgentEvents, NoAgents, NoContext, QueueBudget, ServerConfig};

/// Every wait: long enough never to fire on a loaded machine.
const WAIT: Duration = Duration::from_secs(10);

/// A socket path in a fresh private runtime directory.
fn socket(dir: &tempfile::TempDir) -> PathBuf {
    // `tempdir` creates 0755; the runtime base must have no group or other bits.
    std::fs::set_permissions(
        dir.path(),
        std::os::unix::fs::PermissionsExt::from_mode(0o700),
    )
    .unwrap();
    socket_path_in(&runtime_dir_in(dir.path()).unwrap())
}

/// A fake server that reads `Hello` and answers with `reply` (or hangs up for `None`).
fn fake_server(sock: &Path, reply: Option<ServerMsg>) -> thread::JoinHandle<ClientMsg> {
    let listener = listen_at(sock).unwrap();
    thread::spawn(move || {
        let s = accept(&listener).unwrap();
        let mut r = FrameReader::new(&s);
        let hello = r.read_msg::<ClientMsg>().unwrap().unwrap();
        if let Some(m) = reply {
            write_msg(&mut &s, &m).unwrap();
        }
        hello
    })
}

#[test]
fn connect_tray_reports_incompatible() {
    let dir = tempfile::tempdir().unwrap();
    let sock = socket(&dir);
    let server = fake_server(
        &sock,
        Some(ServerMsg::Incompatible {
            server_proto: PROTO_VERSION + 1,
            server_version: "99.0".into(),
        }),
    );
    let err = connect_tray(connect_at(&sock).unwrap()).unwrap_err();
    assert!(
        matches!(&err, TrayError::Incompatible { server_proto, server_version }
            if *server_proto == PROTO_VERSION + 1 && server_version == "99.0"),
        "{err:?}"
    );
    assert!(
        matches!(server.join().unwrap(), ClientMsg::Hello { proto, .. } if proto == PROTO_VERSION)
    );

    // A Welcome for another version is incompatible too.
    let dir = tempfile::tempdir().unwrap();
    let sock = socket(&dir);
    let server = fake_server(
        &sock,
        Some(ServerMsg::Welcome {
            proto: PROTO_VERSION - 1,
            server_version: "0.0".into(),
        }),
    );
    let err = connect_tray(connect_at(&sock).unwrap()).unwrap_err();
    assert!(
        matches!(&err, TrayError::Incompatible { server_proto, .. } if *server_proto == PROTO_VERSION - 1),
        "{err:?}"
    );
    server.join().unwrap();

    // A server that hangs up during the handshake.
    let dir = tempfile::tempdir().unwrap();
    let sock = socket(&dir);
    let server = fake_server(&sock, None);
    let err = connect_tray(connect_at(&sock).unwrap()).unwrap_err();
    assert!(matches!(err, TrayError::Handshake(_)), "{err:?}");
    server.join().unwrap();
}

/// A real server on its own thread, on a socket in a temp runtime dir; a message on `stop` ends it.
struct Server {
    _runtime: tempfile::TempDir,
    _state: tempfile::TempDir,
    sock: PathBuf,
    stop: Sender<()>,
    done: Receiver<()>,
}

impl Server {
    fn start() -> Self {
        let runtime = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        let sock = socket(&runtime);
        let listener = listen_at(&sock).unwrap();
        let cfg = ServerConfig {
            shell: vec!["/bin/sh".into()],
            fallback_shells: Vec::new(),
            scrollback: 100,
            kitty_keyboard: true,
            store: Box::new(jetty_persist::JsonSessionStore::new(state.path())),
            spawner: Arc::new(jetty_pty::PtySpawner),
            queue_budget: QueueBudget::default(),
            integration_dir: None,
            shell_integration: false,
            rerun_prompt_timeout: Duration::from_secs(5),
            selection_limit: jetty_server::MAX_SELECTION_BYTES,
            context: Box::new(NoContext),
            status: jetty_core::StatusThresholds::default(),
            agents: Arc::new(NoAgents),
            agent_events: AgentEvents::default(),
            hook_socket: None,
            helper: None,
            latency_trace: false,
            live: crossbeam_channel::never(),
            helper_wanted: false,
        };
        let (stop, stopped) = bounded::<()>(1);
        let (finished, done) = bounded::<()>(1);
        thread::spawn(move || {
            let _ = jetty_server::run_with_shutdown(listener, cfg, stopped);
            let _ = finished.send(());
        });
        Self {
            _runtime: runtime,
            _state: state,
            sock,
            stop,
            done,
        }
    }
}

/// A window attached the ordinary way (a workspace with one shell), read until its workspace arrives.
fn window(sock: &Path) -> (Stream, WorkspaceView) {
    let s = connect_at(sock).unwrap();
    write_msg(
        &mut &s,
        &ClientMsg::Hello {
            proto: PROTO_VERSION,
            client_version: "test".into(),
        },
    )
    .unwrap();
    write_msg(
        &mut &s,
        &ClientMsg::Attach {
            to: AttachTo::Default,
            launch: None,
        },
    )
    .unwrap();
    set_read_timeout(&s, Some(WAIT)).unwrap();
    let mut r = FrameReader::new(&s);
    loop {
        if let ServerMsg::Workspace(w) = r.read_msg::<ServerMsg>().unwrap().unwrap() {
            drop(r);
            return (s, w);
        }
    }
}

#[test]
fn connect_tray_attaches_as_tray() {
    let server = Server::start();
    let (_window, ws) = window(&server.sock);

    let conn = connect_tray(connect_at(&server.sock).unwrap()).unwrap();
    // As the tray it gets the Overview without asking, and never a workspace of its own.
    let deadline = Instant::now() + WAIT;
    let view: OverviewView = loop {
        let left = deadline.saturating_duration_since(Instant::now());
        match conn.incoming.recv_timeout(left).expect("an Overview") {
            ServerMsg::Overview(v) => break v,
            ServerMsg::Workspace(_) => panic!("the tray was attached to a workspace"),
            _ => {}
        }
    };
    assert_eq!(
        view.workspaces.iter().map(|w| w.id).collect::<Vec<_>>(),
        [ws.id],
        "it sees the window's workspace"
    );

    // Detach is a goodbye: the server hangs up on it, and the writer finishes once the senders are gone.
    conn.out.send(ClientMsg::Detach).unwrap();
    drop(conn.out);
    assert_eq!(
        conn.flushed.recv_timeout(WAIT),
        Err(RecvTimeoutError::Disconnected)
    );
    let deadline = Instant::now() + WAIT;
    loop {
        match conn
            .incoming
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
        {
            Ok(_) => {}
            Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) => panic!("the connection did not end"),
        }
    }
    server.stop.send(()).unwrap();
    server.done.recv_timeout(WAIT).expect("the server stops");
}
