//! The accept loop and the per-connection handshake.
//!
//! The accept loop only accepts: each connection gets its own handshake
//! thread, so a silent or slow peer can never delay another client.

use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use crossbeam_channel::Sender;
use jetty_core::WindowId;
use jetty_platform::{Listener, Stream, accept, peer_is_us, set_read_timeout};
use jetty_protocol::{
    ClientMsg, FrameReader, PROTO_VERSION, ServerMsg, validate_client_msg, write_msg,
};

use crate::client::{self, SharedStream};
use crate::router::RouterMsg;

/// A client must complete `Hello` within this time.
pub(crate) const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(2);
/// Pause after a failed `accept` (e.g. out of file descriptors).
const ACCEPT_BACKOFF: Duration = Duration::from_millis(50);
/// This server's version string.
const SERVER_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Accepts connections until `stop` is set and the listener is shut down.
/// Each connection is assigned the next window id.
pub(crate) fn accept_loop(
    listener: &Listener,
    router: &Sender<RouterMsg>,
    stop: &AtomicBool,
    epoch: Instant,
) {
    let _span = tracing::info_span!("accept").entered();
    let mut last_window = 0u64;
    loop {
        let conn = accept(listener);
        if stop.load(Ordering::Acquire) {
            break;
        }
        match conn {
            Ok(stream) => {
                last_window += 1;
                let window = WindowId::from(last_window);
                let router = router.clone();
                let spawned = thread::Builder::new()
                    .name(format!("jetty-hello-{last_window}"))
                    .spawn(move || handshake(window, stream, &router, epoch));
                if let Err(e) = spawned {
                    tracing::warn!(error = %e, "no handshake thread; connection dropped");
                }
            }
            Err(e) => {
                tracing::warn!(error = %e, "accept failed");
                thread::sleep(ACCEPT_BACKOFF);
            }
        }
    }
}

/// Checks the peer, expects `Hello` within [`HANDSHAKE_TIMEOUT`], answers
/// `Welcome` or `Incompatible`, then hands a welcomed client to
/// [`client::start`]. Any failure drops the connection.
fn handshake(window: WindowId, stream: Stream, router: &Sender<RouterMsg>, epoch: Instant) {
    let _span = tracing::info_span!("client", window = window.get()).entered();
    if !peer_is_us(&stream) {
        tracing::warn!("refused a connection from another user");
        return;
    }
    if let Err(e) = set_read_timeout(&stream, Some(HANDSHAKE_TIMEOUT)) {
        tracing::debug!(error = %e, "could not set the handshake timeout");
        return;
    }
    let shared = SharedStream::new(stream);
    let mut reader = FrameReader::new(shared.clone());
    let mut writer = shared.clone();
    let hello = match reader.read_msg::<ClientMsg>() {
        Ok(Some(m)) => m,
        Ok(None) => return,
        Err(e) => {
            tracing::debug!(error = %e, "handshake failed");
            return;
        }
    };
    let ClientMsg::Hello { proto, .. } = &hello else {
        tracing::debug!("first message was not Hello");
        return;
    };
    if let Err(e) = validate_client_msg(&hello) {
        tracing::debug!(error = %e, "invalid Hello");
        return;
    }
    if *proto != PROTO_VERSION {
        tracing::info!(client_proto = proto, "incompatible client");
        let reply = ServerMsg::Incompatible {
            server_proto: PROTO_VERSION,
            server_version: SERVER_VERSION.into(),
        };
        let _ = write_msg(&mut writer, &reply);
        return;
    }
    let welcome = ServerMsg::Welcome {
        proto: PROTO_VERSION,
        server_version: SERVER_VERSION.into(),
    };
    if let Err(e) = write_msg(&mut writer, &welcome) {
        tracing::debug!(error = %e, "could not send Welcome");
        return;
    }
    if let Err(e) = set_read_timeout(shared.get(), None) {
        tracing::debug!(error = %e, "could not clear the handshake timeout");
        return;
    }
    if let Err(e) = client::start(window, &shared, reader, router, epoch) {
        tracing::warn!(error = %e, "could not start client threads");
    }
}
