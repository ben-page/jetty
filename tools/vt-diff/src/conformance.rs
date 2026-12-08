//! Runs conformance cases on the two engines and compares the result with each case's expectation.

use std::collections::BTreeSet;
use std::path::Path;

use serde::Deserialize;

use crate::inventory::{self, INVENTORY, Row, Tier};
use crate::snap::{Alacritty, Cell, Engine, Rio, Snap, attr};
use crate::spec::{self, ATTR_NAMES, SpecCase, SpecStep};
use crate::{Error, SCROLLBACK};

/// The file, in a case directory, that lists the cases each engine is known to fail.
pub const KNOWN_FAILURES_FILE: &str = "known-failures.toml";

/// The file, in a case directory, that lists the v1 rows whose home is not the engine.
pub const NOT_ENGINE_FILE: &str = "not-engine.toml";

/// An engine a case runs on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EngineKind {
    /// `alacritty_terminal`.
    Alacritty,
    /// `rio-vt`.
    Rio,
}

impl EngineKind {
    /// Every engine.
    pub const ALL: [EngineKind; 2] = [EngineKind::Alacritty, EngineKind::Rio];

    /// The engine's name as printed in reports.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            EngineKind::Alacritty => "alacritty",
            EngineKind::Rio => "rio",
        }
    }

    fn build(self, cols: usize, rows: usize) -> Box<dyn Engine> {
        match self {
            EngineKind::Alacritty => Box::new(Alacritty::new(cols, rows, SCROLLBACK)),
            EngineKind::Rio => Box::new(Rio::new(cols, rows, SCROLLBACK)),
        }
    }
}

/// The result of one case across all engines.
#[derive(Debug)]
pub struct CaseResult {
    /// The case name.
    pub name: String,
    /// The engines that failed the case, each with its mismatches.
    pub failures: Vec<(EngineKind, Vec<String>)>,
}

/// A row's text: cells joined, spacer cells skipped, trailing spaces trimmed.
fn row_text(row: &[Cell]) -> String {
    let text: String = row
        .iter()
        .filter(|c| c.attrs & attr::SPACER == 0)
        .map(|c| c.text.as_str())
        .collect();
    text.trim_end_matches(' ').to_owned()
}

/// The names of the attributes set in `bits`, sorted.
fn attr_names(bits: u16) -> Vec<&'static str> {
    let mut names: Vec<&'static str> = ATTR_NAMES
        .iter()
        .filter(|(_, b)| bits & b != 0)
        .map(|(n, _)| *n)
        .collect();
    names.sort_unstable();
    names
}

/// Runs `case` on `engine` and returns the mismatches; empty when the case passes.
#[must_use]
pub fn check(case: &SpecCase, engine: EngineKind) -> Vec<String> {
    let mut e = engine.build(case.cols, case.rows);
    for step in &case.steps {
        match step {
            SpecStep::Bytes(b) => e.feed(b),
            SpecStep::Resize(c, r) => e.resize(*c, *r),
        }
    }
    let snap = e.snap();
    compare(case, &snap)
}

fn compare(case: &SpecCase, snap: &Snap) -> Vec<String> {
    let mut out = Vec::new();
    let top = snap.lines.len().saturating_sub(case.final_size().1);
    let screen = &snap.lines[top..];
    let expect = &case.expect;
    if let Some(rows) = &expect.screen {
        if rows.len() != screen.len() {
            out.push(format!(
                "screen rows: expected {} got {}",
                rows.len(),
                screen.len()
            ));
        }
        // With different heights only the height is reported: the rows do not line up.
        if rows.len() == screen.len() {
            for (i, (want, got)) in rows.iter().zip(screen).enumerate() {
                let got = row_text(got);
                if got != *want {
                    out.push(format!("screen row {i}: expected {want:?} got {got:?}"));
                }
            }
        }
    }
    if let Some((row, col)) = expect.cursor {
        let got = (i64::from(snap.cursor.0), snap.cursor.1);
        if got != (i64::try_from(row).unwrap_or(i64::MAX), col) {
            out.push(format!("cursor: expected ({row}, {col}) got {got:?}"));
        }
    }
    for c in &expect.cells {
        let Some(cell) = screen.get(c.row).and_then(|r| r.get(c.col)) else {
            out.push(format!("cell ({}, {}): outside the screen", c.row, c.col));
            continue;
        };
        if let Some(text) = &c.text
            && cell.text != *text
        {
            out.push(format!(
                "cell ({}, {}) text: expected {text:?} got {:?}",
                c.row, c.col, cell.text
            ));
        }
        if let Some(attrs) = &c.attrs {
            let mut want: Vec<&str> = attrs.iter().map(String::as_str).collect();
            want.sort_unstable();
            want.dedup();
            let got = attr_names(cell.attrs);
            if want != got {
                out.push(format!(
                    "cell ({}, {}) attrs: expected {want:?} got {got:?}",
                    c.row, c.col
                ));
            }
        }
    }
    out
}

/// Runs every case on every engine; only engines with mismatches appear in `failures`.
#[must_use]
pub fn run(cases: &[SpecCase]) -> Vec<CaseResult> {
    cases
        .iter()
        .map(|case| CaseResult {
            name: case.name.clone(),
            failures: EngineKind::ALL
                .into_iter()
                .filter_map(|e| {
                    let m = check(case, e);
                    (!m.is_empty()).then_some((e, m))
                })
                .collect(),
        })
        .collect()
}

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
    use crate::spec::{CellExpect, Expect};

    fn case(bytes: &[u8], expect: Expect) -> SpecCase {
        SpecCase {
            name: "t".into(),
            covers: vec!["x".into()],
            cols: 10,
            rows: 3,
            steps: vec![SpecStep::Bytes(bytes.to_vec())],
            expect,
            sources: vec!["s".into()],
            principle: 1,
        }
    }

    fn plain(screen: &[&str]) -> Expect {
        Expect {
            screen: Some(screen.iter().map(|s| (*s).to_owned()).collect()),
            cursor: Some((1, 2)),
            cells: vec![],
        }
    }

    #[test]
    fn a_plain_case_passes_on_both_engines() {
        let c = case(b"ab\r\ncd", plain(&["ab", "cd", ""]));
        for e in EngineKind::ALL {
            assert_eq!(check(&c, e), Vec::<String>::new(), "{}", e.name());
        }
    }

    #[test]
    fn a_wrong_expectation_is_reported() {
        let c = case(b"ab\r\ncd", plain(&["ab", "XX", ""]));
        for e in EngineKind::ALL {
            let m = check(&c, e);
            assert_eq!(m.len(), 1, "{}: {m:?}", e.name());
            assert!(m[0].starts_with("screen row 1"), "{}", m[0]);
        }
    }

    #[test]
    fn a_wrong_cursor_is_reported() {
        let want = Expect {
            cursor: Some((0, 0)),
            ..Expect::default()
        };
        for e in EngineKind::ALL {
            let m = check(&case(b"ab\r\ncd", want.clone()), e);
            assert_eq!(m, ["cursor: expected (0, 0) got (1, 2)"], "{}", e.name());
        }
    }

    #[test]
    fn a_wrong_cell_text_is_reported() {
        let want = Expect {
            cells: vec![CellExpect {
                row: 0,
                col: 1,
                text: Some("X".into()),
                attrs: None,
            }],
            ..Expect::default()
        };
        for e in EngineKind::ALL {
            let m = check(&case(b"ab", want.clone()), e);
            assert_eq!(m.len(), 1, "{}: {m:?}", e.name());
            assert!(m[0].starts_with("cell (0, 1) text"), "{}", m[0]);
        }
    }

    #[test]
    fn a_resize_changes_the_screen_that_is_compared() {
        let mut c = case(
            b"ab\r\ncd",
            Expect {
                screen: Some(vec!["ab".into(), "cd".into()]),
                cursor: None,
                cells: vec![],
            },
        );
        c.steps.push(SpecStep::Resize(5, 2));
        for e in EngineKind::ALL {
            assert_eq!(check(&c, e), Vec::<String>::new(), "{}", e.name());
        }
    }

    #[test]
    fn a_height_mismatch_reports_only_the_height() {
        let mut c = case(b"ab", plain(&["ab", ""]));
        c.rows = 3;
        for e in EngineKind::ALL {
            assert_eq!(
                check(&c, e),
                [
                    "screen rows: expected 2 got 3",
                    "cursor: expected (1, 2) got (0, 2)"
                ],
                "{}",
                e.name()
            );
        }
    }

    #[test]
    fn attrs_compare_as_an_exact_set() {
        let cell = |attrs: &[&str]| Expect {
            screen: None,
            cursor: None,
            cells: vec![CellExpect {
                row: 0,
                col: 0,
                text: None,
                attrs: Some(attrs.iter().map(|s| (*s).to_owned()).collect()),
            }],
        };
        for e in EngineKind::ALL {
            let bytes = b"\x1b[1;4mX";
            assert_eq!(
                check(&case(bytes, cell(&["bold"])), e).len(),
                1,
                "{}",
                e.name()
            );
            assert_eq!(
                check(&case(bytes, cell(&["bold", "underline", "bold"])), e),
                Vec::<String>::new(),
                "{}",
                e.name()
            );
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
        let mut c = case(b"", plain(&[""]));
        c.covers = vec!["A".into()];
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
