//! Hostile or broken peers: silent and stuck clients, oversized values,
//! protocol mismatch.

mod common;

use std::io::Read;
use std::time::{Duration, Instant};

use common::{ClientOptions, LIVENESS, TestServer, attach, leaves};
use jetty_platform::set_read_timeout;
use jetty_protocol::{ClientMsg, FrameReader, PROTO_VERSION, ServerMsg, TerminalId, write_msg};

#[test]
fn silent_client_does_not_block_others() {
    let server = TestServer::start();

    // Connected but never says Hello.
    let silent = server.raw_stream();
    let started = Instant::now();
    let (mut c, t) = attach(&server);
    let took = started.elapsed();
    // Handshakes run off the accept loop: this one completes well before the
    // silent client's 2 s handshake timeout.
    assert!(took < Duration::from_millis(1500), "attach took {took:?}");

    // Attached but never reads: its session thread stalls on its own socket.
    let stuck = server.connect_with(ClientOptions {
        read: false,
        ..ClientOptions::default()
    });
    let stuck_ws = stuck.workspace.clone().expect("stuck workspace");
    stuck.type_str(leaves(&stuck_ws.tabs[0])[0], "yes\n");

    c.type_str(t, "echo alive$((2*2))\n");
    c.wait_screen(t, "alive4");
    c.send(&ClientMsg::NewTab { cwd_from: None });
    c.wait_workspace(|w| w.tabs.len() == 2);

    // The silent client is dropped after the handshake timeout.
    set_read_timeout(&silent, Some(LIVENESS)).expect("timeout");
    let mut buf = [0u8; 1];
    let n = (&silent).read(&mut buf).expect("closed, not timed out");
    assert_eq!(n, 0);
}

#[test]
fn oversized_resize_rejected_not_applied() {
    let server = TestServer::start();
    let (mut c, t) = attach(&server);
    c.wait_until("first update", |c| c.size_of(t).is_some());
    assert_eq!(c.size_of(t), Some((80, 24)));

    c.send(&ClientMsg::Resize {
        term: TerminalId::from(t),
        cols: 5000,
        rows: 24,
    });
    c.wait_until("notice", |c| !c.notices.is_empty());
    // The connection is kept and the size unchanged.
    c.type_str(t, "echo $((300+33))\n");
    c.wait_screen(t, "333");
    assert_eq!(c.size_of(t), Some((80, 24)));

    c.send(&ClientMsg::Resize {
        term: TerminalId::from(t),
        cols: 100,
        rows: 30,
    });
    c.wait_update(t, |u| u.cols == 100 && u.rows == 30);
}

#[test]
fn incompatible_proto_gets_incompatible() {
    let server = TestServer::start();
    let s = server.raw_stream();
    let hello = ClientMsg::Hello {
        proto: PROTO_VERSION + 1,
        client_version: "future".into(),
    };
    write_msg(&mut &s, &hello).expect("send");
    set_read_timeout(&s, Some(LIVENESS)).expect("timeout");
    let mut reader = FrameReader::new(&s);
    match reader.read_msg::<ServerMsg>().expect("read") {
        Some(ServerMsg::Incompatible { server_proto, .. }) => {
            assert_eq!(server_proto, PROTO_VERSION);
        }
        other => panic!("expected Incompatible, got {other:?}"),
    }
    assert!(
        reader.read_msg::<ServerMsg>().expect("eof").is_none(),
        "connection closed after Incompatible"
    );
    // Nothing was attached for it.
    let (c, _) = attach(&server);
    assert_eq!(
        c.workspace.as_ref().map(|w| w.name.as_str()),
        Some("workspace-1")
    );
}
