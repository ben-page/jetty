//! The server half of the opt-in latency split trace (`JETTY_LATENCY_TRACE=1`): which update answered a key.
//!
//! The router stamps `key` when it queues the bytes of a `Key` or `Text` for a terminal. The first update
//! of that terminal snapshotted after the stamp answers it: once its write returns, the session logs one
//! line at `info` on target `jetty_latency` with the terminal (`t`), the update's `seq`, `key`, `queued`
//! (the snapshot, under the terminal's lock) and `pushed` (the write returned). The client logs the same
//! `seq` with `received` and `drawn` (`jetty_ui`'s `latency`), and `scripts/latency-split.sh` joins the two.
//! Stamps are [`jetty_platform::monotonic_ns`], comparable across processes.
//!
//! The split ends at "UI frame built (before paint and present)" and begins at the router, so it does not
//! cover "client input -> router" (the client handled the key before `key` was stamped) or "paint ->
//! present -> compositor".
//!
//! [`KeyStamps`] is pure: callers pass the stamps in. Off, it records nothing, allocates nothing, and
//! callers check [`KeyStamps::on`] (one `bool` load) before they read the clock.

use jetty_core::TerminalId;
use parking_lot::Mutex;

/// Terminals with a key awaiting its update that fit before the list grows.
const PENDING_CAPACITY: usize = 64;

/// The keys awaiting the update that answers them: per terminal, the earliest unanswered one.
pub(crate) struct KeyStamps {
    on: bool,
    /// `(terminal, key stamp)`; the lock is held only to look up or change an entry.
    pending: Mutex<Vec<(TerminalId, u64)>>,
}

impl KeyStamps {
    /// The trace's server half, recording only when `on`.
    pub(crate) fn new(on: bool) -> Self {
        let capacity = if on { PENDING_CAPACITY } else { 0 };
        Self {
            on,
            pending: Mutex::new(Vec::with_capacity(capacity)),
        }
    }

    /// Whether the trace is on; callers read the clock only then.
    pub(crate) fn on(&self) -> bool {
        self.on
    }

    /// Bytes from a key for `t` were queued at `at`. While an earlier key of `t` awaits its update, this
    /// one is not stamped: that update answers the earlier key.
    pub(crate) fn key(&self, t: TerminalId, at: u64) {
        if !self.on {
            return;
        }
        let mut pending = self.pending.lock();
        if !pending.iter().any(|&(p, _)| p == t) {
            pending.push((t, at));
        }
    }

    /// An update of `t`, snapshotted at `queued`, was written: the stamp of the key it answers (one
    /// stamped before `queued`), taken so that no later update answers it again.
    pub(crate) fn answer(&self, t: TerminalId, queued: u64) -> Option<u64> {
        if !self.on {
            return None;
        }
        let mut pending = self.pending.lock();
        let i = pending
            .iter()
            .position(|&(p, key)| p == t && key < queued)?;
        Some(pending.swap_remove(i).1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Writes updates of `t` snapshotted at `updates`: `(key, queued)` for each one that answered a key.
    fn answered(s: &KeyStamps, t: TerminalId, updates: &[u64]) -> Vec<(u64, u64)> {
        updates
            .iter()
            .filter_map(|&queued| s.answer(t, queued).map(|key| (key, queued)))
            .collect()
    }

    #[test]
    fn trace_off_records_nothing() {
        let s = KeyStamps::new(false);
        let t = TerminalId::from(1);
        assert!(!s.on());
        s.key(t, 1);
        assert_eq!(answered(&s, t, &[3, 5]), []);
        assert_eq!(s.pending.lock().capacity(), 0, "off allocates nothing");
    }

    #[test]
    fn the_first_update_after_a_key_carries_its_stamp() {
        let s = KeyStamps::new(true);
        let t = TerminalId::from(1);
        assert!(s.on());
        s.key(t, 1);
        assert_eq!(answered(&s, t, &[3, 5]), [(1, 3)]);
    }

    #[test]
    fn only_a_later_update_of_the_same_terminal_answers_the_first_key() {
        let s = KeyStamps::new(true);
        let (t, other) = (TerminalId::from(1), TerminalId::from(2));
        s.key(t, 10);
        // A second key before the first is answered keeps the first's stamp.
        s.key(t, 12);
        // Another terminal's update, and one snapshotted before the key, answer nothing.
        assert_eq!(answered(&s, other, &[11]), []);
        assert_eq!(answered(&s, t, &[9, 14, 16]), [(10, 14)]);
        // Answered: the next key is stamped afresh.
        s.key(t, 20);
        assert_eq!(answered(&s, t, &[21]), [(20, 21)]);
    }
}
