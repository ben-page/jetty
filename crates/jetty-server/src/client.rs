//! Per-client wiring: the shared socket, the reader thread, and the channels
//! between the reader, the router and the session thread.
//!
//! Message paths:
//! - reader → session (`Control`, bounded): `Pace` and `FrameDone` go straight
//!   to the pacer without a router hop. The channel is bounded so a client
//!   that floods acks while not reading its socket only blocks its own reader.
//! - reader → router (`RouterMsg`, unbounded): every other command.
//! - router → session ([`Outbox`], unbounded): views, replies, visibility.
//!   The router never blocks on a slow client. Workspace views and the
//!   Recently closed list are coalesced: a newer one replaces one not yet
//!   written, so a client that reads slowly (or not at all) gets the latest
//!   of each rather than a growing backlog.

use std::io::{self, Read, Write};
use std::sync::Arc;
use std::thread;
use std::time::Instant;

use crossbeam_channel::{Receiver, Sender, bounded, unbounded};
use jetty_core::{TerminalId, WindowId};
use jetty_platform::{Stream, shutdown_stream};
use jetty_protocol::{
    ClientMsg, FrameReader, ServerMsg, SessionView, WorkspaceView, validate_client_msg,
};
use jetty_term::TermState;
use parking_lot::Mutex;

use crate::damage::ClientDamage;
use crate::router::RouterMsg;
use crate::session::Session;

/// Most `Pace`/`FrameDone` messages queued between reader and session.
const CONTROL_QUEUE: usize = 256;

/// A connected socket shared by a client's reader and session threads
/// (`&Stream` is both `Read` and `Write`).
#[derive(Clone)]
pub(crate) struct SharedStream(Arc<Stream>);

impl SharedStream {
    pub(crate) fn new(s: Stream) -> Self {
        Self(Arc::new(s))
    }

    pub(crate) fn get(&self) -> &Stream {
        &self.0
    }

    /// Ends the connection in both directions, waking a blocked reader or
    /// writer. Errors mean the peer is already gone.
    pub(crate) fn shutdown(&self) {
        let _ = shutdown_stream(&self.0);
    }
}

impl Read for SharedStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        (&*self.0).read(buf)
    }
}

impl Write for SharedStream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        (&*self.0).write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        (&*self.0).flush()
    }
}

/// A terminal the client now shows, with the state its session reads.
pub(crate) struct Shown {
    pub(crate) id: TerminalId,
    pub(crate) state: Arc<Mutex<TermState>>,
}

/// What the router sends a session thread.
pub(crate) enum Outgoing {
    /// Write this message now (not paced).
    Msg(ServerMsg),
    /// The terminals now visible; newly visible ones get a full update.
    Show(Vec<Shown>),
    /// Write this last message, then end the session (which closes the
    /// connection). Queued behind every message already sent.
    Close(ServerMsg),
    /// Write whatever [`Latest`] holds now (the newest workspace view and
    /// Recently closed list). At most one is queued at a time.
    Latest,
}

/// The newest workspace view and Recently closed list not yet written.
#[derive(Default)]
pub(crate) struct Latest(Mutex<LatestSlot>);

#[derive(Default)]
struct LatestSlot {
    workspace: Option<WorkspaceView>,
    closed: Option<Vec<SessionView>>,
    /// An [`Outgoing::Latest`] is queued and not yet taken.
    queued: bool,
}

impl Latest {
    /// Takes what is waiting, workspace view first. The next message put
    /// queues a fresh [`Outgoing::Latest`].
    pub(crate) fn take(&self) -> [Option<ServerMsg>; 2] {
        let mut slot = self.0.lock();
        slot.queued = false;
        [
            slot.workspace.take().map(ServerMsg::Workspace),
            slot.closed.take().map(ServerMsg::ClosedSessions),
        ]
    }
}

/// The router's (and the reader's) sending side of a client's session.
#[derive(Clone)]
pub(crate) struct Outbox {
    tx: Sender<Outgoing>,
    latest: Arc<Latest>,
}

/// The session's receiving side of an [`Outbox`].
pub(crate) struct Inbox {
    /// Messages in the order queued.
    pub(crate) rx: Receiver<Outgoing>,
    /// What an [`Outgoing::Latest`] stands for.
    pub(crate) latest: Arc<Latest>,
}

/// A new outbox and the session's end of it.
pub(crate) fn outbox() -> (Outbox, Inbox) {
    let (tx, rx) = unbounded();
    let latest = Arc::new(Latest::default());
    let out = Outbox {
        tx,
        latest: Arc::clone(&latest),
    };
    (out, Inbox { rx, latest })
}

impl Outbox {
    /// Queues `msg`, written in order and unpaced. A workspace view or
    /// Recently closed list replaces one still waiting and is written where
    /// the first of them was queued. Returns false once the session has
    /// ended.
    pub(crate) fn msg(&self, msg: ServerMsg) -> bool {
        let mut slot = self.latest.0.lock();
        match msg {
            ServerMsg::Workspace(v) => slot.workspace = Some(v),
            ServerMsg::ClosedSessions(list) => slot.closed = Some(list),
            other => {
                drop(slot);
                return self.tx.send(Outgoing::Msg(other)).is_ok();
            }
        }
        if slot.queued {
            return true;
        }
        slot.queued = true;
        self.tx.send(Outgoing::Latest).is_ok()
    }

    /// Replaces the visible set (see [`Outgoing::Show`]).
    pub(crate) fn show(&self, list: Vec<Shown>) {
        let _ = self.tx.send(Outgoing::Show(list));
    }

    /// Queues the last message (see [`Outgoing::Close`]).
    pub(crate) fn close(&self, msg: ServerMsg) {
        let _ = self.tx.send(Outgoing::Close(msg));
    }
}

/// Pacing feedback from the reader to the session.
pub(crate) enum Control {
    Pace(f32),
    FrameDone { seq: u64, draw_ms: f32 },
}

/// The router's handle on a client.
pub(crate) struct ClientLink {
    pub(crate) window: WindowId,
    pub(crate) out: Outbox,
    pub(crate) damage: Arc<ClientDamage>,
    pub(crate) stream: SharedStream,
    /// The session thread, so the router can wait for a closing client's last
    /// message to be written before the server exits.
    pub(crate) session: thread::JoinHandle<()>,
}

/// Starts the session and reader threads of a client that completed the
/// handshake, and registers it with the router. `reader` keeps any bytes the
/// client sent after `Hello`.
pub(crate) fn start(
    window: WindowId,
    stream: &SharedStream,
    reader: FrameReader<SharedStream>,
    router: &Sender<RouterMsg>,
    epoch: Instant,
) -> io::Result<()> {
    let (out_tx, inbox) = outbox();
    let (wake_tx, wake_rx) = bounded(1);
    let (ctl_tx, ctl_rx) = bounded(CONTROL_QUEUE);
    let damage = Arc::new(ClientDamage::new(wake_tx));
    let session = Session::new(
        window,
        stream.clone(),
        inbox,
        ctl_rx,
        wake_rx,
        Arc::clone(&damage),
        epoch,
    );
    let session = thread::Builder::new()
        .name(format!("jetty-session-{}", window.get()))
        .spawn(move || session.run())?;
    let link = ClientLink {
        window,
        out: out_tx.clone(),
        damage,
        stream: stream.clone(),
        session,
    };
    if router.send(RouterMsg::Attach(link)).is_err() {
        // The router has ended: the server is exiting.
        stream.shutdown();
        return Ok(());
    }
    let reader_router = router.clone();
    let spawned = thread::Builder::new()
        .name(format!("jetty-client-read-{}", window.get()))
        .spawn(move || read_loop(window, reader, &reader_router, &ctl_tx, &out_tx));
    if let Err(e) = spawned {
        let _ = router.send(RouterMsg::ClientGone(window));
        return Err(e);
    }
    Ok(())
}

/// Reports the client gone when dropped, so even a panicking reader thread
/// lets the router detach the client.
struct GoneOnDrop<'a> {
    window: WindowId,
    router: &'a Sender<RouterMsg>,
}

impl Drop for GoneOnDrop<'_> {
    fn drop(&mut self) {
        let _ = self.router.send(RouterMsg::ClientGone(self.window));
    }
}

/// Decodes and validates client messages until the connection ends, then
/// reports the client gone.
fn read_loop(
    window: WindowId,
    mut reader: FrameReader<SharedStream>,
    router: &Sender<RouterMsg>,
    ctl: &Sender<Control>,
    out: &Outbox,
) {
    let _span = tracing::info_span!("client", window = window.get()).entered();
    let _gone = GoneOnDrop { window, router };
    loop {
        let msg = match reader.read_msg::<ClientMsg>() {
            Ok(Some(m)) => m,
            Ok(None) => break,
            Err(e) => {
                tracing::debug!(error = %e, "client read ended");
                break;
            }
        };
        if let Err(e) = validate_client_msg(&msg) {
            tracing::debug!(error = %e, "invalid client message ignored");
            let notice = ServerMsg::Notice {
                text: format!("ignored an invalid message: {e}"),
            };
            if !out.msg(notice) {
                break;
            }
            continue;
        }
        let delivered = match msg {
            ClientMsg::Pace { refresh_hz } => ctl.send(Control::Pace(refresh_hz)).is_ok(),
            ClientMsg::FrameDone { seq, draw_ms } => {
                ctl.send(Control::FrameDone { seq, draw_ms }).is_ok()
            }
            ClientMsg::Hello { .. } => true,
            other => router.send(RouterMsg::FromClient(window, other)).is_ok(),
        };
        if !delivered {
            break;
        }
    }
}
