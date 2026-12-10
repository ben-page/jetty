#![allow(clippy::unwrap_used, clippy::expect_used)]

use super::*;
use std::io::Write;
use std::path::{Path, PathBuf};

use crossbeam_channel::RecvTimeoutError;
use jetty_platform::{accept, connect_at, listen_at, runtime_dir_in, socket_path_in};
use jetty_protocol::{ClientEnv, OverviewView};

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

/// A fake server that reads the client's handshake (`Hello`, then `Attach`) and answers with `reply` (or hangs up
/// for `None`). It returns the `Hello`.
fn fake_server(sock: &Path, reply: Option<ServerMsg>) -> thread::JoinHandle<ClientMsg> {
    fake_server_then(sock, reply, |_| {})
}

/// As [`fake_server`], then `then` runs on the socket (it may send more), and the socket closes.
///
/// The whole handshake is read before anything is written or the socket closes: closed with the client's `Attach`
/// not yet written, the client's write fails (a broken pipe) before it reads the reply.
fn fake_server_then(
    sock: &Path,
    reply: Option<ServerMsg>,
    then: impl FnOnce(&Stream) + Send + 'static,
) -> thread::JoinHandle<ClientMsg> {
    let listener = listen_at(sock).unwrap();
    thread::spawn(move || {
        let s = accept(&listener).unwrap();
        let mut r = FrameReader::new(&s);
        let hello = r.read_msg::<ClientMsg>().unwrap().unwrap();
        let attach = r.read_msg::<ClientMsg>().unwrap().unwrap();
        assert!(
            matches!(
                attach,
                ClientMsg::Attach {
                    to: AttachTo::Tray,
                    launch: None,
                    ref env
                } if **env == ClientEnv::default()
            ),
            "{attach:?}"
        );
        if let Some(m) = reply {
            write_msg(&mut &s, &m).unwrap();
        }
        then(&s);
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

/// A server that refused and closed before the tray wrote its handshake (one that does not wait for it): the
/// tray's write fails, and it still reports the refusal queued for it, not a hang-up.
#[test]
fn a_refusal_is_reported_when_the_server_closed_before_the_handshake_was_written() {
    let dir = tempfile::tempdir().unwrap();
    let sock = socket(&dir);
    let listener = listen_at(&sock).unwrap();
    let client = connect_at(&sock).unwrap();
    let server = accept(&listener).unwrap();
    write_msg(
        &mut &server,
        &ServerMsg::Incompatible {
            server_proto: PROTO_VERSION + 1,
            server_version: "99.0".into(),
        },
    )
    .unwrap();
    drop(server);
    let err = connect_tray(client).unwrap_err();
    assert!(
        matches!(&err, TrayError::Incompatible { server_proto, server_version }
            if *server_proto == PROTO_VERSION + 1 && server_version == "99.0"),
        "{err:?}"
    );

    // With no reply queued, the failed write is a hang-up.
    let dir = tempfile::tempdir().unwrap();
    let sock = socket(&dir);
    let listener = listen_at(&sock).unwrap();
    let client = connect_at(&sock).unwrap();
    drop(accept(&listener).unwrap());
    let err = connect_tray(client).unwrap_err();
    assert!(
        matches!(err, TrayError::Handshake(m) if m == HUNG_UP),
        "{err:?}"
    );
}

fn welcome() -> ServerMsg {
    ServerMsg::Welcome {
        proto: PROTO_VERSION,
        server_version: "0.0".into(),
    }
}

/// Connects to a server that sends a Welcome and then `then`; returns how the reader said it ended, after
/// `incoming` closed, and the messages that came through.
fn read_end_after(
    then: impl FnOnce(&Stream) + Send + 'static,
) -> (Option<ReadEnd>, Vec<ServerMsg>) {
    let dir = tempfile::tempdir().unwrap();
    let sock = socket(&dir);
    let server = fake_server_then(&sock, Some(welcome()), then);
    let conn = connect_tray(connect_at(&sock).unwrap()).unwrap();
    let mut got = Vec::new();
    loop {
        match conn.incoming.recv_timeout(WAIT) {
            Ok(m) => got.push(m),
            Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) => panic!("the connection did not end"),
        }
    }
    server.join().unwrap();
    (conn.read_end.try_recv().ok(), got)
}

/// A frame whose length prefix is `claimed` and whose body is `body` (which may be shorter).
fn raw_frame(claimed: u32, body: &[u8]) -> Vec<u8> {
    let mut f = claimed.to_le_bytes().to_vec();
    f.extend_from_slice(body);
    f
}

#[test]
fn a_refused_server_message_is_told_apart_from_a_hang_up() {
    // A clean end of stream.
    let (end, got) = read_end_after(|_| {});
    assert_eq!((end, got.len()), (Some(ReadEnd::Closed), 0));
    // A valid message, then the end: the message still arrives first.
    let (end, got) = read_end_after(|s| write_msg(&mut &*s, &ServerMsg::WindowClosed).unwrap());
    assert_eq!(end, Some(ReadEnd::Closed));
    assert!(
        matches!(got.as_slice(), [ServerMsg::WindowClosed]),
        "{got:?}"
    );
    // A socket that dies in the middle of a frame.
    let (end, _) = read_end_after(|s| {
        (&*s).write_all(&raw_frame(10, &[1, 2, 3])).unwrap();
    });
    assert_eq!(
        end,
        Some(ReadEnd::Closed),
        "a broken connection is not a refusal"
    );
    // Bytes that do not decode.
    let (end, got) = read_end_after(|s| {
        (&*s).write_all(&raw_frame(3, &[0xff, 0xff, 0xff])).unwrap();
    });
    assert_eq!(end, Some(ReadEnd::Refused));
    assert!(got.is_empty(), "{got:?}");
    // A message that fails validation (a workspace name past the cap).
    let (end, got) = read_end_after(|s| {
        let mut view = OverviewView::default();
        let mut w = jetty_protocol::OverviewWorkspace::default();
        w.name = "x".repeat(10_000);
        view.workspaces.push(w);
        write_msg(&mut &*s, &ServerMsg::Overview(view)).unwrap();
    });
    assert_eq!(end, Some(ReadEnd::Refused));
    assert!(got.is_empty(), "the refused message is not queued: {got:?}");
}

#[test]
fn connect_tray_sends_hello_then_attach() {
    let dir = tempfile::tempdir().unwrap();
    let sock = socket(&dir);
    let listener = listen_at(&sock).unwrap();
    let server = thread::spawn(move || {
        let s = accept(&listener).unwrap();
        let mut r = FrameReader::new(&s);
        let hello = r.read_msg::<ClientMsg>().unwrap().unwrap();
        write_msg(&mut &s, &welcome()).unwrap();
        let attach = r.read_msg::<ClientMsg>().unwrap().unwrap();
        (hello, attach)
    });
    let _conn = connect_tray(connect_at(&sock).unwrap()).unwrap();
    let (hello, attach) = server.join().unwrap();
    assert!(matches!(hello, ClientMsg::Hello { proto, .. } if proto == PROTO_VERSION));
    assert!(
        matches!(
            attach,
            ClientMsg::Attach {
                to: AttachTo::Tray,
                launch: None,
                ref env
            } if **env == ClientEnv::default()
        ),
        "{attach:?}"
    );
}
