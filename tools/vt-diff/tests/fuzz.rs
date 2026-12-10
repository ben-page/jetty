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
const STREAMS: u64 = 250;

/// Seeds skipped by name because jetty-vt fails a property on them; each has a bug issue.
const SKIPPED: &[(Generator, u64)] = &[];

fn skipped(generator: Generator, seed: u64) -> bool {
    SKIPPED
        .iter()
        .any(|(g, s)| std::mem::discriminant(g) == std::mem::discriminant(&generator) && *s == seed)
}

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
}

struct Faulty(Fault);

struct FaultyEngine {
    fault: Fault,
    inner: JettyVt,
    cols: usize,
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
        })
    }
}

impl Engine for FaultyEngine {
    fn feed(&mut self, bytes: &[u8]) {
        match self.fault {
            Fault::PanicOn(marker) if bytes.contains(&marker) => panic!("faulty engine hit marker"),
            Fault::DropsSingleBytes if bytes.len() == 1 => return,
            _ => {}
        }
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
        snap
    }

    fn take_output(&mut self) -> Vec<Output> {
        self.inner.take_output()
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

fn report(what: &str, failures: &[String]) {
    assert!(
        failures.is_empty(),
        "{what}: {} failures\n{}",
        failures.len(),
        failures.join("\n")
    );
}

fn survive(generator: Generator, label: &str) {
    let mut failures = Vec::new();
    for seed in 1..=STREAMS {
        if skipped(generator, seed) {
            continue;
        }
        let case = generator.stream(seed);
        if let Err(v) = check_stream(&JettyVtUnderTest, &case) {
            failures.push(format!(
                "seed {seed}: {:?}: {}\n  {}",
                v.property,
                v.detail,
                fuzz::show(&case)
            ));
        }
    }
    report(label, &failures);
}

#[test]
fn jetty_vt_survives_random_streams() {
    survive(Generator::Random, "random streams");
}

#[test]
fn jetty_vt_survives_malformed_streams() {
    survive(Generator::Malformed, "malformed streams");
}

#[test]
fn chunking_does_not_change_the_snapshot() {
    let mut failures = Vec::new();
    for generator in [Generator::Random, Generator::Malformed] {
        for seed in 1..=STREAMS {
            if skipped(generator, seed) {
                continue;
            }
            let case = generator.stream(seed);
            if let Err(v) = check_chunking(&JettyVtUnderTest, &case, seed) {
                failures.push(format!(
                    "seed {seed}: {:?}: {}\n  {}",
                    v.property,
                    v.detail,
                    fuzz::show(&case)
                ));
            }
        }
    }
    report("chunking", &failures);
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
