//! Local time: when the next local midnight is, through the C library's time zone rules (`localtime_r`,
//! `mktime`), so daylight saving changes and the user's `TZ` are honoured.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// The first local midnight after `now`, or `None` when the time is outside what the C library can represent
/// (before 1970 or beyond `time_t`) or it cannot convert it.
///
/// "Midnight" is 00:00:00 local time on the next calendar day. On a day whose midnight is skipped by a daylight
/// saving change, it is the first instant of that day the C library reports.
#[must_use]
pub fn next_local_midnight(now: SystemTime) -> Option<SystemTime> {
    let secs = now.duration_since(UNIX_EPOCH).ok()?.as_secs();
    let t = nix::libc::time_t::try_from(secs).ok()?;
    let midnight = u64::try_from(mktime_next_midnight(t)?).ok()?;
    let at = UNIX_EPOCH + Duration::from_secs(midnight);
    (at > now).then_some(at)
}

/// `localtime_r(t)`, then `mktime` of the next day at 00:00:00 with daylight saving left to the C library.
#[allow(unsafe_code)]
fn mktime_next_midnight(t: nix::libc::time_t) -> Option<nix::libc::time_t> {
    let mut tm = std::mem::MaybeUninit::<nix::libc::tm>::uninit();
    // SAFETY: `&t` is a valid `time_t` for the call, and `tm.as_mut_ptr()` points to writable storage for one
    // `tm`, which `localtime_r` fills in full when it returns non-null (it keeps no pointer to either argument).
    let filled = unsafe { nix::libc::localtime_r(&raw const t, tm.as_mut_ptr()) };
    if filled.is_null() {
        return None;
    }
    // SAFETY: `localtime_r` returned non-null, so it initialised every field of `tm`.
    let mut tm = unsafe { tm.assume_init() };
    tm.tm_sec = 0;
    tm.tm_min = 0;
    tm.tm_hour = 0;
    tm.tm_mday += 1; // mktime normalises day 32 into the next month
    tm.tm_isdst = -1; // let mktime decide whether daylight saving applies at that midnight
    // SAFETY: `tm` is a fully initialised `tm` owned by this frame; `mktime` reads and normalises it in place and
    // keeps no pointer to it. Its `tm_zone` came from `localtime_r` and points to static C library storage.
    let at = unsafe { nix::libc::mktime(&raw mut tm) };
    (at != -1).then_some(at)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A day with a daylight saving change is 25 hours long, so the next midnight is at most that far ahead.
    const LONGEST_DAY: Duration = Duration::from_hours(25);

    #[test]
    fn next_midnight_is_after_now_and_within_a_day() {
        let now = SystemTime::now();
        let mut last = None;
        // Now, and moments spread over the next week (7 h apart, so every hour of the day is hit at some point).
        for step in 0..24 {
            let at = now + Duration::from_secs(step * 7 * 3600);
            let midnight = next_local_midnight(at).expect("a midnight after now");
            assert!(midnight > at, "step {step}: midnight is after the moment");
            assert!(
                midnight.duration_since(at).expect("after") <= LONGEST_DAY,
                "step {step}: midnight is within a day"
            );
            // It is a fixed point: the next midnight from just before it is itself.
            let just_before = midnight - Duration::from_secs(1);
            assert_eq!(
                next_local_midnight(just_before),
                Some(midnight),
                "step {step}"
            );
            if let Some(prev) = last {
                assert!(
                    midnight >= prev,
                    "step {step}: midnights never go backwards"
                );
            }
            last = Some(midnight);
        }
    }

    #[test]
    fn times_before_1970_have_none() {
        assert_eq!(
            next_local_midnight(UNIX_EPOCH - Duration::from_secs(1)),
            None
        );
    }
}
