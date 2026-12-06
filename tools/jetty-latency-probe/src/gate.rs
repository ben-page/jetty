//! The latency gate's verdict: pure checks over two targets' samples.
//!
//! [`evaluate`] compares baseline A with B under test, one frame
//! (`1000 / refresh_hz` ms) being the allowed difference. It fails, listing
//! every reason, if:
//! - a target has no samples, or more than half of them timed out (its
//!   median is a timeout);
//! - B's median is more than one frame above A's. Medians here rank timeouts
//!   as the slowest samples (+infinity), since a key that never showed is
//!   slower than any that did, so dropping them would bias a median down;
//! - more than [`MAX_TIMEOUT_PERCENT`] of a target's samples timed out;
//! - a target's numbers are implausible ([`check_target`]): its median
//!   (successful samples) is outside (0, 3 frames], or its spread
//!   (p95 − min) is under half a frame, which suggests samples locked to
//!   vsync or a wrong `--refresh-hz`.

use std::fmt;
use std::time::Duration;

use crate::stats::{self, summarize};

/// Most timeouts a target may have, in percent of its samples (spec: 0–5%).
pub const MAX_TIMEOUT_PERCENT: usize = 5;
/// Largest plausible median, in frames.
pub const MAX_PLAUSIBLE_FRAMES: f64 = 3.0;
/// Smallest plausible spread (p95 − min), in frames.
pub const MIN_SPREAD_FRAMES: f64 = 0.5;

/// Which target of a comparison a check is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    /// The baseline.
    A,
    /// The target under test.
    B,
}

impl fmt::Display for Side {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::A => "A",
            Self::B => "B",
        })
    }
}

/// One reason the gate failed.
#[derive(Debug, Clone, PartialEq)]
pub enum GateFailure {
    /// The target has no samples at all.
    NoSamples {
        /// The target.
        side: Side,
    },
    /// More than half of the samples timed out, so the median is a timeout.
    MedianTimedOut {
        /// The target.
        side: Side,
        /// Samples that timed out.
        timeouts: usize,
        /// All samples.
        total: usize,
    },
    /// B's median is more than one frame above A's.
    Slower {
        /// `p50(B) − p50(A)`, timeouts ranked slowest, in milliseconds.
        delta_ms: f64,
        /// One frame, in milliseconds.
        frame_ms: f64,
    },
    /// More than [`MAX_TIMEOUT_PERCENT`] of the samples timed out.
    TooManyTimeouts {
        /// The target.
        side: Side,
        /// Samples that timed out.
        timeouts: usize,
        /// All samples.
        total: usize,
    },
    /// The median of the successful samples is outside (0, 3 frames].
    Implausible {
        /// The target.
        side: Side,
        /// Its median, in milliseconds.
        p50_ms: f64,
        /// Three frames, in milliseconds.
        max_ms: f64,
    },
    /// The spread (p95 − min) of the successful samples is under half a
    /// frame.
    TooLittleSpread {
        /// The target.
        side: Side,
        /// p95 − min, in milliseconds.
        spread_ms: f64,
        /// Half a frame, in milliseconds.
        min_ms: f64,
    },
}

impl fmt::Display for GateFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Self::NoSamples { side } => write!(f, "{side}: no samples"),
            Self::MedianTimedOut {
                side,
                timeouts,
                total,
            } => write!(
                f,
                "{side}: the median is a timeout ({timeouts} of {total} samples timed out)"
            ),
            Self::Slower { delta_ms, frame_ms } => write!(
                f,
                "Δp50 {delta_ms:+.1} ms is more than one frame ({frame_ms:.1} ms)"
            ),
            Self::TooManyTimeouts {
                side,
                timeouts,
                total,
            } => write!(
                f,
                "{side}: {timeouts} of {total} samples timed out (more than \
                 {MAX_TIMEOUT_PERCENT}%)"
            ),
            Self::Implausible {
                side,
                p50_ms,
                max_ms,
            } => write!(
                f,
                "{side}: p50 {p50_ms:.1} ms is outside the plausible (0, {max_ms:.1}] ms \
                 (3 frames); is --refresh-hz right?"
            ),
            Self::TooLittleSpread {
                side,
                spread_ms,
                min_ms,
            } => write!(
                f,
                "{side}: spread p95 − min {spread_ms:.1} ms is under half a frame \
                 ({min_ms:.1} ms); samples may be locked to vsync, or --refresh-hz is wrong"
            ),
        }
    }
}

/// The gate's verdict on a comparison.
#[derive(Debug, Clone, PartialEq)]
pub struct Gate {
    /// A's median, timeouts ranked slowest (+inf if more than half timed
    /// out, NaN with no samples), in milliseconds.
    pub p50_a_ms: f64,
    /// B's median, likewise.
    pub p50_b_ms: f64,
    /// `p50_b_ms − p50_a_ms`.
    pub delta_p50_ms: f64,
    /// One frame, `1000 / refresh_hz`, in milliseconds.
    pub frame_ms: f64,
    /// Every reason the gate failed; empty if it passed.
    pub failures: Vec<GateFailure>,
}

impl Gate {
    /// True if no check failed.
    #[must_use]
    pub fn passed(&self) -> bool {
        self.failures.is_empty()
    }
}

/// Judges B against baseline A (see the module docs).
#[must_use]
#[expect(
    clippy::similar_names,
    reason = "`_a_`/`_b_` name the comparison's two sides"
)]
pub fn evaluate(a: &[Option<Duration>], b: &[Option<Duration>], refresh_hz: f64) -> Gate {
    let frame_ms = 1000.0 / refresh_hz;
    let (p50_a_ms, p50_b_ms) = (
        stats::median_with_timeouts_ms(a),
        stats::median_with_timeouts_ms(b),
    );
    let delta_p50_ms = p50_b_ms - p50_a_ms;
    let mut failures = check_target(Side::A, a, refresh_hz);
    failures.extend(check_target(Side::B, b, refresh_hz));
    if p50_a_ms.is_finite()
        && p50_b_ms.is_finite()
        && stats::gate_failed(p50_a_ms, p50_b_ms, refresh_hz)
    {
        failures.push(GateFailure::Slower {
            delta_ms: delta_p50_ms,
            frame_ms,
        });
    }
    Gate {
        p50_a_ms,
        p50_b_ms,
        delta_p50_ms,
        frame_ms,
        failures,
    }
}

/// The checks on one target alone: it has samples, its median is not a
/// timeout, at most [`MAX_TIMEOUT_PERCENT`] of its samples timed out, and its
/// successful samples are plausible: median in (0, 3 frames], spread
/// (p95 − min) at least half a frame.
#[must_use]
pub fn check_target(side: Side, samples: &[Option<Duration>], refresh_hz: f64) -> Vec<GateFailure> {
    let frame_ms = 1000.0 / refresh_hz;
    let summary = summarize(samples);
    let total = samples.len();
    let timeouts = summary.timeouts;
    let mut failures = Vec::new();
    if total == 0 {
        failures.push(GateFailure::NoSamples { side });
        return failures;
    }
    if stats::median_with_timeouts_ms(samples).is_infinite() {
        failures.push(GateFailure::MedianTimedOut {
            side,
            timeouts,
            total,
        });
    }
    if timeouts * 100 > total * MAX_TIMEOUT_PERCENT {
        failures.push(GateFailure::TooManyTimeouts {
            side,
            timeouts,
            total,
        });
    }
    if summary.n == 0 {
        return failures;
    }
    let max_ms = MAX_PLAUSIBLE_FRAMES * frame_ms;
    // Written so that a NaN median fails.
    let plausible = summary.p50_ms > 0.0 && summary.p50_ms <= max_ms;
    if !plausible {
        failures.push(GateFailure::Implausible {
            side,
            p50_ms: summary.p50_ms,
            max_ms,
        });
    }
    let spread_ms = summary.p95_ms - summary.min_ms;
    let min_ms = MIN_SPREAD_FRAMES * frame_ms;
    if spread_ms.is_nan() || spread_ms < min_ms {
        failures.push(GateFailure::TooLittleSpread {
            side,
            spread_ms,
            min_ms,
        });
    }
    failures
}

/// True if the capture's negotiated frame rate differs from `refresh_hz` by
/// more than 5% of `refresh_hz`: then one frame, the gate's threshold, is
/// probably not the monitor's.
#[must_use]
pub fn refresh_mismatch(negotiated_hz: f64, refresh_hz: f64) -> bool {
    (negotiated_hz - refresh_hz).abs() > 0.05 * refresh_hz
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One sample per value, in milliseconds; `None` is a timeout.
    fn samples(values: &[Option<u64>]) -> Vec<Option<Duration>> {
        values
            .iter()
            .map(|v| v.map(Duration::from_millis))
            .collect()
    }

    /// `n` plausible samples at 60 Hz: 10..=19 ms repeating (spread 9 ms,
    /// over half a frame), shifted by `offset` ms.
    fn plausible(n: usize, offset: u64) -> Vec<Option<Duration>> {
        (0..n as u64)
            .map(|i| Some(Duration::from_millis(10 + offset + i % 10)))
            .collect()
    }

    #[test]
    fn plausible_targets_within_a_frame_pass() {
        let gate = evaluate(&plausible(100, 0), &plausible(100, 10), 60.0);
        assert_eq!(gate.failures, []);
        assert!(gate.passed());
        assert!((gate.delta_p50_ms - 10.0).abs() < 1e-9);
        assert!((gate.frame_ms - 1000.0 / 60.0).abs() < 1e-9);
    }

    #[test]
    fn more_than_a_frame_slower_fails() {
        let gate = evaluate(&plausible(100, 0), &plausible(100, 17), 60.0);
        assert!(!gate.passed());
        assert!(matches!(
            gate.failures[..],
            [GateFailure::Slower { delta_ms, .. }] if (delta_ms - 17.0).abs() < 1e-9
        ));
    }

    #[test]
    fn timeouts_rank_slowest_in_the_gate_median() {
        // B: 60 fast samples and 40 timeouts. Over successful samples alone
        // its median would be 14 ms; ranked as slowest, the timeouts push
        // it to the 50th sample, 18 ms. And 40% timeouts fail on their own.
        let mut b = plausible(60, 0);
        b.extend([None; 40]);
        let gate = evaluate(&plausible(100, 0), &b, 60.0);
        assert!((gate.p50_b_ms - 18.0).abs() < 1e-9, "{}", gate.p50_b_ms);
        assert!(
            gate.failures.contains(&GateFailure::TooManyTimeouts {
                side: Side::B,
                timeouts: 40,
                total: 100,
            }),
            "{:?}",
            gate.failures
        );
        assert!(!gate.passed());
    }

    #[test]
    fn median_that_is_a_timeout_fails_with_a_reason() {
        // 11 of 21 timed out: the 11th-ranked sample, the median, is one.
        let mut b = plausible(10, 0);
        b.extend([None; 11]);
        let gate = evaluate(&plausible(100, 0), &b, 60.0);
        assert!(gate.p50_b_ms.is_infinite());
        assert!(gate.failures.contains(&GateFailure::MedianTimedOut {
            side: Side::B,
            timeouts: 11,
            total: 21,
        }));
        assert!(
            !gate
                .failures
                .iter()
                .any(|f| matches!(f, GateFailure::Slower { .. }))
        );
    }

    #[test]
    fn all_timeouts_fail_for_either_side() {
        let none = samples(&[None, None]);
        let gate = evaluate(&none, &plausible(100, 0), 60.0);
        assert!(gate.failures.contains(&GateFailure::MedianTimedOut {
            side: Side::A,
            timeouts: 2,
            total: 2,
        }));
        let gate = evaluate(&plausible(100, 0), &none, 60.0);
        assert!(!gate.passed());
        assert!(gate.p50_b_ms.is_infinite());
    }

    #[test]
    fn no_samples_fails() {
        let gate = evaluate(&plausible(100, 0), &[], 60.0);
        assert!(gate.p50_b_ms.is_nan());
        assert_eq!(gate.failures, [GateFailure::NoSamples { side: Side::B }]);
    }

    #[test]
    fn five_percent_timeouts_pass_and_six_fail() {
        let mut b = plausible(95, 0);
        b.extend([None; 5]);
        assert!(evaluate(&plausible(100, 0), &b, 60.0).passed());
        let mut b = plausible(94, 0);
        b.extend([None; 6]);
        let gate = evaluate(&plausible(100, 0), &b, 60.0);
        assert_eq!(
            gate.failures,
            [GateFailure::TooManyTimeouts {
                side: Side::B,
                timeouts: 6,
                total: 100,
            }]
        );
    }

    #[test]
    fn median_outside_zero_to_three_frames_is_implausible() {
        // 3 frames at 60 Hz is 50 ms.
        let slow = plausible(100, 41); // p50 55 ms
        let failures = check_target(Side::A, &slow, 60.0);
        assert!(matches!(
            failures[..],
            [GateFailure::Implausible { side: Side::A, p50_ms, .. }] if (p50_ms - 55.0).abs() < 1e-9
        ));
        let zero = samples(&[Some(0), Some(0), Some(0), Some(20)]);
        assert!(
            check_target(Side::B, &zero, 60.0)
                .iter()
                .any(|f| matches!(f, GateFailure::Implausible { side: Side::B, .. }))
        );
        // 50 ms exactly is still plausible.
        let edge = samples(&[Some(40), Some(50), Some(50), Some(50)]);
        assert_eq!(check_target(Side::A, &edge, 60.0), []);
    }

    #[test]
    fn spread_under_half_a_frame_is_implausible() {
        // Half a frame at 60 Hz is 8.3 ms; every sample 12 ms: spread 0.
        let flat = samples(&[Some(12); 20]);
        assert_eq!(
            check_target(Side::B, &flat, 60.0),
            [GateFailure::TooLittleSpread {
                side: Side::B,
                spread_ms: 0.0,
                min_ms: 1000.0 / 60.0 / 2.0,
            }]
        );
        // Fails the gate even when the medians match.
        let gate = evaluate(&plausible(100, 0), &flat, 60.0);
        assert!(!gate.passed());
    }

    #[test]
    fn every_failure_explains_itself() {
        let failures = [
            GateFailure::NoSamples { side: Side::A },
            GateFailure::MedianTimedOut {
                side: Side::B,
                timeouts: 3,
                total: 4,
            },
            GateFailure::Slower {
                delta_ms: 20.0,
                frame_ms: 16.7,
            },
            GateFailure::TooManyTimeouts {
                side: Side::B,
                timeouts: 6,
                total: 100,
            },
            GateFailure::Implausible {
                side: Side::A,
                p50_ms: 55.0,
                max_ms: 50.0,
            },
            GateFailure::TooLittleSpread {
                side: Side::B,
                spread_ms: 1.0,
                min_ms: 8.3,
            },
        ];
        let texts: Vec<String> = failures.iter().map(ToString::to_string).collect();
        assert_eq!(
            texts,
            [
                "A: no samples",
                "B: the median is a timeout (3 of 4 samples timed out)",
                "Δp50 +20.0 ms is more than one frame (16.7 ms)",
                "B: 6 of 100 samples timed out (more than 5%)",
                "A: p50 55.0 ms is outside the plausible (0, 50.0] ms (3 frames); is \
                 --refresh-hz right?",
                "B: spread p95 − min 1.0 ms is under half a frame (8.3 ms); samples may be \
                 locked to vsync, or --refresh-hz is wrong",
            ]
        );
    }

    #[test]
    fn refresh_mismatch_allows_five_percent() {
        assert!(!refresh_mismatch(60.0, 60.0));
        assert!(!refresh_mismatch(62.9, 60.0));
        assert!(!refresh_mismatch(57.1, 60.0));
        assert!(refresh_mismatch(120.0, 60.0));
        assert!(refresh_mismatch(56.0, 60.0));
        assert!(refresh_mismatch(60.0, 120.0));
    }
}
