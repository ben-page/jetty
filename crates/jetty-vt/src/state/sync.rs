//! `SyncState`: synchronized updates, which hold the display until the program finishes a frame.

use std::time::Instant;

/// Whether output is held, and until when. Body: plan 03.
#[derive(Debug, Default)]
pub(crate) struct SyncState {}

impl SyncState {
    /// Whether damage is being held back.
    #[expect(clippy::unused_self, reason = "body: plan 03")]
    pub(crate) fn holds(&self) -> bool {
        false
    }

    /// When the hold ends by itself.
    #[expect(clippy::unused_self, reason = "body: plan 03")]
    pub(crate) fn deadline(&self) -> Option<Instant> {
        None
    }

    /// Ends the hold now.
    #[expect(clippy::unused_self, reason = "body: plan 03")]
    pub(crate) fn flush(&mut self) {}
}
