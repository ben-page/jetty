//! [`ProbeError`]: why calibration or sampling failed.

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
    /// The frame source failed.
    #[error("frame source: {0}")]
    Source(String),
    /// The keyboard failed.
    #[error("keyboard: {0}")]
    Keyboard(String),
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
