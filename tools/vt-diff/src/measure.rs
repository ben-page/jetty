//! Parse throughput and memory of the engines.

use std::fmt::{self, Write as _};
use std::num::NonZeroUsize;
use std::path::Path;
use std::time::Instant;

use crate::conformance::EngineUnderTest;
use crate::engine::Engine;
use crate::spec::{CaseConfig, Expect, SpecCase};
use crate::{Error, corpus};

/// The grid every measurement runs on, columns by rows.
pub const GRID: (usize, usize) = (103, 28);

/// Lines `mem` feeds into the scrollback.
pub const MEM_LINES: u32 = 200_000;

/// The Plan B parse payloads at the measurement grid, about 1 MiB each.
#[must_use]
pub fn payloads() -> Vec<(&'static str, Vec<u8>)> {
    corpus::bench_payloads(GRID.0, GRID.1)
}

/// One engine, built at the measurement grid and scrollback, fed bytes.
pub struct Feeder {
    name: String,
    engine: Box<dyn Engine>,
}

impl fmt::Debug for Feeder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Feeder")
            .field("engine", &self.name)
            .finish_non_exhaustive()
    }
}

impl Feeder {
    /// A fresh engine of `engine`'s kind, with the default scrollback.
    #[must_use]
    pub fn new(engine: &dyn EngineUnderTest) -> Self {
        let (cols, rows) = GRID;
        let case = SpecCase {
            name: "measure".to_owned(),
            covers: Vec::new(),
            cols,
            rows,
            steps: Vec::new(),
            expect: Expect::default(),
            config: CaseConfig::default(),
            sources: Vec::new(),
            principle: 0,
        };
        Self {
            name: engine.name().to_owned(),
            engine: engine.build(&case),
        }
    }

    /// Feeds `bytes` to the engine.
    pub fn feed(&mut self, bytes: &[u8]) {
        self.engine.feed(bytes);
    }

    /// A hash of the engine's whole snapshot: equal before and after a change that must not alter behavior.
    #[must_use]
    pub fn fingerprint(&self) -> u64 {
        let mut hasher = Fnv1a::new();
        // Writing into a hasher cannot fail.
        let _ = write!(hasher, "{:?}", self.engine.snap());
        hasher.0
    }
}

/// The fingerprint of every payload on a fresh `engine`, fed the payload once.
#[must_use]
pub fn fingerprints(engine: &dyn EngineUnderTest) -> Vec<(&'static str, u64)> {
    payloads()
        .into_iter()
        .map(|(name, payload)| {
            let mut feeder = Feeder::new(engine);
            feeder.feed(&payload);
            (name, feeder.fingerprint())
        })
        .collect()
}

/// FNV-1a, 64 bit, fed through [`fmt::Write`] so a snapshot is hashed without being one string.
struct Fnv1a(u64);

impl Fnv1a {
    const OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0100_0000_01b3;

    fn new() -> Self {
        Self(Self::OFFSET)
    }
}

impl fmt::Write for Fnv1a {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        for byte in text.bytes() {
            self.0 = (self.0 ^ u64::from(byte)).wrapping_mul(Self::PRIME);
        }
        Ok(())
    }
}

/// One row of the parse-throughput table.
#[derive(Debug)]
pub struct BenchRow {
    /// Payload name.
    pub name: &'static str,
    /// Each engine's name and parse throughput, MiB/s, in the order the engines were given.
    pub rates: Vec<(String, f64)>,
}

impl BenchRow {
    /// `engine`'s throughput, MiB/s; NaN when the engine was not measured.
    #[must_use]
    pub fn rate(&self, engine: &str) -> f64 {
        self.rates
            .iter()
            .find(|(name, _)| name == engine)
            .map_or(f64::NAN, |(_, rate)| *rate)
    }
}

/// Parse throughput on the Plan B payloads, every engine given (best of seven rounds).
#[must_use]
#[allow(clippy::cast_precision_loss)] // payload sizes are far below 2^52
pub fn bench(engines: &[Box<dyn EngineUnderTest>]) -> Vec<BenchRow> {
    const ROUNDS: usize = 7;
    let mut rows = Vec::new();
    for (name, payload) in payloads() {
        let mib = payload.len() as f64 / (1024.0 * 1024.0);
        // Warm first: fills scrollback so every round measures the steady state.
        let best = |engine: &dyn EngineUnderTest| {
            let mut feeder = Feeder::new(engine);
            feeder.feed(&payload);
            let mut best = f64::MAX;
            for _ in 0..ROUNDS {
                let t = Instant::now();
                feeder.feed(&payload);
                best = best.min(t.elapsed().as_secs_f64());
            }
            mib / best
        };
        rows.push(BenchRow {
            name,
            rates: engines
                .iter()
                .map(|e| (e.name().to_owned(), best(e.as_ref())))
                .collect(),
        });
    }
    rows
}

/// Median ratio above which the engine under test is "slower" (`scripts/bench-ab.sh`).
pub const SLOWER_RATIO: f64 = 1.10;

/// Median ratio below which the engine under test is "faster" (`scripts/bench-ab.sh`).
pub const FASTER_RATIO: f64 = 0.90;

/// Feeds of the payload timed as one sample.
pub const FEEDS_PER_SAMPLE: usize = 8;

/// Timings in seconds: non-empty, finite, non-negative, kept sorted.
#[derive(Debug, Clone)]
pub struct Samples {
    secs: Vec<f64>,
}

impl Samples {
    /// The samples, or `None` when `secs` is empty or holds a negative or non-finite value.
    #[must_use]
    pub fn new(mut secs: Vec<f64>) -> Option<Self> {
        if secs.is_empty() || secs.iter().any(|s| !s.is_finite() || *s < 0.0) {
            return None;
        }
        secs.sort_by(f64::total_cmp);
        Some(Self { secs })
    }

    /// The median; the mean of the two middle values for an even count.
    #[must_use]
    pub fn median(&self) -> f64 {
        let mid = self.secs.len() / 2;
        if self.secs.len() % 2 == 1 {
            self.secs[mid]
        } else {
            f64::midpoint(self.secs[mid - 1], self.secs[mid])
        }
    }

    /// The smallest sample.
    #[must_use]
    pub fn min(&self) -> f64 {
        self.secs[0]
    }

    /// The largest sample.
    #[must_use]
    pub fn max(&self) -> f64 {
        self.secs[self.secs.len() - 1]
    }

    /// How many samples there are.
    #[must_use]
    pub fn count(&self) -> usize {
        self.secs.len()
    }
}

/// How one engine's timings compare with another's, by `scripts/bench-ab.sh`'s rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// Median ratio above [`SLOWER_RATIO`] and the minimum above the baseline's maximum.
    Slower,
    /// Median ratio below [`FASTER_RATIO`] and the maximum below the baseline's minimum.
    Faster,
    /// Neither.
    NoChange,
}

impl fmt::Display for Verdict {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Slower => "slower",
            Self::Faster => "faster",
            Self::NoChange => "no measurable change",
        })
    }
}

/// The verdict on `b` against the baseline `a`.
#[must_use]
pub fn verdict(a: &Samples, b: &Samples) -> Verdict {
    let ratio = b.median() / a.median();
    if ratio > SLOWER_RATIO && b.min() > a.max() {
        Verdict::Slower
    } else if ratio < FASTER_RATIO && b.max() < a.min() {
        Verdict::Faster
    } else {
        Verdict::NoChange
    }
}

/// Both engines' timings on one payload.
#[derive(Debug, Clone)]
pub struct AbRow {
    /// Payload name.
    pub payload: &'static str,
    /// The baseline's samples.
    pub a: Samples,
    /// The engine under test's samples.
    pub b: Samples,
}

impl AbRow {
    /// `b`'s median over `a`'s.
    #[must_use]
    pub fn ratio(&self) -> f64 {
        self.b.median() / self.a.median()
    }

    /// The verdict on `b`.
    #[must_use]
    pub fn verdict(&self) -> Verdict {
        verdict(&self.a, &self.b)
    }
}

/// Times `b` against the baseline `a` on every Plan B payload, `rounds` interleaved rounds each.
#[must_use]
pub fn bench_ab(
    a: &dyn EngineUnderTest,
    b: &dyn EngineUnderTest,
    rounds: NonZeroUsize,
) -> Vec<AbRow> {
    bench_ab_on(&payloads(), a, b, rounds, FEEDS_PER_SAMPLE)
}

/// Per payload: two fresh engines, one warm-up feed each, then rounds that time `feeds_per_sample` feeds per side.
/// `a` goes first on odd rounds (counting from 1) and `b` on even ones, so drift and cache warmth hit both.
fn bench_ab_on(
    payloads: &[(&'static str, Vec<u8>)],
    a: &dyn EngineUnderTest,
    b: &dyn EngineUnderTest,
    rounds: NonZeroUsize,
    feeds_per_sample: usize,
) -> Vec<AbRow> {
    let time = |feeder: &mut Feeder, payload: &[u8]| {
        let start = Instant::now();
        for _ in 0..feeds_per_sample {
            feeder.feed(payload);
        }
        start.elapsed().as_secs_f64()
    };
    payloads
        .iter()
        .map(|(name, payload)| {
            let (mut fa, mut fb) = (Feeder::new(a), Feeder::new(b));
            fa.feed(payload);
            fb.feed(payload);
            let (mut secs_a, mut secs_b) = (Vec::new(), Vec::new());
            for round in 1..=rounds.get() {
                if round % 2 == 1 {
                    secs_a.push(time(&mut fa, payload));
                    secs_b.push(time(&mut fb, payload));
                } else {
                    secs_b.push(time(&mut fb, payload));
                    secs_a.push(time(&mut fa, payload));
                }
            }
            #[expect(
                clippy::expect_used,
                reason = "invariant: rounds is non-zero and elapsed times are finite and non-negative"
            )]
            AbRow {
                payload: name,
                a: Samples::new(secs_a).expect("at least one finite sample"),
                b: Samples::new(secs_b).expect("at least one finite sample"),
            }
        })
        .collect()
}

/// Resident-set growth after [`MEM_LINES`] lines into 10,000 lines of scrollback at 103x28.
#[derive(Debug)]
pub struct MemReport {
    /// RSS before the engine exists, KiB.
    pub before: u64,
    /// RSS after the lines were fed, KiB.
    pub after: u64,
}

impl MemReport {
    /// What the engine added, KiB.
    #[must_use]
    pub fn engine_kib(&self) -> u64 {
        self.after.saturating_sub(self.before)
    }
}

/// Measures one engine's memory.
///
/// # Errors
/// [`Error::ReadRss`] or [`Error::NoRss`] when the resident set size cannot be read.
pub fn mem(engine: &dyn EngineUnderTest) -> Result<MemReport, Error> {
    let mut payload = Vec::new();
    for i in 1..=MEM_LINES {
        payload.extend_from_slice(format!("{i}\r\n").as_bytes());
    }
    let before = rss_kib()?;
    let mut feeder = Feeder::new(engine);
    feeder.feed(&payload);
    let after = rss_kib()?;
    std::hint::black_box(feeder);
    Ok(MemReport { before, after })
}

/// The line `vt-diff mem <engine>` prints, which `parse_mem_line` reads back.
#[must_use]
pub fn format_mem_line(engine: &str, report: &MemReport) -> String {
    format!(
        "{}: rss before {} KiB, after {} KiB, engine ~{} KiB",
        engine,
        report.before,
        report.after,
        report.engine_kib()
    )
}

/// The memory (KiB) of `engine` from a line `format_mem_line` wrote; `None` for any other text,
/// including a line for another engine.
#[must_use]
pub fn parse_mem_line(line: &str, engine: &str) -> Option<u64> {
    let (name, rest) = line.split_once(": rss before ")?;
    if name != engine {
        return None;
    }
    let (_, kib) = rest.split_once(", engine ~")?;
    kib.strip_suffix(" KiB")?.parse().ok()
}

fn rss_kib() -> Result<u64, Error> {
    let status = std::fs::read_to_string(Path::new("/proc/self/status")).map_err(Error::ReadRss)?;
    status
        .lines()
        .find(|l| l.starts_with("VmRSS:"))
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|v| v.parse().ok())
        .ok_or(Error::NoRss)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reference::EngineKind;

    #[test]
    fn feeder_builds_every_engine() {
        for kind in EngineKind::ALL {
            Feeder::new(&kind).feed(b"ab\r\n");
        }
    }

    #[test]
    fn payloads_are_the_five_plan_b_payloads() {
        let payloads = payloads();
        let names: Vec<_> = payloads.iter().map(|(name, _)| *name).collect();
        assert_eq!(
            names,
            [
                "scrolling",
                "scrolling_fullscreen",
                "dense_cells",
                "text",
                "unicode"
            ]
        );
        for (name, bytes) in &payloads {
            assert!(bytes.len() >= 1 << 20, "{name} is {} bytes", bytes.len());
        }
    }

    #[test]
    fn mem_line_round_trips() {
        let report = MemReport {
            before: 100,
            after: 8_800,
        };
        for kind in EngineKind::ALL {
            assert_eq!(
                parse_mem_line(&format_mem_line(kind.name(), &report), kind.name()),
                Some(8_700)
            );
        }
        assert_eq!(
            format_mem_line("rio", &report),
            "rio: rss before 100 KiB, after 8800 KiB, engine ~8700 KiB"
        );
        assert_eq!(
            parse_mem_line(
                "rio: rss before 1 KiB, after 2 KiB, engine ~1 KiB",
                "jetty-vt"
            ),
            None
        );
    }

    #[test]
    fn mem_line_parse_rejects_other_text() {
        for line in [
            "",
            "rio: rss before 1 KiB",
            "vim: rss before 1 KiB, after 2 KiB, engine ~1 KiB",
            "rio: rss before 1 KiB, after 2 KiB, engine ~x KiB",
        ] {
            assert_eq!(parse_mem_line(line, "rio"), None, "{line:?}");
        }
    }

    fn fnv(chunks: &[&str]) -> u64 {
        let mut hasher = Fnv1a::new();
        for chunk in chunks {
            hasher.write_str(chunk).unwrap();
        }
        hasher.0
    }

    #[test]
    fn fnv1a_matches_the_reference_vectors() {
        assert_eq!(fnv(&[""]), 0xcbf2_9ce4_8422_2325);
        assert_eq!(fnv(&["a"]), 0xaf63_dc4c_8601_ec8c);
        assert_eq!(fnv(&["foobar"]), 0x8594_4171_f739_67e8);
        assert_eq!(fnv(&["foo", "bar"]), 0x8594_4171_f739_67e8);
    }

    #[test]
    fn fingerprint_changes_with_the_screen_and_repeats_without() {
        let fed = |bytes: &[u8]| {
            let mut feeder = Feeder::new(&EngineKind::JettyVt);
            feeder.feed(bytes);
            feeder.fingerprint()
        };
        assert_eq!(fed(b"ab"), fed(b"ab"));
        assert_ne!(fed(b"ab"), fed(b"ac"));
    }

    fn s(v: &[f64]) -> Samples {
        Samples::new(v.to_vec()).unwrap()
    }

    fn n(rounds: usize) -> NonZeroUsize {
        NonZeroUsize::new(rounds).unwrap()
    }

    fn close(x: f64, y: f64) -> bool {
        (x - y).abs() < 1e-12
    }

    #[test]
    fn samples_reject_empty_and_non_finite() {
        for v in [vec![], vec![1.0, f64::NAN], vec![f64::INFINITY], vec![-1.0]] {
            assert!(Samples::new(v.clone()).is_none(), "{v:?}");
        }
    }

    #[test]
    fn median_min_max() {
        let odd = s(&[3.0, 1.0, 2.0]);
        assert!(close(odd.median(), 2.0));
        assert!(close(odd.min(), 1.0));
        assert!(close(odd.max(), 3.0));
        let even = s(&[4.0, 1.0, 3.0, 2.0]);
        assert!(close(even.median(), 2.5));
        assert_eq!(even.count(), 4);
    }

    #[test]
    fn clearly_slower_is_slower() {
        let a = s(&[1.0, 1.01, 1.02]);
        let b = s(&[1.20, 1.21, 1.22]);
        assert_eq!(verdict(&a, &b), Verdict::Slower);
    }

    #[test]
    fn clearly_faster_is_faster() {
        let a = s(&[1.20, 1.21, 1.22]);
        let b = s(&[1.0, 1.01, 1.02]);
        assert_eq!(verdict(&a, &b), Verdict::Faster);
    }

    #[test]
    fn slower_needs_both_the_ratio_and_disjoint_ranges() {
        let overlapping = verdict(&s(&[1.0, 1.0, 2.0]), &s(&[1.3, 1.3, 1.3]));
        assert_eq!(overlapping, Verdict::NoChange);
        let small = verdict(&s(&[1.0, 1.0, 1.0]), &s(&[1.05, 1.05, 1.05]));
        assert_eq!(small, Verdict::NoChange);
    }

    #[test]
    fn ratio_at_the_threshold_is_no_change() {
        let one = s(&[1.0; 3]);
        assert_eq!(verdict(&one, &s(&[1.1; 3])), Verdict::NoChange);
        assert_eq!(verdict(&one, &s(&[0.9; 3])), Verdict::NoChange);
    }

    #[test]
    fn verdict_names() {
        assert_eq!(Verdict::Slower.to_string(), "slower");
        assert_eq!(Verdict::Faster.to_string(), "faster");
        assert_eq!(Verdict::NoChange.to_string(), "no measurable change");
    }

    #[test]
    fn ab_row_ratio_is_b_over_a() {
        let row = AbRow {
            payload: "x",
            a: s(&[2.0; 3]),
            b: s(&[3.0; 3]),
        };
        assert!(close(row.ratio(), 1.5));
        assert_eq!(row.verdict(), Verdict::Slower);
    }

    #[test]
    fn bench_ab_measures_every_payload_and_round() {
        let payloads = [("x", b"ab\r\n".repeat(64)), ("y", b"y\r\n".repeat(64))];
        for (a, b) in [
            (EngineKind::Rio, EngineKind::JettyVt),
            (EngineKind::Rio, EngineKind::Rio),
        ] {
            let rows = bench_ab_on(&payloads, &a, &b, n(3), 1);
            let names: Vec<_> = rows.iter().map(|r| r.payload).collect();
            assert_eq!(names, ["x", "y"]);
            for row in &rows {
                assert_eq!(row.a.count(), 3);
                assert_eq!(row.b.count(), 3);
                assert!(row.a.min() >= 0.0 && row.b.min() >= 0.0);
            }
        }
    }
}
