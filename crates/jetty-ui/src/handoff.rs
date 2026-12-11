//! A launch's handoff in single window mode (ADR-0031): before it shows a
//! window, `jetty` (and `jetty --new-workspace`, `--attach-workspace`)
//! attaches with `AttachTo::Handoff`. With a window open, the server carries
//! out the request in the window used most recently, raises it with the
//! launch's activation token and answers `HandedOff`: the process exits
//! without a window. With none, the same connection is attached as a normal
//! window and goes on to the app ([`crate::AppOptions::connection`]).
//!
//! It runs on the main thread before eframe starts, so it blocks, for at
//! most [`HANDOFF_WAIT`]: the server is the user's own and answers at once.

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use jetty_config::WindowMode;
use jetty_platform::peer_is_us;
use jetty_protocol::{AttachTo, ClientEnv, HandoffRequest, LaunchSpec};

use crate::conn::{ConnState, Connection, SocketTransport, UiError};
use crate::latency::FrameStamps;

/// How long a launch waits for the server's first answer before it goes on
/// to the window with the connection as it is (a late `HandedOff` then
/// closes that window).
pub const HANDOFF_WAIT: Duration = Duration::from_secs(2);

/// The request a launch hands off in `mode` for `attach`, its command line's
/// attach: in single window mode, a plain launch raises, `--new-workspace`
/// and `--attach-workspace` ask for their workspace. `None` in other modes,
/// and for `--overview` (and the tray's attach), which open as before.
#[must_use]
pub fn handoff_request(mode: WindowMode, attach: &AttachTo) -> Option<HandoffRequest> {
    if mode != WindowMode::Single {
        return None;
    }
    match attach {
        AttachTo::Default => Some(HandoffRequest::Raise),
        // A handoff carries no name: only a window's New Workspace names one,
        // and in single window mode that starts no process.
        AttachTo::NewWorkspace { cwd_from, .. } => Some(HandoffRequest::NewWorkspace {
            cwd_from: *cwd_from,
        }),
        AttachTo::Workspace(id) => Some(HandoffRequest::Workspace(*id)),
        _ => None,
    }
}

/// What a launch's handoff found.
pub enum Handoff {
    /// The server carried out the request in another window: exit without
    /// showing one.
    HandedOff,
    /// No window was open: this connection is attached as a normal window
    /// (or the server refused or is gone, which the window shows as usual).
    Attached(PreConnected),
    /// No server is running, so no window either: connect as usual,
    /// starting one.
    NoServer,
}

/// A connection made before the window, handed to the app in
/// [`crate::AppOptions::connection`].
pub struct PreConnected {
    pub(crate) conn: Connection<SocketTransport>,
    pub(crate) trace: Arc<FrameStamps>,
}

/// Hands `request` off to a running server at the default socket path, with
/// `activation_token` for the raise; `launch` starts the first tab if the
/// connection attaches as a window on a new workspace instead. `env` is this
/// client's session variables, sent with the attach.
/// `latency_trace` turns on the latency split trace for that window.
///
/// # Errors
/// The socket path is unknown, the socket belongs to another user, or a
/// connection thread could not start.
pub fn hand_off(
    request: HandoffRequest,
    activation_token: Option<String>,
    launch: Option<LaunchSpec>,
    env: ClientEnv,
    latency_trace: bool,
) -> Result<Handoff, UiError> {
    let path = jetty_platform::socket_path().map_err(UiError::Connect)?;
    let attach = AttachTo::Handoff {
        request,
        activation_token,
    };
    hand_off_at(&path, attach, launch, env, latency_trace, HANDOFF_WAIT)
}

fn hand_off_at(
    path: &Path,
    attach: AttachTo,
    launch: Option<LaunchSpec>,
    env: ClientEnv,
    latency_trace: bool,
    wait: Duration,
) -> Result<Handoff, UiError> {
    let Ok(stream) = jetty_platform::connect_at(path) else {
        return Ok(Handoff::NoServer);
    };
    if !peer_is_us(&stream) {
        return Err(UiError::UntrustedPeer);
    }
    // The reader wakes this thread after each message; a wake sent between
    // a check and the wait stays in the channel.
    let (wake, woken) = crossbeam_channel::bounded::<()>(1);
    let trace = Arc::new(FrameStamps::new(latency_trace));
    let conn = Connection::traced(
        SocketTransport::new(stream),
        attach,
        launch,
        env,
        Box::new(move || {
            let _ = wake.try_send(());
        }),
        Arc::clone(&trace),
    )?;
    let deadline = Instant::now() + wait;
    loop {
        match conn.state() {
            ConnState::HandedOff => return Ok(Handoff::HandedOff),
            // Still waiting: the handshake, or the attach's first answer.
            ConnState::Connecting => {}
            ConnState::Ready if !conn.has_pending() => {}
            // A window's first message, a refusal, or a gone or
            // incompatible server: the window handles it.
            _ => break,
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() || woken.recv_timeout(left).is_err() {
            tracing::warn!("the server did not answer the handoff in time; opening a window");
            break;
        }
    }
    Ok(Handoff::Attached(PreConnected { conn, trace }))
}

#[cfg(test)]
mod tests {
    use std::thread;

    use jetty_platform::Stream;
    use jetty_protocol::{
        ClientMsg, FrameReader, PROTO_VERSION, ServerMsg, WorkspaceId, WorkspaceSummary, write_msg,
    };

    use super::*;

    /// A one-shot server: reads `Hello` and `Attach`, answers `Welcome` then
    /// `replies`, and returns the attach and the connection (open until
    /// dropped).
    fn serve_once(path: &Path, replies: Vec<ServerMsg>) -> thread::JoinHandle<(AttachTo, Stream)> {
        let listener = jetty_platform::listen_at(path).expect("listen");
        thread::spawn(move || {
            let stream: Stream = jetty_platform::accept(&listener).expect("accept");
            let mut reader = FrameReader::new(&stream);
            let mut read = || reader.read_msg::<ClientMsg>().expect("read").expect("msg");
            assert!(matches!(read(), ClientMsg::Hello { .. }));
            let ClientMsg::Attach { to, .. } = read() else {
                panic!("no Attach");
            };
            let welcome = ServerMsg::Welcome {
                proto: PROTO_VERSION,
                server_version: "0.1.0".into(),
            };
            write_msg(&mut &stream, &welcome).expect("welcome");
            for m in replies {
                write_msg(&mut &stream, &m).expect("reply");
            }
            drop(reader);
            (to, stream)
        })
    }

    fn raise() -> AttachTo {
        AttachTo::Handoff {
            request: HandoffRequest::Raise,
            activation_token: Some("tok".into()),
        }
    }

    const WAIT: Duration = Duration::from_secs(5);

    #[test]
    fn only_single_mode_launches_hand_off() {
        let ws = AttachTo::Workspace(WorkspaceId::from(7));
        let new = AttachTo::NewWorkspace {
            cwd_from: None,
            name: None,
        };
        assert_eq!(
            handoff_request(WindowMode::Single, &AttachTo::Default),
            Some(HandoffRequest::Raise)
        );
        assert_eq!(
            handoff_request(WindowMode::Single, &new),
            Some(HandoffRequest::NewWorkspace { cwd_from: None })
        );
        assert_eq!(
            handoff_request(WindowMode::Single, &ws),
            Some(HandoffRequest::Workspace(WorkspaceId::from(7)))
        );
        // `--overview` opens as before.
        assert_eq!(
            handoff_request(WindowMode::Single, &AttachTo::Overview),
            None
        );
        for mode in [WindowMode::Window, WindowMode::Switcher] {
            for attach in [&AttachTo::Default, &new, &ws] {
                assert_eq!(handoff_request(mode, attach), None, "{mode:?}");
            }
        }
        // The request maps back to the same attach when no window is open.
        for attach in [AttachTo::Default, new, ws] {
            let request = handoff_request(WindowMode::Single, &attach).expect("hands off");
            assert_eq!(request.attach_to(), attach);
        }
    }

    #[test]
    fn no_server_means_no_window_to_hand_to() {
        let dir = tempfile::tempdir().expect("tempdir");
        let r = hand_off_at(
            &dir.path().join("none.sock"),
            raise(),
            None,
            ClientEnv::default(),
            false,
            WAIT,
        );
        assert!(matches!(r, Ok(Handoff::NoServer)));
    }

    #[test]
    fn handed_off_means_exit() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("s.sock");
        let server = serve_once(&path, vec![ServerMsg::HandedOff]);
        let r =
            hand_off_at(&path, raise(), None, ClientEnv::default(), false, WAIT).expect("handoff");
        assert!(matches!(r, Handoff::HandedOff));
        assert_eq!(
            server.join().expect("server").0,
            raise(),
            "the attach it sent"
        );
    }

    #[test]
    fn a_window_reply_keeps_the_connection_for_the_app() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("s.sock");
        let mut summary = WorkspaceSummary::default();
        summary.id = WorkspaceId::from(3);
        summary.name = "w".into();
        let list = vec![summary];
        let server = serve_once(&path, vec![ServerMsg::Workspaces(list.clone())]);
        let r =
            hand_off_at(&path, raise(), None, ClientEnv::default(), false, WAIT).expect("handoff");
        let Handoff::Attached(pre) = r else {
            panic!("expected Attached");
        };
        let (_, _open) = server.join().expect("server");
        assert_eq!(pre.conn.state(), ConnState::Ready);
        // What arrived waits for the app, which wakes once it takes over.
        let (tx, rx) = crossbeam_channel::bounded(1);
        pre.conn.set_repaint(Box::new(move || {
            let _ = tx.try_send(());
        }));
        assert!(rx.try_recv().is_ok(), "set_repaint wakes the app once");
        let got: Vec<ServerMsg> = pre.conn.try_iter().collect();
        assert_eq!(got, vec![ServerMsg::Workspaces(list)]);
    }
}
