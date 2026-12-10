//! `SyncState`: synchronized updates, which hold the display until the program finishes a frame.

use std::time::{Duration, Instant};

/// How long a synchronized update may hold the display after its latest begin.
pub(crate) const SYNC_TIMEOUT: Duration = Duration::from_secs(1);

/// How long begins may keep re-arming the hold after the first begin since a frame was last presentable.
pub(crate) const SYNC_CAP: Duration = Duration::from_secs(2);

/// Whether output is held, until when, and whether an expired hold still owes the host a frame.
///
/// Invariant: when `deadline` is set, so is `cap`, and `deadline <= cap`.
#[derive(Debug, Default)]
pub(crate) struct SyncState {
    deadline: Option<Instant>,
    /// When the hold ends however often it is re-armed; set by the first begin since a frame was last presentable.
    cap: Option<Instant>,
    /// A hold expired, so the next damage report is due even if a new update has begun since.
    owed: bool,
    /// How many holds were released before their end (expiry or flush); wraps.
    releases: u64,
}

impl SyncState {
    /// Starts holding damage; every begin re-arms the deadline from `now`, never past the cap.
    pub(crate) fn begin(&mut self, now: Instant) {
        let cap = *self.cap.get_or_insert(after(now, SYNC_CAP));
        self.deadline = Some(after(now, SYNC_TIMEOUT).min(cap));
    }

    /// Stops holding damage. The cap stays until a frame is presentable at a call boundary ([`Self::settle`]), so
    /// an end followed by a begin in the same output cannot extend the hold.
    pub(crate) fn end(&mut self) {
        self.deadline = None;
    }

    /// Ends an overdue hold (`now` at or past the deadline), owing the host one frame, and forgets the cap once
    /// nothing is held. Called at the start of every feed and every damage take.
    pub(crate) fn settle(&mut self, now: Instant) {
        if self.deadline.is_some_and(|deadline| now >= deadline) {
            self.deadline = None;
            self.owed = true;
            self.releases = self.releases.wrapping_add(1);
        }
        if self.deadline.is_none() {
            self.cap = None;
        }
    }

    /// Whether damage is being held back: a hold is pending and no expired hold owes a frame. Call after
    /// [`Self::settle`].
    pub(crate) fn holds(&self) -> bool {
        self.deadline.is_some() && !self.owed
    }

    /// Records that the host was given a frame.
    pub(crate) fn presented(&mut self) {
        self.owed = false;
    }

    /// When the hold ends by itself; never later than the cap.
    pub(crate) fn deadline(&self) -> Option<Instant> {
        self.deadline
    }

    /// How many holds were released before their end.
    pub(crate) fn releases(&self) -> u64 {
        self.releases
    }

    /// Ends the hold now, counting it as a release if one was pending.
    pub(crate) fn flush(&mut self) {
        if self.deadline.is_some() {
            self.releases = self.releases.wrapping_add(1);
        }
        self.end();
    }
}

/// `now + by`, or `now` if that is not representable.
fn after(now: Instant, by: Duration) -> Instant {
    now.checked_add(by).unwrap_or(now)
}
