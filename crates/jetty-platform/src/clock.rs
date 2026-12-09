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
        let (start, stamp) = (Instant::now(), monotonic_ns());
        std::thread::sleep(Duration::from_millis(5));
        let (elapsed, later) = (start.elapsed(), monotonic_ns());
        let counted = Duration::from_nanos(later - stamp);
        assert!(counted >= Duration::from_millis(5), "{counted:?}");
        // Both read CLOCK_MONOTONIC: they agree to well under a millisecond.
        assert!(
            counted.abs_diff(elapsed) < Duration::from_millis(1),
            "{counted:?} vs {elapsed:?}"
        );
    }
}
