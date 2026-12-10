//! The corpus differs from `alacritty_terminal` only where `verdicts.toml` records a judgment.

use std::collections::BTreeSet;

use serde::Deserialize;
use vt_reference::differential::Class;
use vt_reference::reference::EngineKind;

#[derive(Deserialize)]
struct Verdicts {
    #[serde(default, rename = "verdict")]
    entries: Vec<Entry>,
}

#[derive(Deserialize)]
struct Entry {
    case: String,
    verdict: String,
    evidence: Vec<String>,
    upstream: String,
}

#[test]
fn corpus_differs_only_where_judged() -> anyhow::Result<()> {
    let verdicts: Verdicts = toml::from_str(include_str!("../verdicts.toml"))?;
    let judged: BTreeSet<String> = verdicts.entries.iter().map(|e| e.case.clone()).collect();
    assert_eq!(
        judged.len(),
        verdicts.entries.len(),
        "a case has two verdicts"
    );

    let results = vt_reference::differential::run_corpus(&EngineKind::REFERENCES);
    let differing: BTreeSet<String> = results
        .iter()
        .filter(|r| r.class != Class::Agree)
        .map(|r| r.name.clone())
        .collect();
    assert_eq!(
        differing,
        judged,
        "cases that differ (left) vs cases in verdicts.toml (right); {} cases ran",
        results.len()
    );

    for e in &verdicts.entries {
        assert!(
            ["rio-bug", "alacritty-bug", "policy", "expected"].contains(&e.verdict.as_str()),
            "{}: unknown verdict {:?}",
            e.case,
            e.verdict
        );
        assert!(
            e.evidence.len() >= 2,
            "{}: needs at least two evidence entries, has {}",
            e.case,
            e.evidence.len()
        );
        assert!(
            e.upstream.is_empty() || e.upstream.starts_with("https://"),
            "{}: upstream is an issue URL or empty",
            e.case
        );
    }
    println!(
        "cases: {}, differing and judged: {}",
        results.len(),
        judged.len()
    );
    Ok(())
}
