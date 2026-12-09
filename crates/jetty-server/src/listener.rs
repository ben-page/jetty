//! The accept loop and the per-connection handshake.
//!
//! The accept loop only accepts: each connection gets its own handshake
//! thread, so a silent or slow peer can never delay another client.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use crossbeam_channel::Sender;
use jetty_core::WindowId;
use jetty_platform::{Listener, Stream, accept, peer_is_us, set_read_timeout};
use jetty_protocol::{
    ClientMsg, FrameReader, PROTO_VERSION, ServerMsg, validate_client_msg, write_msg,
};

use crate::client::{self, QueueBudget, SharedStream};
use crate::latency::KeyStamps;
use crate::router::RouterMsg;

/// A client must complete the handshake (`Hello`, then `Attach`) within this
/// time in total, however slowly it sends.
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
    budget: QueueBudget,
    latency: &Arc<KeyStamps>,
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
                let latency = Arc::clone(latency);
                let spawned = thread::Builder::new()
                    .name(format!("jetty-hello-{last_window}"))
                    .spawn(move || handshake(window, stream, &router, epoch, budget, latency));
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
/// `Welcome` or `Incompatible`, expects `Attach` within the same deadline,
/// then hands the client to [`client::start`]. Any failure drops the
/// connection.
fn handshake(
    window: WindowId,
    stream: Stream,
    router: &Sender<RouterMsg>,
    epoch: Instant,
    budget: QueueBudget,
    latency: Arc<KeyStamps>,
) {
    let _span = tracing::info_span!("client", window = window.get()).entered();
    if !peer_is_us(&stream) {
        tracing::warn!("refused a connection from another user");
        return;
    }
    let shared = SharedStream::new(stream);
    // One deadline for the whole handshake: every read, however it is
    // split, ends by then.
    shared.set_deadline(Some(Instant::now() + HANDSHAKE_TIMEOUT));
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
    let (to, launch) = match reader.read_msg::<ClientMsg>() {
        Ok(Some(msg @ ClientMsg::Attach { .. })) => {
            if let Err(e) = validate_client_msg(&msg) {
                tracing::warn!(error = %e, "invalid Attach; closing the connection");
                return;
            }
            let ClientMsg::Attach { to, launch } = msg else {
                return;
            };
            (to, launch)
        }
        Ok(Some(_)) => {
            tracing::debug!("message after Hello was not Attach");
            return;
        }
        Ok(None) => return,
        Err(e) => {
            tracing::debug!(error = %e, "handshake failed waiting for Attach");
            return;
        }
    };
    shared.set_deadline(None);
    if let Err(e) = set_read_timeout(shared.get(), None) {
        tracing::debug!(error = %e, "could not clear the handshake timeout");
        return;
    }
    if let Err(e) = client::start(
        window, to, launch, &shared, reader, router, epoch, budget, latency,
    ) {
        tracing::warn!(error = %e, "could not start client threads");
    }
}
