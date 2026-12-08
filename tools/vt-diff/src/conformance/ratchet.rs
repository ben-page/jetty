//! The ratchets over the corpus: known failures per engine, rows that are not the engine's, and
//! the v1 inventory rows no case covers.

use std::collections::BTreeSet;
use std::path::Path;

use serde::Deserialize;

use super::EngineKind;
use crate::Error;
use crate::inventory::{self, INVENTORY, Row, Tier};
use crate::spec::{self, SpecCase};

/// The file, in a case directory, that lists the cases each engine is known to fail.
pub const KNOWN_FAILURES_FILE: &str = "known-failures.toml";

/// The file, in a case directory, that lists the v1 rows whose home is not the engine.
pub const NOT_ENGINE_FILE: &str = "not-engine.toml";

/// A case an engine is known to fail, from `known-failures.toml`.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KnownFailure {
    /// The engine's [`EngineKind::name`].
    pub engine: String,
    /// The case name.
    pub case: String,
    /// One line: what the engine does instead.
    pub reason: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawKnownFailures {
    #[serde(default)]
    failure: Vec<KnownFailure>,
}

/// Parses `known-failures.toml`: `[[failure]]` tables of `engine`, `case` and `reason`.
///
/// # Errors
///
/// Returns [`Error::Spec`] (file `known-failures.toml`) for malformed TOML, a missing or
/// unknown field, an empty reason, or an engine that is not one of [`EngineKind::ALL`].
pub fn load_known_failures(toml: &str) -> Result<Vec<KnownFailure>, Error> {
    let err = |message: String| Error::Spec {
        file: KNOWN_FAILURES_FILE.to_owned(),
        message,
    };
    let raw: RawKnownFailures = ::toml::from_str(toml).map_err(|e| err(e.to_string()))?;
    for f in &raw.failure {
        if f.reason.trim().is_empty() {
            return Err(err(format!(
                "case {:?} on {}: empty reason",
                f.case, f.engine
            )));
        }
        if !EngineKind::ALL.iter().any(|e| e.name() == f.engine) {
            return Err(err(format!(
                "case {:?}: unknown engine {:?}",
                f.case, f.engine
            )));
        }
    }
    Ok(raw.failure)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NotEngineRow {
    key: String,
    reason: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawNotEngine {
    #[serde(default)]
    row: Vec<NotEngineRow>,
}

/// Parses `not-engine.toml`: `[[row]]` tables of `key` and a non-empty `reason`; returns the keys.
///
/// # Errors
///
/// Returns [`Error::Spec`] (file `not-engine.toml`) for malformed TOML, a missing or unknown
/// field, or an empty reason.
pub fn load_not_engine(toml: &str) -> Result<Vec<String>, Error> {
    let err = |message: String| Error::Spec {
        file: NOT_ENGINE_FILE.to_owned(),
        message,
    };
    let raw: RawNotEngine = ::toml::from_str(toml).map_err(|e| err(e.to_string()))?;
    if let Some(r) = raw.row.iter().find(|r| r.reason.trim().is_empty()) {
        return Err(err(format!("row {:?}: empty reason", r.key)));
    }
    Ok(raw.row.into_iter().map(|r| r.key).collect())
}

/// The keys of v1 rows that no case's `covers` names and `not_engine` does not exclude, in
/// inventory order.
#[must_use]
pub fn uncovered_v1(rows: &[Row], cases: &[SpecCase], not_engine: &[String]) -> Vec<String> {
    let covered: BTreeSet<&str> = cases
        .iter()
        .flat_map(|c| c.covers.iter().map(String::as_str))
        .chain(not_engine.iter().map(String::as_str))
        .collect();
    rows.iter()
        .filter(|r| r.tier == Tier::V1 && !covered.contains(r.key.as_str()))
        .map(|r| r.key.clone())
        .collect()
}

/// [`uncovered_v1`] over the built-in inventory and the corpus in `dir`.
///
/// # Errors
///
/// Any error from loading the inventory, the cases or `not-engine.toml`.
pub fn uncovered_in(dir: &Path) -> Result<Vec<String>, Error> {
    let rows = inventory::parse(INVENTORY)?;
    let cases = spec::load_dir(dir)?;
    let path = dir.join(NOT_ENGINE_FILE);
    let text = std::fs::read_to_string(&path).map_err(|source| Error::Read { path, source })?;
    Ok(uncovered_v1(&rows, &cases, &load_not_engine(&text)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn covering(keys: &[&str]) -> SpecCase {
        SpecCase {
            name: "t".into(),
            covers: keys.iter().map(|k| (*k).to_owned()).collect(),
            cols: 10,
            rows: 3,
            steps: vec![],
            expect: crate::spec::Expect::default(),
            config: crate::spec::CaseConfig::default(),
            sources: vec!["s".into()],
            principle: 1,
        }
    }

    #[test]
    fn known_failures_parse_and_reject_bad_entries() {
        let doc = r#"
# header comment
[[failure]]
engine = "rio"
case = "c"
reason = "does something else"
"#;
        assert_eq!(
            load_known_failures(doc).unwrap(),
            vec![KnownFailure {
                engine: "rio".into(),
                case: "c".into(),
                reason: "does something else".into(),
            }]
        );
        assert_eq!(load_known_failures("# only a comment\n").unwrap(), vec![]);
        for bad in [
            doc.replace("\"rio\"", "\"xterm\""),
            doc.replace("reason =", "why ="),
            doc.replace("case = \"c\"\n", ""),
            doc.replace("does something else", " "),
        ] {
            match load_known_failures(&bad) {
                Err(crate::Error::Spec { file, .. }) => assert_eq!(file, "known-failures.toml"),
                other => panic!("{bad}: expected Error::Spec, got {other:?}"),
            }
        }
    }

    #[test]
    fn uncovered_skips_covered_and_not_engine_rows() {
        let row = |key: &str, tier| Row {
            family: "f".into(),
            key: key.into(),
            tier,
        };
        let rows = [
            row("A", Tier::V1),
            row("B", Tier::V1),
            row("C", Tier::V1),
            row("D", Tier::V2),
        ];
        let c = covering(&["A"]);
        assert_eq!(uncovered_v1(&rows, &[c], &["C".into()]), ["B"]);
    }

    #[test]
    fn not_engine_needs_a_reason() {
        assert!(load_not_engine("[[row]]\nkey = \"A\"\nreason = \" \"\n").is_err());
        assert_eq!(
            load_not_engine("[[row]]\nkey = \"A\"\nreason = \"r\"\n").unwrap(),
            ["A"]
        );
    }
}
