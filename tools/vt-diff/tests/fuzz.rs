//! Fuzzing jetty-vt on streams that need no second engine: each property takes the engine as an argument, and a
//! faulty test engine shows each one failing before it is trusted on jetty-vt.

use vt_diff::Case;
use vt_diff::conformance::EngineUnderTest;
use vt_diff::corpus;
use vt_diff::engine::{Engine, JettyVt, JettyVtUnderTest, Output, Snap};
use vt_diff::fuzz::{
    self, Generator, Property, Violation, check_chunking, check_stream, fuzz as run_fuzz,
};
use vt_diff::spec::SpecCase;

/// Streams of each kind the fixed set feeds (see the report for the time this costs).
const STREAMS: u64 = 200;

/// Seeds skipped by name because jetty-vt fails a property on them; each has a bug issue.
const SKIPPED: &Skip = &[];

/// What the faulty engine gets wrong.
#[derive(Clone, Copy)]
enum Fault {
    /// Panics when a fed chunk holds this byte.
    PanicOn(u8),
    /// A resize changes nothing.
    IgnoresResize,
    /// The cursor is reported one column past the grid.
    CursorOutside,
    /// Keeps more history than the case allows.
    KeepsTooMuchHistory,
    /// Drops a chunk of one byte, so chunking changes the screen.
    DropsSingleBytes,
    /// Drops a chunk of two or more bytes that ends in ESC: only a split after an ESC shows it.
    DropsChunksEndingInEsc,
    /// After a step fed in two chunks, reports the opposite pending wrap.
    FlipsPendingWrap,
    /// After a step fed in two chunks, loses the output.
    LosesOutput,
}

struct Faulty(Fault);

struct FaultyEngine {
    fault: Fault,
    inner: JettyVt,
    cols: usize,
    /// A chunk was fed since the output was last taken.
    fed: bool,
    /// A step was fed in more than one chunk.
    split: bool,
}

impl EngineUnderTest for Faulty {
    fn name(&self) -> &'static str {
        "faulty"
    }

    fn supports(&self, _case: &SpecCase) -> Result<(), String> {
        Ok(())
    }

    fn build(&self, case: &SpecCase) -> Box<dyn Engine> {
        let inner = match self.0 {
            Fault::KeepsTooMuchHistory => JettyVt::new(case.cols, case.rows, 10_000),
            _ => JettyVt::for_case(case),
        };
        Box::new(FaultyEngine {
            fault: self.0,
            inner,
            cols: case.cols,
            fed: false,
            split: false,
        })
    }
}

impl Engine for FaultyEngine {
    fn feed(&mut self, bytes: &[u8]) {
        match self.fault {
            Fault::PanicOn(marker) if bytes.contains(&marker) => panic!("faulty engine hit marker"),
            Fault::DropsSingleBytes if bytes.len() == 1 => return,
            Fault::DropsChunksEndingInEsc if bytes.len() > 1 && bytes.last() == Some(&0x1b) => {
                return;
            }
            _ => {}
        }
        if self.fed {
            self.split = true;
        }
        self.fed = true;
        self.inner.feed(bytes);
    }

    fn resize(&mut self, cols: usize, rows: usize) {
        if !matches!(self.fault, Fault::IgnoresResize) {
            self.inner.resize(cols, rows);
        }
    }

    fn snap(&self) -> Snap {
        let mut snap = self.inner.snap();
        if matches!(self.fault, Fault::CursorOutside) {
            snap.cursor.1 = snap.lines.first().map_or(self.cols, Vec::len);
        }
        if matches!(self.fault, Fault::FlipsPendingWrap) && self.split {
            snap.pending_wrap = !snap.pending_wrap;
        }
        snap
    }

    fn take_output(&mut self) -> Vec<Output> {
        self.fed = false;
        let output = self.inner.take_output();
        if matches!(self.fault, Fault::LosesOutput) && self.split {
            return Vec::new();
        }
        output
    }
}

/// The first violation a check finds over the first `n` seeds of a generator.
fn first_violation(
    engine: &dyn EngineUnderTest,
    generator: Generator,
    n: u64,
    check: impl Fn(&dyn EngineUnderTest, &Case, u64) -> Result<(), Violation>,
) -> Option<Violation> {
    (1..=n).find_map(|seed| check(engine, &generator.stream(seed), seed).err())
}

fn stream_check(engine: &dyn EngineUnderTest, case: &Case, _seed: u64) -> Result<(), Violation> {
    check_stream(engine, case)
}

/// A stream a wrapper skips, by generator and seed.
type Skip = [(Generator, u64)];

fn skipped(skip: &Skip, generator: Generator, seed: u64) -> bool {
    skip.iter().any(|(g, s)| *g == generator && *s == seed)
}

fn describe(seed: u64, v: &Violation, case: &Case) -> String {
    format!(
        "seed {seed}: {}: {}\n  {}",
        v.property,
        v.detail,
        fuzz::show(case)
    )
}

/// One failure per stream of the fixed set that breaks a per-step property on `engine`.
fn survive(engine: &dyn EngineUnderTest, generator: Generator, skip: &Skip) -> Vec<String> {
    (1..=STREAMS)
        .filter(|seed| !skipped(skip, generator, *seed))
        .filter_map(|seed| {
            let case = generator.stream(seed);
            check_stream(engine, &case)
                .err()
                .map(|v| describe(seed, &v, &case))
        })
        .collect()
}

/// One failure per stream of the fixed set (both generators) that chunking changes on `engine`.
fn chunking(engine: &dyn EngineUnderTest, skip: &Skip) -> Vec<String> {
    let mut failures = Vec::new();
    for generator in Generator::ALL {
        for seed in (1..=STREAMS).filter(|seed| !skipped(skip, generator, *seed)) {
            let case = generator.stream(seed);
            if let Err(v) = check_chunking(engine, &case, seed) {
                failures.push(describe(seed, &v, &case));
            }
        }
    }
    failures
}

/// Whether any failure was reported.
fn found(failures: &[String]) -> bool {
    !failures.is_empty()
}

fn assert_clean(what: &str, failures: &[String]) {
    assert!(
        failures.is_empty(),
        "{what}: {} failures\n{}",
        failures.len(),
        failures.join("\n")
    );
}

#[test]
fn jetty_vt_survives_random_streams() {
    assert_clean(
        "random streams",
        &survive(&JettyVtUnderTest, Generator::Random, SKIPPED),
    );
}

#[test]
fn jetty_vt_survives_malformed_streams() {
    assert_clean(
        "malformed streams",
        &survive(&JettyVtUnderTest, Generator::Malformed, SKIPPED),
    );
}

#[test]
fn chunking_does_not_change_the_snapshot() {
    assert_clean("chunking", &chunking(&JettyVtUnderTest, SKIPPED));
}

#[test]
fn the_fixed_set_wrappers_fail_on_a_faulty_engine() {
    let panics = Faulty(Fault::PanicOn(b'0'));
    assert!(found(&survive(&panics, Generator::Random, &[])));
    assert!(found(&survive(
        &Faulty(Fault::PanicOn(0xff)),
        Generator::Malformed,
        &[]
    )));
    assert!(found(&chunking(&Faulty(Fault::DropsSingleBytes), &[])));
    // Skipping every seed by name silences the failure, so a skip is what a skip says.
    let all: Vec<(Generator, u64)> = Generator::ALL
        .iter()
        .flat_map(|g| (1..=STREAMS).map(move |s| (*g, s)))
        .collect();
    assert!(!found(&survive(&panics, Generator::Random, &all)));
    assert!(!found(&chunking(&Faulty(Fault::DropsSingleBytes), &all)));
    // One seed skipped leaves the rest checked.
    let failing = survive(&panics, Generator::Random, &[]).len();
    let one = survive(&panics, Generator::Random, &[(Generator::Random, 1)]).len();
    assert_eq!(
        one + 1,
        failing,
        "seed 1 holds a 0 and every other seed is still counted"
    );
}

#[allow(clippy::expect_used)] // a test helper
fn chunk_violation(fault: Fault, generator: Generator, n: u64) -> Violation {
    first_violation(&Faulty(fault), generator, n, |e, c, s| {
        check_chunking(e, c, s)
    })
    .expect("the fault breaks chunking")
}

#[test]
fn split_after_an_esc_is_shown_failing() {
    let v = chunk_violation(Fault::DropsChunksEndingInEsc, Generator::Malformed, 50);
    assert_eq!(v.property, Property::Chunking);
    assert!(!v.detail.contains("split mode 1"), "{}", v.detail);
}

#[test]
fn the_pending_wrap_comparison_is_shown_failing() {
    let v = chunk_violation(Fault::FlipsPendingWrap, Generator::Random, 20);
    assert!(v.detail.contains("pending wrap"), "{}", v.detail);
}

#[test]
fn the_output_comparison_is_shown_failing() {
    let v = chunk_violation(Fault::LosesOutput, Generator::Malformed, 100);
    assert!(v.detail.contains("output"), "{}", v.detail);
}

#[test]
fn fuzz_reports_a_panic_with_a_shrunk_stream() {
    let report = run_fuzz(&Faulty(Fault::PanicOn(b'0')), 1, 10);
    let finding = report
        .findings
        .iter()
        .find(|f| f.violation.property == Property::Panic)
        .expect("the faulty engine panics on the digit 0, which the random streams hold");
    // One byte is the least stream that can still panic.
    assert_eq!(fuzz::show(&finding.shrunk), "0", "{finding:?}");
    assert!(check_stream(&Faulty(Fault::PanicOn(b'0')), &finding.shrunk).is_err());
}

#[test]
fn the_size_property_fails_on_an_engine_that_ignores_resize() {
    let v = first_violation(
        &Faulty(Fault::IgnoresResize),
        Generator::Random,
        100,
        stream_check,
    )
    .expect("an engine that ignores resize breaks the size property");
    assert_eq!(v.property, Property::Size, "{}", v.detail);
}

#[test]
fn the_cursor_property_fails_on_a_cursor_outside_the_grid() {
    let v = first_violation(
        &Faulty(Fault::CursorOutside),
        Generator::Random,
        10,
        stream_check,
    )
    .expect("a cursor past the last column breaks the cursor property");
    assert_eq!(v.property, Property::Cursor, "{}", v.detail);
}

#[test]
fn the_history_property_fails_on_an_engine_that_keeps_too_much() {
    let v = first_violation(
        &Faulty(Fault::KeepsTooMuchHistory),
        Generator::Random,
        100,
        stream_check,
    )
    .expect("an engine that ignores the scrollback limit breaks the history property");
    assert_eq!(v.property, Property::History, "{}", v.detail);
}

#[test]
fn the_chunking_property_fails_on_an_engine_that_drops_single_bytes() {
    let v = first_violation(
        &Faulty(Fault::DropsSingleBytes),
        Generator::Random,
        10,
        |e, c, s| check_chunking(e, c, s),
    )
    .expect("an engine that drops a one-byte chunk breaks the chunking property");
    assert_eq!(v.property, Property::Chunking, "{}", v.detail);
}

#[test]
fn the_panic_property_fails_on_an_engine_that_panics() {
    let v = first_violation(
        &Faulty(Fault::PanicOn(b'0')),
        Generator::Random,
        10,
        stream_check,
    )
    .expect("a panic is a violation");
    assert_eq!(v.property, Property::Panic, "{}", v.detail);
}

#[test]
fn the_generators_are_deterministic_and_the_malformed_ones_are_not_empty() {
    let flat = |c: &Case| fuzz::show(c);
    assert_eq!(
        flat(&corpus::random_bytes(3)),
        flat(&corpus::random_bytes(3))
    );
    assert_ne!(
        flat(&corpus::random_bytes(3)),
        flat(&corpus::random_bytes(4))
    );
    assert!(corpus::random_bytes(3).steps.len() > 1);
}

/// Whether the bytes end inside an escape sequence or a string.
fn ends_open(bytes: &[u8]) -> bool {
    let Some(esc) = bytes.iter().rposition(|b| *b == 0x1b) else {
        return false;
    };
    let rest = &bytes[esc + 1..];
    match rest.first() {
        None => true,
        Some(b'[') => rest[1..].iter().all(|b| (0x20..=0x3f).contains(b)),
        Some(b']' | b'P' | b'_' | b'^' | b'X') => !rest.contains(&0x07),
        _ => false,
    }
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.windows(needle.len()).any(|w| w == needle)
}

#[test]
fn the_malformed_generator_makes_every_adversarial_class() {
    let mut seen = std::collections::BTreeSet::new();
    for seed in 1..=STREAMS {
        let case = corpus::random_bytes(seed);
        let chunks: Vec<&Vec<u8>> = case
            .steps
            .iter()
            .filter_map(|s| match s {
                corpus::Step::Bytes(b) => Some(b),
                corpus::Step::Resize(..) => None,
            })
            .collect();
        for pair in case.steps.windows(2) {
            if let [
                corpus::Step::Bytes(before),
                corpus::Step::Resize(cols, rows),
            ] = pair
                && ends_open(before)
            {
                seen.insert("resize mid-sequence");
                if (*cols, *rows) == (1, 1) {
                    seen.insert("1x1 resize mid-sequence");
                }
            }
        }
        if let Some(last) = chunks.last() {
            let ends: [&[u8]; 4] = [b"\x1b[?", b"\x1b[1;", b"\x1b]0;ti", b"\xe4\xb8"];
            if ends.iter().any(|e| last.ends_with(e)) {
                seen.insert("cut off at the end of the stream");
            }
        }
        for bytes in chunks {
            let classes: [(&str, bool); 8] = [
                (
                    "overlong UTF-8",
                    contains(bytes, b"\xc0\x80") || contains(bytes, b"\xe0\x80\x80"),
                ),
                (
                    "invalid UTF-8",
                    contains(bytes, b"\xff") || contains(bytes, b"\xed\xa0\x80"),
                ),
                ("C1 byte", bytes.iter().any(|b| (0x80..=0x9f).contains(b))),
                ("NUL run", contains(bytes, &[0; 8])),
                ("parameter past u16", contains(bytes, b"65536")),
                (
                    "parameter past u32",
                    contains(bytes, b"4294967296") || contains(bytes, b"99999999999999999999"),
                ),
                ("long unterminated OSC", {
                    let at = bytes.windows(4).position(|w| w == b"\x1b]0;");
                    at.is_some_and(|at| bytes.len() - at > 100 && !bytes[at..].contains(&0x07))
                }),
                ("cut-off CSI", contains(bytes, b"\x1b[")),
            ];
            seen.extend(
                classes
                    .iter()
                    .filter(|(_, hit)| *hit)
                    .map(|(name, _)| *name),
            );
        }
    }
    let want = [
        "resize mid-sequence",
        "1x1 resize mid-sequence",
        "cut off at the end of the stream",
        "overlong UTF-8",
        "invalid UTF-8",
        "C1 byte",
        "NUL run",
        "parameter past u16",
        "parameter past u32",
        "long unterminated OSC",
        "cut-off CSI",
    ];
    let missing: Vec<&str> = want.iter().copied().filter(|w| !seen.contains(w)).collect();
    assert!(
        missing.is_empty(),
        "never generated in {STREAMS} seeds: {missing:?}"
    );
}
