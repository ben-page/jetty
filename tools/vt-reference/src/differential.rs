//! The differential commands: the same bytes into jetty-vt and each reference engine, and a report that sorts every
//! case by who agrees with whom. A difference is a lead to judge, never a verdict (ADR-0018).
//!
//! Three classes:
//! - all agree: no line in the report;
//! - a lead: the references agree and jetty-vt differs from them;
//! - the references differ: whether or not jetty-vt matches one of them.
//!
//! With only one reference selected, "the references agree" holds trivially, so any difference from it is a lead. With
//! no jetty-vt selected there are no leads: the report only shows where the references differ. A panic is a finding:
//! it agrees with nothing, itself included.
//!
//! This module returns data and prints nothing; `main.rs` prints.

mod fuzz;

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;

use vt_diff::conformance::EngineUnderTest;
use vt_diff::engine::{Snap, attr};
use vt_diff::spec::{CaseConfig, Expect, SpecCase};
use vt_diff::{Case, Step, corpus};

pub use fuzz::{FuzzReport, fuzz};

use crate::reference::EngineKind;
use crate::{DEFAULT_FILE_SIZE, Error};

/// How many difference lines a report keeps per case.
const LINES_PER_CASE: usize = 6;

/// What one engine made of a case: its snapshot, or the message of its panic.
#[derive(Debug)]
pub struct Observation {
    /// The engine's name.
    pub engine: String,
    /// The snapshot after the whole case, or the panic message.
    pub result: Result<Snap, String>,
}

/// Who agrees with whom on one case. Declared in the order a report lists them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Class {
    /// The references agree and jetty-vt differs from them.
    Lead,
    /// The references differ from each other.
    ReferencesDiffer,
    /// Every engine agrees.
    Agree,
}

/// One case's class and the lines that show why.
#[derive(Debug, PartialEq, Eq)]
pub struct CaseReport {
    /// The case's name.
    pub name: String,
    /// The class.
    pub class: Class,
    /// Why, at most [`LINES_PER_CASE`] lines; empty when the engines agree.
    pub lines: Vec<String>,
}

/// The engines run when a command names none: jetty-vt against each reference.
pub const DEFAULT_ENGINES: [EngineKind; 3] =
    [EngineKind::JettyVt, EngineKind::Rio, EngineKind::Alacritty];

/// The differences between two observations; a panic is a difference from everything.
fn differences(a: &Observation, b: &Observation) -> Vec<String> {
    match (&a.result, &b.result) {
        (Ok(x), Ok(y)) => Snap::diff(x, y, &a.engine, &b.engine),
        (Err(m), _) => vec![format!("panic: {} panicked: {m}", a.engine)],
        (_, Err(m)) => vec![format!("panic: {} panicked: {m}", b.engine)],
    }
}

/// Sorts one case by its observations.
#[must_use]
pub fn classify(name: &str, observed: &[Observation]) -> CaseReport {
    let report = |class, mut lines: Vec<String>| {
        lines.truncate(LINES_PER_CASE);
        CaseReport {
            name: name.to_owned(),
            class,
            lines,
        }
    };
    let is_jetty = |o: &&Observation| o.engine == EngineKind::JettyVt.name();
    let jetty = observed.iter().find(is_jetty);
    let refs: Vec<&Observation> = observed.iter().filter(|o| !is_jetty(o)).collect();
    let Some(first) = refs.first() else {
        return report(Class::Agree, Vec::new());
    };
    let split = refs.iter().skip(1).find_map(|r| {
        let d = differences(first, r);
        (!d.is_empty()).then_some(d)
    });
    if let Some(mut lines) = split {
        let note = jetty.map(|j| {
            let same: Vec<&str> = refs
                .iter()
                .filter(|r| differences(j, r).is_empty())
                .map(|r| r.engine.as_str())
                .collect();
            if same.is_empty() {
                "jetty-vt matches neither".to_owned()
            } else {
                format!("jetty-vt matches {}", same.join(", "))
            }
        });
        lines.splice(0..0, note);
        return report(Class::ReferencesDiffer, lines);
    }
    match jetty.map(|j| differences(j, first)) {
        Some(lines) if !lines.is_empty() => report(Class::Lead, lines),
        _ => report(Class::Agree, Vec::new()),
    }
}

/// The report: the leads first, then where the references differ, then the counts. Cases where all agree get no line.
/// `engines` are the names that ran.
#[must_use]
pub fn render(reports: &[CaseReport], engines: &[&str]) -> String {
    use std::fmt::Write as _;
    let references = engines
        .iter()
        .filter(|e| **e != EngineKind::JettyVt.name())
        .count();
    let mut out = String::new();
    for (class, heading) in [
        (
            Class::Lead,
            if references == 1 {
                "jetty-vt differs from the one reference"
            } else {
                "jetty-vt differs from two references that agree"
            },
        ),
        (Class::ReferencesDiffer, "the references differ"),
    ] {
        let mut members = reports.iter().filter(|r| r.class == class).peekable();
        if members.peek().is_none() {
            continue;
        }
        let _ = writeln!(out, "{heading}:");
        for r in members {
            let _ = writeln!(out, "  {}", r.name);
            for line in &r.lines {
                let _ = writeln!(out, "      {line}");
            }
        }
    }
    let count = |class| reports.iter().filter(|r| r.class == class).count();
    let _ = writeln!(
        out,
        "cases: {}, all agree: {}, jetty-vt differs from agreeing references: {}, references differ: {} (engines: {})",
        reports.len(),
        count(Class::Agree),
        count(Class::Lead),
        count(Class::ReferencesDiffer),
        engines.join(", ")
    );
    out
}

/// The engines' names, for [`render`].
#[must_use]
pub fn names(engines: &[EngineKind]) -> Vec<&'static str> {
    engines.iter().map(|e| EngineKind::name(*e)).collect()
}

/// A spec case that carries only the grid, so an engine builds it with the default scrollback.
fn spec_case(case: &Case) -> SpecCase {
    SpecCase {
        name: case.name.clone(),
        covers: Vec::new(),
        cols: case.cols,
        rows: case.rows,
        steps: Vec::new(),
        expect: Expect::default(),
        config: CaseConfig::default(),
        sources: Vec::new(),
        principle: 0,
    }
}

fn panic_message(payload: &(dyn std::any::Any + Send)) -> String {
    payload
        .downcast_ref::<&str>()
        .map(|s| (*s).to_owned())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "non-string payload".to_owned())
}

/// Runs a case on one engine; a panic comes back as the message.
#[must_use]
pub fn observe(kind: EngineKind, case: &Case) -> Observation {
    let result = catch_unwind(AssertUnwindSafe(|| {
        let mut engine = kind.build(&spec_case(case));
        for step in &case.steps {
            match step {
                Step::Bytes(b) => engine.feed(b),
                Step::Resize(c, l) => engine.resize(*c, *l),
            }
        }
        engine.snap()
    }));
    Observation {
        engine: kind.name().to_owned(),
        result: result.map_err(|payload| panic_message(&*payload)),
    }
}

/// Runs a case on every engine and sorts it.
#[must_use]
pub fn compare(case: &Case, engines: &[EngineKind]) -> CaseReport {
    let observed: Vec<Observation> = engines.iter().map(|k| observe(*k, case)).collect();
    classify(&case.name, &observed)
}

/// Runs the built-in corpus; sorted by case name.
#[must_use]
pub fn run_corpus(engines: &[EngineKind]) -> Vec<CaseReport> {
    let mut out: Vec<_> = corpus::builtin()
        .iter()
        .map(|c| compare(c, engines))
        .collect();
    out.sort_by(|x, y| x.name.cmp(&y.name));
    out
}

/// Runs the built-in corpus plus byte files; `size` overrides the grid for the files.
///
/// # Errors
/// [`Error::Read`] when a file cannot be read.
pub fn run_files(
    engines: &[EngineKind],
    files: &[PathBuf],
    size: Option<(usize, usize)>,
) -> Result<Vec<CaseReport>, Error> {
    let (cols, rows) = size.unwrap_or(DEFAULT_FILE_SIZE);
    let mut out = run_corpus(engines);
    for f in files {
        let bytes = std::fs::read(f).map_err(|source| Error::Read {
            path: f.clone(),
            source,
        })?;
        let case = Case::bytes(f.display().to_string(), cols, rows, bytes);
        out.push(compare(&case, engines));
    }
    Ok(out)
}

/// Every engine's full snapshot for one built-in case, as text; a panic is shown in place of the snapshot.
///
/// # Errors
/// [`Error::UnknownCase`] when no built-in case has this name.
#[allow(clippy::cast_possible_wrap)] // line counts are far below i64::MAX
pub fn dump(name: &str, engines: &[EngineKind]) -> Result<String, Error> {
    use std::fmt::Write as _;
    let case = corpus::builtin()
        .into_iter()
        .find(|c| c.name == name)
        .ok_or_else(|| Error::UnknownCase(name.to_string()))?;
    let mut out = String::new();
    for kind in engines {
        let o = observe(*kind, &case);
        let s = match o.result {
            Ok(s) => s,
            Err(m) => {
                let _ = writeln!(out, "{}: panicked: {m}", o.engine);
                continue;
            }
        };
        let _ = writeln!(
            out,
            "{}: history {} cursor {:?}",
            o.engine, s.history, s.cursor
        );
        for (i, l) in s.lines.iter().enumerate() {
            let t: String = l.iter().map(|c| c.text.as_str()).collect();
            let wraps = l.last().is_some_and(|c| c.attrs & attr::WRAP != 0);
            let _ = writeln!(
                out,
                "  {:>3} |{t}|{}",
                i as i64 - s.history as i64,
                if wraps { " (wraps)" } else { "" }
            );
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests;
