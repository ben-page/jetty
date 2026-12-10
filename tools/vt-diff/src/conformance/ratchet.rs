//! The ratchets over the corpus: known failures per engine, rows that are not the engine's, and
//! the v1 inventory rows no case covers.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde::Deserialize;

use super::CaseResult;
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
    /// The engine's [`EngineUnderTest::name`](super::EngineUnderTest::name).
    pub engine: String,
    /// The case name.
    pub case: String,
    /// One line: what the engine does instead.
    pub reason: String,
    /// The mismatches the entry excuses, each as [`CaseResult::failures`] reports it. When present, the
    /// case must fail with exactly these on the engine: another mismatch is unexpected and a listed
    /// one that no longer occurs is stale. Absent, the entry excuses the whole case (the coarse rule
    /// `tools/vt-reference`'s foreign entries keep).
    #[serde(default)]
    pub mismatches: Option<Vec<String>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawKnownFailures {
    #[serde(default)]
    failure: Vec<KnownFailure>,
}

/// Parses `known-failures.toml`: `[[failure]]` tables of `engine`, `case`, `reason` and, optionally,
/// `mismatches`.
///
/// # Errors
///
/// Returns [`Error::Spec`] (file `known-failures.toml`) for malformed TOML, a missing or
/// unknown field or an empty reason. Whether the engine exists is [`audit`]'s question.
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
    }
    Ok(raw.failure)
}

/// What is wrong between the known-failures list and a run of the corpus, one line per problem: an entry
/// with an empty reason, for no case, for an engine not in `engines`, or listed twice; a failure
/// the list does not name; an entry whose case now passes; for an entry that lists `mismatches`, a
/// mismatch it does not list and a listed one that no longer occurs. Empty when the list is exactly right.
///
/// `results` is a run of the whole corpus, so its case names are the corpus's.
#[must_use]
pub fn audit(known: &[KnownFailure], results: &[CaseResult], engines: &[&str]) -> Vec<String> {
    let cases: BTreeSet<&str> = results.iter().map(|r| r.name.as_str()).collect();
    let mut problems = Vec::new();
    let mut listed = BTreeSet::new();
    for f in known {
        if f.reason.trim().is_empty() {
            problems.push(format!("{} {}: empty reason", f.engine, f.case));
        }
        if !cases.contains(f.case.as_str()) {
            problems.push(format!("{} {}: no such case", f.engine, f.case));
        }
        if !engines.contains(&f.engine.as_str()) {
            problems.push(format!("{} {}: unknown engine", f.engine, f.case));
        }
        if !listed.insert((f.engine.as_str(), f.case.as_str())) {
            problems.push(format!("{} {}: listed twice", f.engine, f.case));
        }
    }
    let failing: BTreeMap<(&str, &str), &[String]> = results
        .iter()
        .flat_map(|r| {
            r.failures
                .iter()
                .map(move |(engine, m)| ((engine.as_str(), r.name.as_str()), m.as_slice()))
        })
        .collect();
    for ((engine, case), mismatches) in &failing {
        if !listed.contains(&(*engine, *case)) {
            problems.push(format!(
                "unexpected failure: {engine} {case}: {}",
                mismatches.join("; ")
            ));
        }
    }
    for (engine, case) in &listed {
        if engines.contains(engine)
            && cases.contains(case)
            && !failing.contains_key(&(*engine, *case))
        {
            problems.push(format!("stale entry: {engine} {case} now passes"));
        }
    }
    for f in known {
        let (Some(excused), Some(actual)) = (
            &f.mismatches,
            failing.get(&(f.engine.as_str(), f.case.as_str())),
        ) else {
            continue;
        };
        for m in actual.iter().filter(|m| !excused.contains(m)) {
            problems.push(format!("unexpected mismatch: {} {}: {m}", f.engine, f.case));
        }
        for m in excused.iter().filter(|m| !actual.contains(m)) {
            problems.push(format!(
                "stale mismatch: {} {}: {m} no longer occurs",
                f.engine, f.case
            ));
        }
    }
    problems
}

/// The entries of `known` that do not list their `mismatches`, one line each. A list that must stay exact
/// (vt-diff's own) fails on any such entry, since it would excuse the whole case and hide a later
/// mismatch; `tools/vt-reference`'s foreign list does not call this and keeps the coarse rule.
#[must_use]
pub fn require_exact(known: &[KnownFailure]) -> Vec<String> {
    known
        .iter()
        .filter(|f| f.mismatches.is_none())
        .map(|f| format!("{} {}: no mismatches listed", f.engine, f.case))
        .collect()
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
                mismatches: None,
            }]
        );
        assert_eq!(load_known_failures("# only a comment\n").unwrap(), vec![]);
        for bad in [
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

    fn known(engine: &str, case: &str, reason: &str) -> KnownFailure {
        KnownFailure {
            engine: engine.into(),
            case: case.into(),
            reason: reason.into(),
            mismatches: None,
        }
    }

    fn failing_on(name: &str, engines: &[&str]) -> CaseResult {
        CaseResult {
            name: name.into(),
            failures: engines
                .iter()
                .map(|e| ((*e).to_owned(), vec!["m1".to_owned(), "m2".to_owned()]))
                .collect(),
            unsupported: Vec::new(),
        }
    }

    #[test]
    fn audit_names_every_kind_of_problem() {
        let list = [
            known("rio", "both", "r"),
            known("rio", "twice", "r"),
            known("rio", "twice", "r"),
            known("rio", "ghost", "r"),
            known("rio", "blank", " "),
            known("rio", "fine", "r"),
            known("xterm", "both", "r"),
        ];
        let results = [
            failing_on("both", &["rio", "alacritty"]),
            failing_on("twice", &["rio"]),
            failing_on("blank", &["rio"]),
            failing_on("fine", &[]),
        ];
        assert_eq!(
            audit(&list, &results, &["alacritty", "rio"]),
            [
                "rio twice: listed twice",
                "rio ghost: no such case",
                "rio blank: empty reason",
                "xterm both: unknown engine",
                "unexpected failure: alacritty both: m1; m2",
                "stale entry: rio fine now passes",
            ]
        );
        let clean = [known("rio", "twice", "r")];
        let none: Vec<String> = Vec::new();
        assert_eq!(
            audit(&clean, &[failing_on("twice", &["rio"])], &["rio"]),
            none
        );
    }

    #[test]
    fn a_known_failure_does_not_hide_a_new_mismatch() {
        let exact = |mismatches: &[&str]| KnownFailure {
            mismatches: Some(mismatches.iter().map(|m| (*m).to_owned()).collect()),
            ..known("rio", "c", "r")
        };
        let fails = |mismatches: &[&str]| CaseResult {
            name: "c".into(),
            failures: vec![(
                "rio".to_owned(),
                mismatches.iter().map(|m| (*m).to_owned()).collect(),
            )],
            unsupported: Vec::new(),
        };
        let audit_of =
            |entry: KnownFailure, result: CaseResult| audit(&[entry], &[result], &["rio"]);
        let none: Vec<String> = Vec::new();
        // Exactly the listed mismatches: clean.
        assert_eq!(audit_of(exact(&["m1", "m2"]), fails(&["m1", "m2"])), none);
        // One listed, one new: the new one is reported.
        assert_eq!(
            audit_of(exact(&["m1"]), fails(&["m1", "m2"])),
            ["unexpected mismatch: rio c: m2"]
        );
        // The listed one is gone and another remains: both are reported.
        assert_eq!(
            audit_of(exact(&["m1"]), fails(&["m2"])),
            [
                "unexpected mismatch: rio c: m2",
                "stale mismatch: rio c: m1 no longer occurs"
            ]
        );
        // An entry without `mismatches` still excuses the whole case.
        assert_eq!(audit_of(known("rio", "c", "r"), fails(&["m1", "m2"])), none);
        // The listed mismatches parse from the file.
        let doc =
            "[[failure]]\nengine = \"rio\"\ncase = \"c\"\nreason = \"r\"\nmismatches = [\"m1\"]\n";
        assert_eq!(load_known_failures(doc).unwrap(), [exact(&["m1"])]);
    }

    #[test]
    fn an_exact_list_rejects_an_entry_without_mismatches() {
        let listed = KnownFailure {
            mismatches: Some(vec!["m1".to_owned()]),
            ..known("jetty-vt", "a", "r")
        };
        let bare = known("jetty-vt", "b", "r");
        assert_eq!(
            require_exact(&[listed.clone(), bare]),
            ["jetty-vt b: no mismatches listed"]
        );
        let none: Vec<String> = Vec::new();
        assert_eq!(require_exact(&[listed]), none);
    }
}
