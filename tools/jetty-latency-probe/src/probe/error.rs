//! [`ProbeError`]: why calibration or sampling failed.

use std::io;
use std::sync::Arc;
use std::time::Duration;

use pipewire::spa::buffer::DataType;
use pipewire::spa::param::video::VideoFormat;

use crate::frame::Region;

#[cfg(doc)]
use super::{Probe, ProbeConfig};

/// Why a probe run failed.
#[derive(Debug, thiserror::Error)]
pub enum ProbeError {
    /// A calibration `.` changed nothing on screen.
    #[error("calibration: typing produced no visible change; is the target window focused?")]
    NothingChanged,
    /// The calibration rounds' changed boxes (one per round, in order) don't
    /// all overlap: something else on screen changed while typing.
    #[error(
        "calibration: the rounds changed regions that don't overlap ({}); something else on \
         screen changed while typing",
        list(.0)
    )]
    RoundsDisagree(Vec<Region>),
    /// The calibrated region changed during the quiet check, while nothing
    /// was typed.
    #[error(
        "calibration: region {0} changed while nothing was typed; an animation, blinking cursor \
         or clock in it?"
    )]
    ChangedWithoutTyping(Region),
    /// The calibrated region covers this percentage of the screen.
    #[error("calibration: changed region covers {0:.1}% of the screen (max 5%)")]
    RegionTooLarge(f64),
    /// The frame source failed. Shared, because a failed stream reports the
    /// same error on every later call.
    #[error("frame source")]
    Source(#[source] Arc<SourceError>),
    /// The keyboard failed.
    #[error("keyboard")]
    Keyboard(#[source] KeyboardError),
    /// The cancel flag in [`ProbeConfig::cancel`] was set.
    #[error("cancelled")]
    Cancelled,
    /// This many samples in a row timed out
    /// ([`ProbeConfig::max_consecutive_timeouts`]); typing stopped.
    #[error("target stopped responding: {0} consecutive samples timed out; stopped typing")]
    TargetUnresponsive(usize),
    /// The liveness guard given to [`Probe::sample_while`] reported the
    /// target gone; typing stopped before the next key.
    #[error("target is gone; stopped typing")]
    TargetGone,
}

impl From<SourceError> for ProbeError {
    fn from(e: SourceError) -> Self {
        Self::Source(Arc::new(e))
    }
}

impl From<Arc<SourceError>> for ProbeError {
    fn from(e: Arc<SourceError>) -> Self {
        Self::Source(e)
    }
}

impl From<KeyboardError> for ProbeError {
    fn from(e: KeyboardError) -> Self {
        Self::Keyboard(e)
    }
}

impl ProbeError {
    /// True for a calibration failure after which typing again is safe: every
    /// key showed up in the target, which only failed the stability or size
    /// checks ([`RoundsDisagree`](Self::RoundsDisagree),
    /// [`ChangedWithoutTyping`](Self::ChangedWithoutTyping),
    /// [`RegionTooLarge`](Self::RegionTooLarge)). False for everything else,
    /// in particular [`NothingChanged`](Self::NothingChanged), where the last
    /// key may have gone to another window.
    #[must_use]
    pub fn target_reacted(&self) -> bool {
        matches!(
            self,
            Self::RoundsDisagree(_) | Self::ChangedWithoutTyping(_) | Self::RegionTooLarge(_)
        )
    }
}

/// `a; b; c` for messages.
fn list(regions: &[Region]) -> String {
    regions
        .iter()
        .map(Region::to_string)
        .collect::<Vec<_>>()
        .join("; ")
}

/// Why the screen capture failed.
#[derive(Debug, thiserror::Error)]
pub enum SourceError {
    /// A portal call was cancelled or denied by the user.
    #[error("{context}: the screen-share request was cancelled or denied")]
    PortalDenied {
        /// The step that was refused.
        context: &'static str,
    },
    /// The portal answered with a failure.
    #[error("{context}: the portal refused the request")]
    PortalRefused {
        /// The step that was refused.
        context: &'static str,
    },
    /// No `ScreenCast` portal is on the bus.
    #[error(
        "{context}: no ScreenCast portal found; is xdg-desktop-portal running with a backend \
         such as xdg-desktop-portal-kde?"
    )]
    PortalMissing {
        /// The step that found none.
        context: &'static str,
        /// The portal library's error.
        #[source]
        source: ashpd::Error,
    },
    /// Any other portal failure.
    #[error("{context}")]
    Portal {
        /// The step that failed.
        context: &'static str,
        /// The portal library's error.
        #[source]
        source: ashpd::Error,
    },
    /// The portal returned no stream to capture.
    #[error("the portal returned no screencast stream")]
    NoStream,
    /// The `PipeWire` thread could not be started.
    #[error("spawning the PipeWire thread")]
    SpawnThread(#[source] io::Error),
    /// `PipeWire` set up the stream's main loop and failed.
    #[error("PipeWire setup")]
    Setup(#[source] pipewire::Error),
    /// No video format was agreed within the time allowed.
    #[error("PipeWire negotiated no video format within {0:?}")]
    NoFormat(Duration),
    /// The `PipeWire` thread ended before a format was agreed.
    #[error("the PipeWire thread exited before a video format was negotiated")]
    ThreadExitedEarly,
    /// The `PipeWire` thread ended during capture.
    #[error("the PipeWire capture thread stopped")]
    Stopped,
    /// No frame arrived when one was needed.
    #[error("no frame arrived within {0:?}")]
    NoFrame(Duration),
    /// `PipeWire` reported a stream error (a text message; it has no error
    /// value).
    #[error("PipeWire stream error: {0}")]
    Stream(String),
    /// The stream was disconnected after it had been streaming.
    #[error("the screencast ended (PipeWire stream disconnected)")]
    Disconnected,
    /// The compositor chose a pixel format the probe cannot diff.
    #[error("compositor negotiated unsupported pixel format {0:?}")]
    UnsupportedFormat(VideoFormat),
    /// The compositor offers only DMA-BUF frames.
    #[error("compositor offered only DMA-BUF frames; shared-memory capture unavailable")]
    DmaBufOnly,
    /// A buffer arrived that cannot be mapped.
    #[error("compositor sent an unmapped {0:?} buffer; capture unavailable")]
    Unmapped(DataType),
}

/// Why the virtual keyboard failed.
#[derive(Debug, thiserror::Error)]
pub enum KeyboardError {
    /// Creating the uinput device failed at `context`.
    #[error("{context}{}", uinput_hint(.source))]
    Uinput {
        /// The step that failed.
        context: &'static str,
        /// The operating system's error.
        #[source]
        source: io::Error,
    },
    /// Writing key events failed.
    #[error("writing key events to uinput")]
    Write(#[source] io::Error),
}

/// What to try for a uinput failure of this kind, in parentheses, or nothing.
fn uinput_hint(err: &io::Error) -> &'static str {
    match err.kind() {
        io::ErrorKind::PermissionDenied => {
            " (no write access to /dev/uinput; grant it with a udev rule or ACL, \
             e.g. `setfacl -m u:$USER:rw /dev/uinput`)"
        }
        io::ErrorKind::NotFound => " (is the uinput kernel module loaded? try `modprobe uinput`)",
        _ => "",
    }
}
