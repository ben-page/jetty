//! The monotonic clock as plain nanoseconds, for stamps that cross processes.

use rustix::time::{ClockId, clock_gettime};

/// Nanoseconds per second.
const NANOS: u64 = 1_000_000_000;

/// Now on `CLOCK_MONOTONIC`, in nanoseconds. The clock counts from a start (boot) that every process on the
/// machine shares, so a stamp taken in the server and one taken in a client compare directly (the latency
/// trace joins them). `std::time::Instant` reads the same clock but does not expose its value.
#[must_use]
pub fn monotonic_ns() -> u64 {
    let now = clock_gettime(ClockId::Monotonic);
    // Never negative: the clock counts up from boot.
    let secs = u64::try_from(now.tv_sec).unwrap_or(0);
    let nanos = u64::try_from(now.tv_nsec).unwrap_or(0);
    secs.saturating_mul(NANOS).saturating_add(nanos)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn monotonic_ns_counts_with_instant() {
        // `Instant` readings around each stamp bound it, however long the thread is descheduled between any two reads.
        let i0 = Instant::now();
        let s0 = monotonic_ns();
        let i1 = Instant::now();
        // The gap is the interval measured, not synchronisation: it makes the bounds wide enough to catch a stamp
        // that drops the nanoseconds.
        std::thread::sleep(Duration::from_millis(5));
        let i2 = Instant::now();
        let s1 = monotonic_ns();
        let i3 = Instant::now();
        let counted = Duration::from_nanos(s1 - s0);
        assert!(counted >= i2 - i1, "{counted:?} under {:?}", i2 - i1);
        assert!(counted <= i3 - i0, "{counted:?} over {:?}", i3 - i0);
    }
}
