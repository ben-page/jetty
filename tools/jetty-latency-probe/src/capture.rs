//! Adapter: screen capture through the xdg-desktop-portal `ScreenCast`
//! interface and `PipeWire`, implementing [`FrameSource`].
//!
//! [`PortalCapture::open`] asks the portal for a monitor (showing the share
//! dialog unless a saved restore token lets the portal skip it), saves the new
//! restore token, and starts a `PipeWire` thread that copies every
//! shared-memory frame into a [`Frame`] and sends it over a bounded channel.
//!
//! Timestamps: `captured_at` is `Instant::now()` when the buffer reaches our
//! `process` callback, so latency includes `PipeWire` delivery to this
//! process. Follow-up: use the buffer's presentation timestamp (`spa_meta_header`
//! PTS, `CLOCK_MONOTONIC`) to exclude that delivery delay; it is the same for
//! every target, so comparisons are fair without it.

mod queue;
mod stream;

use std::os::fd::OwnedFd;
use std::thread::{self, JoinHandle};
use std::time::Duration;

use ashpd::desktop::screencast::{CursorMode, Screencast, SelectSourcesOptions, SourceType};
use ashpd::desktop::{PersistMode, ResponseError, Session};
use crossbeam_channel::RecvTimeoutError;
use futures_lite::future::block_on;
use pipewire as pw;

use crate::frame::Frame;
use crate::probe::{FrameSource, ProbeError};
use crate::token;

use queue::FrameQueue;
use stream::{READY_TIMEOUT, StreamArgs};

/// How long [`Drop`] waits for the portal to acknowledge closing the session.
const CLOSE_TIMEOUT: Duration = Duration::from_secs(2);

/// A live screencast of one monitor, delivering frames as [`FrameSource`].
///
/// Frames are copied out of shared memory (DMA-BUF-only compositors are
/// reported as an error). The channel from the `PipeWire` thread holds 4
/// frames; when the probe falls behind, the *oldest* frame is dropped so the
/// newest is never lost.
///
/// [`FrameSource::current`] on an idle screen returns a copy of the newest
/// frame seen earlier, because the compositor sends frames only on change.
///
/// Dropping it stops the `PipeWire` thread (joining it) and closes the portal
/// session, which ends the screencast.
pub struct PortalCapture {
    frames: FrameQueue,
    screen_size: (u32, u32),
    rate_hz: Option<f64>,
    quit: pw::channel::Sender<()>,
    thread: Option<JoinHandle<()>>,
    /// Keeps the portal session open; closed in `Drop`.
    session: Option<Session<Screencast>>,
    token_error: Option<String>,
}

/// What the portal handshake yields.
struct Portal {
    session: Session<Screencast>,
    node_id: u32,
    fd: OwnedFd,
    restore_token: Option<String>,
}

impl PortalCapture {
    /// Starts a screencast of one monitor (cursor hidden).
    ///
    /// Passes the saved restore token, if any, so the portal can skip its
    /// dialog; asks for a token that persists until revoked and saves the
    /// one returned. Blocks until the user has answered the dialog and the
    /// stream format is negotiated (at most 10 s after the dialog).
    ///
    /// # Errors
    /// [`ProbeError::Source`] if the portal is unavailable, the user cancels
    /// or denies the dialog, `PipeWire` setup fails, or no format is
    /// negotiated in time.
    pub fn open() -> Result<Self, ProbeError> {
        let saved = token::load_token();
        let portal = block_on(start_portal(saved.as_deref()))?;

        let token_error = portal.restore_token.as_deref().and_then(|t| {
            token::save_token(t)
                .err()
                .map(|e| format!("saving the restore token: {e}"))
        });

        let (frames_tx, frames) = queue::channel();
        let (ready_tx, ready_rx) = crossbeam_channel::bounded(1);
        let (quit, quit_rx) = pw::channel::channel();
        let args = StreamArgs {
            fd: portal.fd,
            node_id: portal.node_id,
            frames: frames_tx,
            ready: ready_tx,
            quit: quit_rx,
        };
        let spawned = thread::Builder::new()
            .name("latency-probe-pipewire".to_owned())
            .spawn(move || stream::run(args));
        let mut capture = Self {
            frames,
            screen_size: (0, 0),
            rate_hz: None,
            quit,
            thread: None,
            session: Some(portal.session),
            token_error,
        };
        // From here on, an early return drops `capture`, which closes the
        // session and stops the thread.
        capture.thread = Some(
            spawned
                .map_err(|e| ProbeError::Source(format!("spawning the PipeWire thread: {e}")))?,
        );
        let negotiated = match ready_rx.recv_timeout(READY_TIMEOUT) {
            Ok(result) => result?,
            Err(RecvTimeoutError::Timeout) => {
                return Err(ProbeError::Source(format!(
                    "PipeWire negotiated no video format within {READY_TIMEOUT:?}"
                )));
            }
            Err(RecvTimeoutError::Disconnected) => {
                return Err(ProbeError::Source(
                    "the PipeWire thread exited before a video format was negotiated".to_owned(),
                ));
            }
        };
        capture.screen_size = negotiated.size;
        capture.rate_hz = negotiated.rate_hz;
        Ok(capture)
    }

    /// Frame size in pixels as first negotiated (later frames carry their own
    /// size, should the monitor mode change).
    #[must_use]
    pub fn screen_size(&self) -> (u32, u32) {
        self.screen_size
    }

    /// The frame rate the compositor paces the stream by, in Hz, as first
    /// negotiated (the `PipeWire` format's max frame rate, else its fixed
    /// frame rate); `None` if the compositor didn't say. On `KWin` (2026-12) it
    /// reported the monitor's refresh rate (120 Hz), which is the rate
    /// `--refresh-hz` should match; other compositors may differ.
    #[must_use]
    pub fn max_framerate_hz(&self) -> Option<f64> {
        self.rate_hz
    }

    /// Why the portal's new restore token could not be saved, if it couldn't.
    /// Capture works regardless; the next run will show the dialog again.
    #[must_use]
    pub fn restore_token_error(&self) -> Option<&str> {
        self.token_error.as_deref()
    }
}

impl FrameSource for PortalCapture {
    fn next_frame(&mut self, timeout: Duration) -> Result<Option<Frame>, ProbeError> {
        self.frames.next_frame(timeout)
    }

    fn current(&mut self, timeout: Duration) -> Result<Frame, ProbeError> {
        self.frames.current(timeout)
    }

    fn evicted_frames(&self) -> u64 {
        self.frames.evicted()
    }
}

impl Drop for PortalCapture {
    fn drop(&mut self) {
        // Fails only if the thread is already gone (receiver dropped).
        let _ = self.quit.send(());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        if let Some(session) = self.session.take() {
            close_session(session);
        }
    }
}

/// Closes the portal session, waiting at most [`CLOSE_TIMEOUT`] so a wedged
/// D-Bus peer can't hang the drop. If it times out, the helper thread is left
/// behind; the portal also closes the session when this process exits.
fn close_session(session: Session<Screencast>) {
    let (done_tx, done_rx) = crossbeam_channel::bounded(1);
    let spawned = thread::Builder::new()
        .name("latency-probe-portal-close".to_owned())
        .spawn(move || {
            let _ = block_on(session.close());
            let _ = done_tx.send(());
        });
    if spawned.is_ok() {
        let _ = done_rx.recv_timeout(CLOSE_TIMEOUT);
    }
}

/// The portal handshake: session, source selection, start, `PipeWire` fd.
/// Closes the session again if a later step fails.
async fn start_portal(restore_token: Option<&str>) -> Result<Portal, ProbeError> {
    let proxy = Screencast::new()
        .await
        .map_err(|e| portal_error("connecting to the ScreenCast portal", e))?;
    let session = proxy
        .create_session(ashpd::desktop::CreateSessionOptions::default())
        .await
        .map_err(|e| portal_error("creating a screencast session", e))?;
    match negotiate(&proxy, &session, restore_token).await {
        Ok((node_id, fd, restore_token)) => Ok(Portal {
            session,
            node_id,
            fd,
            restore_token,
        }),
        Err(e) => {
            let _ = session.close().await;
            Err(e)
        }
    }
}

/// Selects one monitor, starts the cast and opens the `PipeWire` remote.
async fn negotiate(
    proxy: &Screencast,
    session: &Session<Screencast>,
    restore_token: Option<&str>,
) -> Result<(u32, OwnedFd, Option<String>), ProbeError> {
    let options = SelectSourcesOptions::default()
        .set_cursor_mode(CursorMode::HIDDEN)
        .set_sources(SourceType::MONITOR)
        .set_multiple(false)
        .set_persist_mode(PersistMode::ExplicitlyRevoked)
        .set_restore_token(restore_token);
    proxy
        .select_sources(session, options)
        .await
        .and_then(|request| request.response())
        .map_err(|e| portal_error("selecting the monitor to capture", e))?;
    let streams = proxy
        .start(
            session,
            None,
            ashpd::desktop::screencast::StartCastOptions::default(),
        )
        .await
        .and_then(|request| request.response())
        .map_err(|e| portal_error("starting the screencast", e))?;
    let node_id = streams
        .streams()
        .first()
        .map(ashpd::desktop::screencast::Stream::pipe_wire_node_id)
        .ok_or_else(|| ProbeError::Source("the portal returned no screencast stream".to_owned()))?;
    let restore_token = streams.restore_token().map(str::to_owned);
    let fd = proxy
        .open_pipe_wire_remote(
            session,
            ashpd::desktop::screencast::OpenPipeWireRemoteOptions::default(),
        )
        .await
        .map_err(|e| portal_error("opening the PipeWire remote", e))?;
    Ok((node_id, fd, restore_token))
}

/// Maps a portal error to [`ProbeError::Source`] with context and a hint.
fn portal_error(context: &str, err: ashpd::Error) -> ProbeError {
    let msg = match err {
        ashpd::Error::Response(ResponseError::Cancelled) => {
            format!("{context}: the screen-share request was cancelled or denied")
        }
        ashpd::Error::Response(ResponseError::Other) => {
            format!("{context}: the portal refused the request")
        }
        ashpd::Error::PortalNotFound(_) => format!(
            "{context}: no ScreenCast portal found; is xdg-desktop-portal running with a \
             backend such as xdg-desktop-portal-kde?"
        ),
        other => format!("{context}: {other}"),
    };
    ProbeError::Source(msg)
}
