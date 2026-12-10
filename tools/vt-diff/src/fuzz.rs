//! Properties of an engine that need no second engine, checked on random and adversarial streams: no panic, the
//! snapshot's size follows every resize, the cursor is inside the grid, history never exceeds the scrollback, and a
//! stream split at any point leaves the same screen and output as the stream fed whole. A property takes the engine as
//! an argument, so a faulty test engine can show each one failing. A finding is shrunk to a small stream.
//!
//! This module returns data and prints nothing; `main.rs` prints.

use std::fmt;
use std::panic::{AssertUnwindSafe, catch_unwind};

use crate::SCROLLBACK as DEFAULT_SCROLLBACK;
use crate::conformance::EngineUnderTest;
use crate::corpus::{self, Case, Rng, Step};
use crate::engine::{Engine, Output, Snap};
use crate::spec::{CaseConfig, Expect, SpecCase};

/// The scrollback the fuzz asks of every engine: small, so a short stream reaches the limit.
pub const SCROLLBACK: usize = 8;

/// Most engine runs one shrink may spend.
const SHRINK_BUDGET: usize = 3000;

/// Which property a stream broke.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Property {
    /// The engine panicked.
    Panic,
    /// The snapshot's size did not follow the resizes.
    Size,
    /// The cursor was outside the grid.
    Cursor,
    /// The history was longer than the scrollback.
    History,
    /// Splitting the stream changed the screen or the output.
    Chunking,
}

impl fmt::Display for Property {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Panic => "panic",
            Self::Size => "size",
            Self::Cursor => "cursor",
            Self::History => "history",
            Self::Chunking => "chunking",
        })
    }
}

/// One broken property, and what was seen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Violation {
    /// The property.
    pub property: Property,
    /// What was seen.
    pub detail: String,
}

/// Where streams come from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Generator {
    /// [`corpus::random`]: well-formed sequences.
    Random,
    /// [`corpus::random_bytes`]: bytes that are not well-formed sequences.
    Malformed,
}

impl Generator {
    /// Both generators.
    pub const ALL: [Self; 2] = [Self::Random, Self::Malformed];

    /// The stream for `seed`.
    #[must_use]
    pub fn stream(self, seed: u64) -> Case {
        match self {
            Self::Random => corpus::random(seed),
            Self::Malformed => corpus::random_bytes(seed),
        }
    }
}

impl fmt::Display for Generator {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Random => "random",
            Self::Malformed => "malformed",
        })
    }
}

/// The engine's case: the stream's grid and the fuzz scrollback.
fn spec_case(case: &Case) -> SpecCase {
    SpecCase {
        name: case.name.clone(),
        covers: Vec::new(),
        cols: case.cols,
        rows: case.rows,
        steps: Vec::new(),
        expect: Expect::default(),
        config: CaseConfig {
            scrollback: Some(SCROLLBACK),
            ..CaseConfig::default()
        },
        sources: Vec::new(),
        principle: 0,
    }
}

/// Runs `body`, turning a panic into a violation.
fn guarded<T>(body: impl FnOnce() -> Result<T, Violation>) -> Result<T, Violation> {
    match catch_unwind(AssertUnwindSafe(body)) {
        Ok(result) => result,
        Err(payload) => {
            let message = payload
                .downcast_ref::<&str>()
                .map(|s| (*s).to_owned())
                .or_else(|| payload.downcast_ref::<String>().cloned())
                .unwrap_or_else(|| "non-string payload".to_owned());
            Err(Violation {
                property: Property::Panic,
                detail: format!("panicked: {message}"),
            })
        }
    }
}

fn violation(property: Property, detail: String) -> Violation {
    Violation { property, detail }
}

/// The size, cursor and history properties of one snapshot of a `cols` by `rows` grid.
fn check_snapshot(snap: &Snap, (cols, rows): (usize, usize)) -> Result<(), Violation> {
    if snap.lines.len() != snap.history + rows {
        return Err(violation(
            Property::Size,
            format!(
                "{} lines, expected {} history + {rows} rows",
                snap.lines.len(),
                snap.history
            ),
        ));
    }
    if let Some((at, line)) = snap.lines.iter().enumerate().find(|(_, l)| l.len() != cols) {
        return Err(violation(
            Property::Size,
            format!("line {at} has {} cells, expected {cols}", line.len()),
        ));
    }
    let (row, col) = snap.cursor;
    if usize::try_from(row).map_or(true, |r| r >= rows) || col >= cols {
        return Err(violation(
            Property::Cursor,
            format!("cursor ({row}, {col}) outside {cols}x{rows}"),
        ));
    }
    if snap.history > SCROLLBACK {
        return Err(violation(
            Property::History,
            format!("history {} over the scrollback {SCROLLBACK}", snap.history),
        ));
    }
    Ok(())
}

/// Feeds the stream and checks the snapshot after every step: no panic, the size follows each resize, the cursor is
/// inside the grid, and the history stays within the scrollback.
///
/// # Errors
/// The first [`Violation`].
pub fn check_stream(engine: &dyn EngineUnderTest, case: &Case) -> Result<(), Violation> {
    guarded(|| {
        let mut term = engine.build(&spec_case(case));
        let mut size = (case.cols, case.rows);
        check_snapshot(&term.snap(), size)?;
        for step in &case.steps {
            match step {
                Step::Bytes(bytes) => term.feed(bytes),
                Step::Resize(cols, rows) => {
                    size = (*cols, *rows);
                    term.resize(*cols, *rows);
                }
            }
            check_snapshot(&term.snap(), size)?;
            term.take_output();
        }
        Ok(())
    })
}

/// Where to cut `bytes`, by strategy `mode` (0 at seeded points, 1 at every byte, 2 after every byte that opens or
/// continues a sequence or a scalar, so a cut falls between ESC and `[`, inside parameters, inside a UTF-8 scalar and
/// inside a string). A cut is the index of the first byte of the next chunk.
fn cuts(bytes: &[u8], mode: u64, rng: &mut Rng) -> Vec<usize> {
    let len = bytes.len();
    if len < 2 {
        return Vec::new();
    }
    match mode {
        0 => {
            #[allow(clippy::cast_possible_truncation)]
            // a chunk position is below the stream's length
            let mut points: Vec<usize> = (0..=rng.below(8))
                .map(|_| 1 + rng.below(len as u64) as usize)
                .filter(|p| *p < len)
                .collect();
            points.sort_unstable();
            points.dedup();
            points
        }
        1 => (1..len).collect(),
        _ => (1..len)
            .filter(|&i| matches!(bytes[i - 1], 0x1b | b'[' | b']' | b';' | b'?' | 0x80..=0xff))
            .collect(),
    }
}

/// What the stream left: the snapshot and the output.
struct Outcome {
    snap: Snap,
    output: Vec<Output>,
}

/// Feeds the stream, each bytes step as the chunks `cut` makes of it.
fn run_chunked(
    engine: &dyn EngineUnderTest,
    case: &Case,
    mut cut: impl FnMut(&[u8]) -> Vec<usize>,
) -> Outcome {
    let mut term: Box<dyn Engine> = engine.build(&spec_case(case));
    let mut output = Vec::new();
    for step in &case.steps {
        match step {
            Step::Bytes(bytes) => {
                let mut from = 0;
                for at in cut(bytes).into_iter().chain([bytes.len()]) {
                    if at > from {
                        term.feed(&bytes[from..at]);
                        from = at;
                    }
                }
            }
            Step::Resize(cols, rows) => term.resize(*cols, *rows),
        }
        output.extend(term.take_output());
    }
    Outcome {
        snap: term.snap(),
        output,
    }
}

/// Feeds the stream whole, and again split three ways (at seeded points, at every byte, and after every byte that
/// leaves a sequence or a scalar open), and compares the snapshot and the output.
///
/// # Errors
/// The first [`Violation`]; a panic is one.
pub fn check_chunking(
    engine: &dyn EngineUnderTest,
    case: &Case,
    seed: u64,
) -> Result<(), Violation> {
    guarded(|| {
        let whole = run_chunked(engine, case, |_| Vec::new());
        for mode in 0..3u64 {
            let mut rng = Rng::new(seed ^ (mode + 1).wrapping_mul(0xa076_1d64_78bd_642f));
            let split = run_chunked(engine, case, |bytes| cuts(bytes, mode, &mut rng));
            let mut differences = Snap::diff(&whole.snap, &split.snap, "whole", "split");
            if whole.snap.pending_wrap != split.snap.pending_wrap {
                differences.push(format!(
                    "pending wrap: whole {} split {}",
                    whole.snap.pending_wrap, split.snap.pending_wrap
                ));
            }
            if whole.output != split.output {
                differences.push(format!(
                    "output: whole {:?} split {:?}",
                    whole.output, split.output
                ));
            }
            if let Some(first) = differences.first() {
                return Err(violation(
                    Property::Chunking,
                    format!("split mode {mode}: {first}"),
                ));
            }
        }
        Ok(())
    })
}

/// Every property on one stream: the per-step checks, then chunking.
fn check_all(engine: &dyn EngineUnderTest, case: &Case, seed: u64) -> Result<(), Violation> {
    check_stream(engine, case)?;
    check_chunking(engine, case, seed)
}

/// A stream that broke a property, with the smallest stream found that breaks the same one.
#[derive(Clone, Debug)]
pub struct Finding {
    /// Which generator made the stream.
    pub generator: Generator,
    /// The seed that made it.
    pub seed: u64,
    /// What it broke, on the full stream.
    pub violation: Violation,
    /// The shrunk stream.
    pub shrunk: Case,
}

/// The result of a fuzz run.
#[derive(Debug, Default)]
pub struct FuzzReport {
    /// Streams fed.
    pub streams: usize,
    /// Streams that broke a property.
    pub findings: Vec<Finding>,
}

/// Feeds `n` streams of each generator, from `seed` up, and shrinks each that breaks a property.
#[must_use]
pub fn fuzz(engine: &dyn EngineUnderTest, seed: u64, n: usize) -> FuzzReport {
    let mut report = FuzzReport::default();
    for i in 0..n {
        let seed = seed.wrapping_add(i as u64);
        for generator in Generator::ALL {
            let case = generator.stream(seed);
            report.streams += 1;
            let Err(violation) = check_all(engine, &case, seed) else {
                continue;
            };
            // The same break: for a panic, the same message, so the shrink does not slide to another panic.
            let same = |v: &Violation| {
                v.property == violation.property
                    && (v.property != Property::Panic || v.detail == violation.detail)
            };
            let shrunk = shrink(&case, &|trial| {
                check_all(engine, trial, seed).is_err_and(|v| same(&v))
            });
            report.findings.push(Finding {
                generator,
                seed,
                violation,
                shrunk,
            });
        }
    }
    report
}

/// The smallest stream `fails` still accepts that greedy removal finds: whole steps first, then runs of bytes of
/// each bytes step, halving the run. `fails` must accept `case`. Bounded to a fixed number of runs.
#[must_use]
pub fn shrink(case: &Case, fails: &dyn Fn(&Case) -> bool) -> Case {
    let mut budget = SHRINK_BUDGET;
    let mut accepts = |trial: &Case| {
        if budget == 0 {
            return false;
        }
        budget -= 1;
        fails(trial)
    };
    let mut best = case.clone();
    let mut i = 0;
    while i < best.steps.len() {
        let mut trial = best.clone();
        trial.steps.remove(i);
        if accepts(&trial) {
            best = trial;
        } else {
            i += 1;
        }
    }
    for index in 0..best.steps.len() {
        let mut run = match &best.steps[index] {
            Step::Bytes(bytes) => bytes.len() / 2,
            Step::Resize(..) => continue,
        };
        while run >= 1 {
            let mut at = 0;
            while let Step::Bytes(bytes) = &best.steps[index] {
                if at >= bytes.len() {
                    break;
                }
                let mut trial = best.clone();
                if let Step::Bytes(cut) = &mut trial.steps[index] {
                    cut.drain(at..(at + run).min(bytes.len()));
                }
                if accepts(&trial) {
                    best = trial;
                } else {
                    at += run;
                }
            }
            run /= 2;
        }
    }
    best.steps
        .retain(|s| !matches!(s, Step::Bytes(bytes) if bytes.is_empty()));
    best
}

/// The stream as text: bytes escaped as in a Rust byte string, resizes as `<resize COLSxROWS>`.
#[must_use]
pub fn show(case: &Case) -> String {
    use std::fmt::Write as _;
    let mut out = String::new();
    for step in &case.steps {
        match step {
            Step::Bytes(bytes) => {
                let _ = write!(out, "{}", bytes.escape_ascii());
            }
            Step::Resize(cols, rows) => {
                let _ = write!(out, "<resize {cols}x{rows}>");
            }
        }
    }
    out
}

const _: () = assert!(DEFAULT_SCROLLBACK > SCROLLBACK);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mode_two_cuts_where_a_sequence_or_scalar_is_open() {
        let mut rng = Rng::new(1);
        // Between ESC and `[`, and after the `;` inside parameters.
        assert_eq!(cuts(b"\x1b[1;2H", 2, &mut rng), [1, 2, 4]);
        // Inside a UTF-8 scalar: after the lead byte and after the first continuation byte.
        assert_eq!(cuts("中x".as_bytes(), 2, &mut rng), [1, 2, 3]);
        // Inside an OSC string: after `]` and after the `;`.
        assert_eq!(cuts(b"\x1b]0;t\x07", 2, &mut rng), [1, 2, 4]);
    }

    #[test]
    fn mode_one_cuts_everywhere_and_so_before_a_pending_wrap() {
        let mut rng = Rng::new(1);
        // On four columns "abcd" leaves the wrap pending; the cut at 4 falls just before the next character.
        assert!(cuts(b"abcde", 1, &mut rng).contains(&4));
        assert_eq!(cuts(b"abcde", 1, &mut rng), [1, 2, 3, 4]);
    }

    #[test]
    fn mode_zero_cuts_inside_the_stream_at_seeded_points() {
        let bytes = [b'a'; 50];
        let mut any = false;
        for seed in 0..20 {
            let points = cuts(&bytes, 0, &mut Rng::new(seed));
            assert!(points.windows(2).all(|w| w[0] < w[1]), "{points:?}");
            assert!(points.iter().all(|p| (1..50).contains(p)), "{points:?}");
            any |= !points.is_empty();
        }
        assert!(any, "no seed produced a cut");
        assert_eq!(cuts(b"a", 0, &mut Rng::new(1)), Vec::<usize>::new());
    }
}
