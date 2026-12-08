//! The conformance corpus: its cases name inventory rows, and the engines fail exactly the cases
//! `known-failures.toml` lists.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use vt_diff::conformance::{
    EngineKind, KNOWN_FAILURES_FILE, NOT_ENGINE_FILE, load_known_failures, load_not_engine, run,
    uncovered_v1,
};
use vt_diff::inventory::{INVENTORY, Tier, parse};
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
fn jetty_vt_supports_every_case() -> anyhow::Result<()> {
    let unsupported: Vec<String> = corpus()?
        .iter()
        .filter_map(|c| {
            EngineKind::JettyVt
                .supports(c)
                .err()
                .map(|why| format!("{}: {why}", c.name))
        })
        .collect();
    assert!(
        unsupported.is_empty(),
        "jetty-vt cannot run:\n  {}",
        unsupported.join("\n  ")
    );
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

fn not_engine() -> anyhow::Result<Vec<String>> {
    let text = std::fs::read_to_string(corpus_dir().join(NOT_ENGINE_FILE))?;
    Ok(load_not_engine(&text)?)
}

#[test]
fn uncovered_list_is_current() -> anyhow::Result<()> {
    let rows = parse(INVENTORY)?;
    let actual = uncovered_v1(&rows, &corpus()?, &not_engine()?);
    let text = std::fs::read_to_string(corpus_dir().join("uncovered.txt"))?;
    let listed: Vec<String> = text.lines().map(str::to_owned).collect();
    let newly_covered: Vec<&String> = listed.iter().filter(|k| !actual.contains(k)).collect();
    let newly_uncovered: Vec<&String> = actual.iter().filter(|k| !listed.contains(k)).collect();
    assert!(
        actual == listed,
        "uncovered.txt is out of date; run `cargo run -p vt-diff -- uncovered > \
         tools/vt-diff/corpus/uncovered.txt`\n  newly covered (remove): {newly_covered:?}\n  \
         newly uncovered (a v1 row added to the inventory): {newly_uncovered:?}"
    );
    Ok(())
}

#[test]
fn not_engine_rows_name_v1_inventory_keys() -> anyhow::Result<()> {
    let v1: BTreeSet<String> = parse(INVENTORY)?
        .into_iter()
        .filter(|r| r.tier == Tier::V1)
        .map(|r| r.key)
        .collect();
    let bad: Vec<String> = not_engine()?
        .into_iter()
        .filter(|k| !v1.contains(k))
        .collect();
    assert!(
        bad.is_empty(),
        "not-engine.toml keys that are not v1 rows: {bad:?}"
    );
    Ok(())
}
