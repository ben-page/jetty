//! The conformance corpus: its cases name inventory rows, and the engines fail exactly the cases
//! `known-failures.toml` lists.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use vt_diff::conformance::{KNOWN_FAILURES_FILE, load_known_failures, run};
use vt_diff::inventory::{INVENTORY, parse};
use vt_diff::spec::{SpecCase, load_dir};

fn corpus_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("corpus")
}

fn corpus() -> Result<Vec<SpecCase>, vt_diff::Error> {
    load_dir(&corpus_dir())
}

#[test]
fn corpus_loads() -> anyhow::Result<()> {
    // The loader checks names, principle, sources and expectations; the other two tests pin
    // which cases there are.
    assert!(!corpus()?.is_empty(), "the corpus has no cases");
    Ok(())
}

#[test]
fn covers_name_inventory_keys() -> anyhow::Result<()> {
    let keys: BTreeSet<String> = parse(INVENTORY)?.into_iter().map(|r| r.key).collect();
    let unknown: Vec<String> = corpus()?
        .iter()
        .flat_map(|c| {
            c.covers
                .iter()
                .filter(|k| !keys.contains(*k))
                .map(|k| format!("{}: {k}", c.name))
                .collect::<Vec<_>>()
        })
        .collect();
    assert!(
        unknown.is_empty(),
        "covers entries that are not inventory keys:\n  {}",
        unknown.join("\n  ")
    );
    Ok(())
}

#[test]
fn failures_match_known_failures() -> anyhow::Result<()> {
    let cases = corpus()?;
    let names: BTreeSet<&str> = cases.iter().map(|c| c.name.as_str()).collect();
    let text = std::fs::read_to_string(corpus_dir().join(KNOWN_FAILURES_FILE))?;
    let known = load_known_failures(&text)?;

    let mut problems = Vec::new();
    let mut listed = BTreeSet::new();
    for f in &known {
        if f.reason.trim().is_empty() {
            problems.push(format!("{} {}: empty reason", f.engine, f.case));
        }
        if !names.contains(f.case.as_str()) {
            problems.push(format!("{} {}: no such case", f.engine, f.case));
        }
        if !listed.insert((f.engine.clone(), f.case.clone())) {
            problems.push(format!("{} {}: listed twice", f.engine, f.case));
        }
    }

    let failing: BTreeMap<(String, String), Vec<String>> = run(&cases)
        .into_iter()
        .flat_map(|r| {
            r.failures
                .into_iter()
                .map(move |(e, m)| ((e.name().to_owned(), r.name.clone()), m))
        })
        .collect();
    for ((engine, case), mismatches) in &failing {
        if !listed.contains(&(engine.clone(), case.clone())) {
            problems.push(format!(
                "unexpected failure: {engine} {case}: {}",
                mismatches.join("; ")
            ));
        }
    }
    for (engine, case) in &listed {
        if !failing.contains_key(&(engine.clone(), case.clone())) {
            problems.push(format!("stale entry: {engine} {case} now passes"));
        }
    }
    assert!(
        problems.is_empty(),
        "{} problem(s):\n  {}",
        problems.len(),
        problems.join("\n  ")
    );
    Ok(())
}
