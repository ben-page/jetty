//! When a frame's terminals were painted, for the client's latency trace.

use std::sync::atomic::{AtomicU64, Ordering};

/// When a frame's terminals were painted, for the client's latency trace: the app installs one in
/// [`RenderResources`](super::RenderResources) and reads it on its next frame.
///
/// [`TermCallback::paint`](super::TermCallback) runs after tessellation, just before egui-wgpu
/// submits the frame. Each paint stores the clock's time over the one before, so the frame's
/// *last* terminal paint counts: the moment the frame's terminal draws are all recorded, the
/// nearest to the submit, so what follows it is submit, GPU, present and the compositor. The clock
/// is injected; this crate reads none and logs nothing. Without a clock (off), a paint costs one
/// check and stores nothing.
pub struct PaintStamp {
    clock: Option<fn() -> u64>,
    /// The last paint's time since the last [`take`](Self::take); 0 when none.
    at: AtomicU64,
}

impl PaintStamp {
    /// Stamps paints with `clock`, or nothing when it is `None`.
    #[must_use]
    pub fn new(clock: Option<fn() -> u64>) -> Self {
        Self {
            clock,
            at: AtomicU64::new(0),
        }
    }

    /// Stamps nothing.
    #[must_use]
    pub fn off() -> Self {
        Self::new(None)
    }

    /// A terminal was painted now: keeps the clock's time, over any earlier paint's.
    pub fn stamp(&self) {
        if let Some(clock) = self.clock {
            self.at.store(clock(), Ordering::Relaxed);
        }
    }

    /// The last paint's time since the previous call, if any terminal was painted.
    pub fn take(&self) -> Option<u64> {
        // A lone value guarding no other data, read on the thread that paints: relaxed is enough.
        Some(self.at.swap(0, Ordering::Relaxed)).filter(|&at| at != 0)
    }
}

#[cfg(test)]
mod paint_stamp_tests {
    use super::*;

    /// A clock that counts its reads: 1, 2, 3...
    fn counting_clock() -> u64 {
        static READS: AtomicU64 = AtomicU64::new(0);
        READS.fetch_add(1, Ordering::Relaxed) + 1
    }

    #[test]
    fn the_paint_stamp_is_stored_only_when_on() {
        let off = PaintStamp::off();
        off.stamp();
        off.stamp();
        assert_eq!(off.take(), None);

        let on = PaintStamp::new(Some(counting_clock));
        assert_eq!(on.take(), None, "no paint yet");
        // Two terminals painted in one frame: the last paint counts, once.
        on.stamp();
        let first = on.take().unwrap();
        on.stamp();
        on.stamp();
        assert_eq!(on.take(), Some(first + 2));
        assert_eq!(on.take(), None, "a frame that painted nothing has no stamp");
    }
}
