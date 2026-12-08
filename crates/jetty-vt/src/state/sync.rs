//! `SyncState`: synchronized updates, which hold the display until the program finishes a frame.

use std::time::{Duration, Instant};

/// How long a synchronized update may hold the display before the host releases it.
pub(crate) const SYNC_TIMEOUT: Duration = Duration::from_secs(1);

/// Whether output is held, and until when.
#[derive(Debug, Default)]
pub(crate) struct SyncState {
    deadline: Option<Instant>,
}

impl SyncState {
    /// Starts holding damage; every begin re-arms the deadline from `now`.
    pub(crate) fn begin(&mut self, now: Instant) {
        self.deadline = Some(now.checked_add(SYNC_TIMEOUT).unwrap_or(now));
    }

    /// Stops holding damage.
    pub(crate) fn end(&mut self) {
        self.deadline = None;
    }

    /// Whether damage is being held back.
    pub(crate) fn holds(&self) -> bool {
        self.deadline.is_some()
    }

    /// When the hold ends by itself.
    pub(crate) fn deadline(&self) -> Option<Instant> {
        self.deadline
    }

    /// Ends the hold now.
    pub(crate) fn flush(&mut self) {
        self.end();
    }
}
