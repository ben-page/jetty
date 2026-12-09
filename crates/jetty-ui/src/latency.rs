//! The client half of the opt-in latency split trace (`JETTY_LATENCY_TRACE=1`): when each update arrived
//! and when the UI frame that applied it was built.
//!
//! The connection reader stamps `received` for an update's `seq` as it comes off the socket; the frame
//! that applied the update stamps `drawn` where it reports `FrameDone`, and logs one line per `seq` at
//! `info` on target `jetty_latency`: `seq`, `received`, `drawn`. The server logs the same `seq` with the key
//! it answered (`jetty_server`'s `latency`), and `scripts/latency-split.sh` joins the two. Stamps are
//! [`jetty_platform::monotonic_ns`], comparable across processes.
//!
//! `drawn` is stamped at the end of the client's `ui`: "UI frame built (before paint and present)". It
//! is before tessellation, paint callbacks, the wgpu submit and the present, so the split does not cover
//! "paint -> present -> compositor"; nor "client input -> router", since the server stamps `key` when the
//! router queues the bytes, after the client handled the key.
//!
//! [`FrameStamps`] is pure: callers pass the stamps in. Its records are a fixed ring, so stamping never
//! allocates. Off, it records nothing, and callers check [`FrameStamps::on`] (one `bool` load) before they
//! read the clock.

use std::sync::{Mutex, PoisonError};

/// Updates received and not yet drawn that are remembered; older ones are forgotten.
const SLOTS: usize = 64;

/// The `received` stamps of updates not yet drawn, by `seq`.
pub struct FrameStamps {
    on: bool,
    ring: Mutex<Ring>,
}

/// `(seq, received)` slots, `seq` 0 when empty (the server's first `seq` is 1); `next` is the slot the
/// next update takes, so the newest is the one before it.
struct Ring {
    slots: [(u64, u64); SLOTS],
    next: usize,
}

impl FrameStamps {
    /// The trace's client half, recording only when `on`.
    #[must_use]
    pub fn new(on: bool) -> Self {
        Self {
            on,
            ring: Mutex::new(Ring {
                slots: [(0, 0); SLOTS],
                next: 0,
            }),
        }
    }

    /// Whether the trace is on; callers read the clock only then.
    #[must_use]
    pub fn on(&self) -> bool {
        self.on
    }

    /// An update with `seq` arrived at `at`. Updates of one push share its `seq` and arrive together:
    /// only the first is stamped. `seq` 0 is never sent and is ignored.
    pub fn received(&self, seq: u64, at: u64) {
        if !self.on || seq == 0 {
            return;
        }
        let mut ring = self.ring.lock().unwrap_or_else(PoisonError::into_inner);
        let next = ring.next;
        if ring.slots[(next + SLOTS - 1) % SLOTS].0 == seq {
            return;
        }
        ring.slots[next] = (seq, at);
        ring.next = (next + 1) % SLOTS;
    }

    /// The frame that applied the update with `seq` was drawn: its `received` stamp (the newest with that
    /// `seq`), taken so that no later frame reports it again.
    pub fn drawn(&self, seq: u64) -> Option<u64> {
        if !self.on || seq == 0 {
            return None;
        }
        let mut ring = self.ring.lock().unwrap_or_else(PoisonError::into_inner);
        let next = ring.next;
        let slot = (1..=SLOTS)
            .map(|back| (next + SLOTS - back) % SLOTS)
            .find(|&i| ring.slots[i].0 == seq)?;
        ring.slots[slot].0 = 0;
        Some(ring.slots[slot].1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Draws frames at `frames` that applied `seq`: `(received, drawn)` for each one that carried a stamp.
    fn drawn(s: &FrameStamps, seq: u64, frames: &[u64]) -> Vec<(u64, u64)> {
        frames
            .iter()
            .filter_map(|&at| s.drawn(seq).map(|received| (received, at)))
            .collect()
    }

    #[test]
    fn trace_off_records_nothing() {
        let s = FrameStamps::new(false);
        assert!(!s.on());
        s.received(7, 1);
        assert_eq!(drawn(&s, 7, &[3, 5]), []);
    }

    #[test]
    fn the_frame_that_applied_an_update_carries_its_stamp() {
        let s = FrameStamps::new(true);
        assert!(s.on());
        // Two terminals' updates of one push share its `seq`: the first arrival counts.
        s.received(7, 1);
        s.received(7, 2);
        assert_eq!(drawn(&s, 7, &[3, 5]), [(1, 3)]);
        assert_eq!(drawn(&s, 8, &[6]), []);
    }

    #[test]
    fn the_newest_update_with_a_seq_wins_and_old_ones_are_forgotten() {
        let s = FrameStamps::new(true);
        // A reconnected server counts `seq` from 1 again; an undrawn stamp from before must not answer.
        s.received(1, 10);
        s.received(2, 11);
        s.received(1, 20);
        assert_eq!(drawn(&s, 1, &[21]), [(20, 21)]);
        // The ring holds the last `SLOTS` updates.
        let slots = u64::try_from(SLOTS).unwrap();
        for seq in 100..100 + slots {
            s.received(seq, seq);
        }
        assert_eq!(drawn(&s, 2, &[30]), []);
        assert_eq!(drawn(&s, 100, &[200]), [(100, 200)]);
    }
}
