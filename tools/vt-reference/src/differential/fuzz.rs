//! The differential fuzz: random streams through every engine, each finding shrunk to a small stream.

use std::collections::BTreeMap;

use vt_diff::Case;
use vt_diff::corpus;
use vt_diff::fuzz::{show, shrink};

use super::{CaseReport, Class, compare};
use crate::reference::EngineKind;

/// Examples kept per class and kind of first difference.
const EXAMPLES_PER_KIND: usize = 3;

/// The result of a fuzz run.
#[derive(Debug, Default)]
pub struct FuzzReport {
    /// Streams run.
    pub streams: usize,
    /// Streams by class.
    pub counts: BTreeMap<Class, usize>,
    /// Streams by class and the kind of their first difference (`cursor`, `text`, `panic`, ...); not the agreeing ones.
    pub kinds: BTreeMap<(Class, String), usize>,
    /// Minimal reproducers: the first few of each class and kind, leads first.
    pub examples: Vec<(Class, String)>,
}

/// The kind of a difference line: what precedes its first colon.
fn kind_of(report: &CaseReport) -> String {
    let first = report
        .lines
        .iter()
        .find(|l| !l.starts_with("jetty-vt matches"));
    first
        .and_then(|l| l.split(':').next())
        .unwrap_or_default()
        .to_owned()
}

/// What a trial must keep for a shrink to accept it: the class and the kind of the first difference.
fn signature(case: &Case, engines: &[EngineKind]) -> (Class, String) {
    let report = compare(case, engines);
    let kind = kind_of(&report);
    (report.class, kind)
}

/// Differential test over `n` random escape-sequence streams from `seed`.
#[must_use]
pub fn fuzz(engines: &[EngineKind], seed: u64, n: usize) -> FuzzReport {
    let mut report = FuzzReport {
        streams: n,
        ..FuzzReport::default()
    };
    for i in 0..n {
        let case = corpus::random(seed.wrapping_add(i as u64));
        let found = signature(&case, engines);
        *report.counts.entry(found.0).or_default() += 1;
        if found.0 == Class::Agree {
            continue;
        }
        let count = report.kinds.entry(found.clone()).or_default();
        *count += 1;
        if *count <= EXAMPLES_PER_KIND {
            let min = shrink(&case, &|trial| signature(trial, engines) == found);
            let first = compare(&min, engines);
            let first_line = first
                .lines
                .first()
                .and_then(|l| l.lines().next())
                .unwrap_or_default();
            report.examples.push((
                found.0,
                format!(
                    "{}  [{}]  first: {first_line}\n      minimal ({}x{}): {}",
                    min.name,
                    found.1,
                    min.cols,
                    min.rows,
                    show(&min)
                ),
            ));
        }
    }
    report.examples.sort_by_key(|(class, _)| *class);
    report
}
