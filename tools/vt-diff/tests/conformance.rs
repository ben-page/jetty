//! The conformance corpus: its cases name inventory rows, and jetty-vt fails exactly the cases
//! `known-failures.toml` lists. The reference engines' known failures are `tools/vt-reference`'s.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use vt_diff::conformance::{
    EngineUnderTest, KNOWN_FAILURES_FILE, NOT_ENGINE_FILE, audit, load_known_failures,
    load_not_engine, require_exact, run, uncovered_v1,
};
use vt_diff::engine::JettyVtUnderTest;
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
    let text = std::fs::read_to_string(corpus_dir().join(KNOWN_FAILURES_FILE))?;
    let known = load_known_failures(&text)?;
    let engines: Vec<Box<dyn EngineUnderTest>> = vec![Box::new(JettyVtUnderTest)];
    let names: Vec<&str> = engines.iter().map(|e| e.name()).collect();
    let mut problems = require_exact(&known);
    problems.extend(audit(&known, &run(&cases, &engines), &names));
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
