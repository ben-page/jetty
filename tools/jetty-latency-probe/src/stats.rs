//! Summary statistics and CSV output for latency samples.

use std::io::Write;
use std::time::Duration;

/// Summary of a run of latency samples. All `*_ms` fields are NaN when `n == 0`.
#[derive(Debug, Clone, PartialEq)]
pub struct Summary {
    /// Number of successful samples.
    pub n: usize,
    /// Number of samples that timed out.
    pub timeouts: usize,
    /// Smallest latency, in milliseconds.
    pub min_ms: f64,
    /// Median (nearest-rank), in milliseconds.
    pub p50_ms: f64,
    /// 95th percentile (nearest-rank), in milliseconds.
    pub p95_ms: f64,
    /// Largest latency, in milliseconds.
    pub max_ms: f64,
    /// Arithmetic mean, in milliseconds.
    pub mean_ms: f64,
    /// Population standard deviation, in milliseconds.
    pub stddev_ms: f64,
}

/// Nearest-rank percentile of an ascending, non-empty slice.
///
/// `pct` is in whole percent. The rank uses integer arithmetic, so there is no
/// float error (`0.95 * 20.0` is `19.000000000000004`, which ceils to rank 20).
fn nearest_rank(sorted: &[f64], pct: usize) -> f64 {
    let rank = (pct * sorted.len()).div_ceil(100).max(1);
    sorted[rank - 1]
}

/// Summarizes `samples`: `Some(latency)` for a reply, `None` for a timeout.
///
/// Percentiles use nearest-rank on the successful samples; the standard
/// deviation is the population one. With no successful samples every `*_ms`
/// field is NaN.
#[must_use]
pub fn summarize(samples: &[Option<Duration>]) -> Summary {
    let mut ms: Vec<f64> = samples
        .iter()
        .flatten()
        .map(|d| d.as_secs_f64() * 1000.0)
        .collect();
    let timeouts = samples.len() - ms.len();
    let n = ms.len();
    if n == 0 {
        return Summary {
            n,
            timeouts,
            min_ms: f64::NAN,
            p50_ms: f64::NAN,
            p95_ms: f64::NAN,
            max_ms: f64::NAN,
            mean_ms: f64::NAN,
            stddev_ms: f64::NAN,
        };
    }
    ms.sort_by(f64::total_cmp);
    #[allow(clippy::cast_precision_loss)] // sample counts are far below 2^52
    let count = n as f64;
    let mean = ms.iter().sum::<f64>() / count;
    let variance = ms.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / count;
    Summary {
        n,
        timeouts,
        min_ms: ms[0],
        p50_ms: nearest_rank(&ms, 50),
        p95_ms: nearest_rank(&ms, 95),
        max_ms: ms[n - 1],
        mean_ms: mean,
        stddev_ms: variance.sqrt(),
    }
}

/// Nearest-rank median of all `samples` in milliseconds, ranking each timeout
/// as +infinity (slower than any reply).
///
/// +inf if more than half of the samples timed out; NaN if there are none. Used
/// by the gate ([`crate::gate`]): dropping timeouts, which are the slowest
/// samples, would bias the median down.
#[must_use]
pub fn median_with_timeouts_ms(samples: &[Option<Duration>]) -> f64 {
    if samples.is_empty() {
        return f64::NAN;
    }
    let mut ms: Vec<f64> = samples
        .iter()
        .map(|s| s.map_or(f64::INFINITY, |d| d.as_secs_f64() * 1000.0))
        .collect();
    ms.sort_by(f64::total_cmp);
    nearest_rank(&ms, 50)
}

/// Writes `sample,latency_ms` CSV: one row per sample, latency in milliseconds
/// with 3 decimals, and an empty field for a timeout.
///
/// # Errors
/// Returns any error from the underlying writer.
pub fn write_csv(w: &mut impl Write, samples: &[Option<Duration>]) -> std::io::Result<()> {
    writeln!(w, "sample,latency_ms")?;
    for (i, s) in samples.iter().enumerate() {
        match s {
            Some(d) => writeln!(w, "{i},{:.3}", d.as_secs_f64() * 1000.0)?,
            None => writeln!(w, "{i},")?,
        }
    }
    Ok(())
}

/// The comparison gate: true iff target B's median is more than one frame
/// (`1000 / refresh_hz` ms) above target A's.
///
/// A NaN median (no successful samples) makes the difference NaN, which is
/// not greater than the threshold, so this returns `false`; callers that need
/// a fail-safe gate must check for NaN themselves, as [`crate::gate`] does.
#[must_use]
pub fn gate_failed(p50_a: f64, p50_b: f64, refresh_hz: f64) -> bool {
    p50_b - p50_a > 1000.0 / refresh_hz
}

#[cfg(test)]
mod tests {
    use super::*;

    #[allow(clippy::unnecessary_wraps)] // reads better in sample lists, and in `map(ms)`
    fn ms(v: u64) -> Option<Duration> {
        Some(Duration::from_millis(v))
    }

    #[test]
    fn summary_of_known_values() {
        let s = summarize(&[ms(10), ms(20), ms(30), ms(40)]);
        assert_eq!((s.n, s.timeouts), (4, 0));
        assert!((s.min_ms - 10.0).abs() < 1e-9);
        assert!((s.p50_ms - 20.0).abs() < 1e-9);
        assert!((s.p95_ms - 40.0).abs() < 1e-9);
        assert!((s.max_ms - 40.0).abs() < 1e-9);
        assert!((s.mean_ms - 25.0).abs() < 1e-9);
        assert!((s.stddev_ms - 11.180_339_887).abs() < 1e-6);
    }

    #[test]
    fn p95_of_twenty_values_is_nineteenth_not_float_error() {
        let samples: Vec<_> = (1..=20).map(ms).collect();
        let s = summarize(&samples);
        assert!((s.p95_ms - 19.0).abs() < 1e-9);
        assert!((s.p50_ms - 10.0).abs() < 1e-9);
    }

    #[test]
    fn unsorted_input_is_handled() {
        let s = summarize(&[ms(30), ms(10), ms(20)]);
        assert!((s.min_ms - 10.0).abs() < 1e-9);
        assert!((s.p50_ms - 20.0).abs() < 1e-9);
        assert!((s.max_ms - 30.0).abs() < 1e-9);
    }

    #[test]
    fn timeouts_counted_separately() {
        let s = summarize(&[ms(10), None, ms(30)]);
        assert_eq!((s.n, s.timeouts), (2, 1));
        assert!((s.mean_ms - 20.0).abs() < 1e-9);
    }

    #[test]
    fn all_timeouts_gives_zero_n_and_nan_stats() {
        let s = summarize(&[None, None]);
        assert_eq!((s.n, s.timeouts), (0, 2));
        for v in [
            s.min_ms,
            s.p50_ms,
            s.p95_ms,
            s.max_ms,
            s.mean_ms,
            s.stddev_ms,
        ] {
            assert!(v.is_nan());
        }
    }

    #[test]
    fn gate_threshold() {
        // One frame at 60 Hz is 16.7 ms: a 17 ms gap fails, 16 ms passes.
        assert!(gate_failed(10.0, 27.0, 60.0));
        assert!(!gate_failed(10.0, 26.0, 60.0));
        // B faster than A always passes.
        assert!(!gate_failed(27.0, 10.0, 60.0));
    }

    #[test]
    fn median_with_timeouts_ranks_them_slowest() {
        // Over successful samples the median is 10; ranked +inf, the two
        // timeouts make it the 2nd of 4 sorted: 20.
        assert!((median_with_timeouts_ms(&[ms(20), None, ms(10), None]) - 20.0).abs() < 1e-9);
        assert!(median_with_timeouts_ms(&[ms(10), None, None]).is_infinite());
        assert!((median_with_timeouts_ms(&[ms(30), ms(10), ms(20)]) - 20.0).abs() < 1e-9);
        assert!(median_with_timeouts_ms(&[]).is_nan());
    }

    #[test]
    fn csv_has_header_and_blank_for_timeout() {
        let mut out = Vec::new();
        write_csv(&mut out, &[ms(10), None]).unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "sample,latency_ms\n0,10.000\n1,\n"
        );
    }
}
