//! The reference engines fail exactly the conformance cases `known-failures.toml` lists. jetty-vt's
//! known failures are `vt-diff`'s, which the gate keeps exact.

use std::path::Path;

use vt_diff::conformance::{audit, load_known_failures, run};
use vt_diff::spec::load_dir;
use vt_reference::KNOWN_FAILURES;
use vt_reference::reference::{self, EngineKind};

#[test]
fn failures_match_known_failures() -> anyhow::Result<()> {
    let cases = load_dir(Path::new(vt_diff::CORPUS_DIR))?;
    let known = load_known_failures(&std::fs::read_to_string(KNOWN_FAILURES)?)?;
    let engines = reference::boxed(&EngineKind::REFERENCES);
    let names: Vec<&str> = engines.iter().map(|e| e.name()).collect();
    let problems = audit(&known, &run(&cases, &engines), &names);
    assert!(
        problems.is_empty(),
        "{} problem(s):\n  {}",
        problems.len(),
        problems.join("\n  ")
    );
    println!("known failures: {}", known.len());
    Ok(())
}
