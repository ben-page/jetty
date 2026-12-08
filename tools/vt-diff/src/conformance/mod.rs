//! Runs conformance cases on the two engines and compares the result with each case's expectation.

mod compare;
mod ratchet;

use crate::SCROLLBACK;
use crate::engine::{Alacritty, Engine, Rio};
use crate::spec::{SpecCase, SpecStep};

pub use ratchet::{
    KNOWN_FAILURES_FILE, KnownFailure, NOT_ENGINE_FILE, load_known_failures, load_not_engine,
    uncovered_in, uncovered_v1,
};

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

/// Runs `case` on `engine` and returns the mismatches; empty when the case passes.
#[must_use]
pub fn check(case: &SpecCase, engine: EngineKind) -> Vec<String> {
    let mut e = engine.build(case.cols, case.rows);
    for step in &case.steps {
        match step {
            SpecStep::Bytes(b) => e.feed(b),
            SpecStep::Resize(c, r) => e.resize(*c, *r),
            // Steps these engines cannot express are skipped until a case can report "not supported".
            _ => {}
        }
    }
    let snap = e.snap();
    compare::compare(case, &snap)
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spec::{CaseConfig, CellExpect, Expect};

    fn case(bytes: &[u8], expect: Expect) -> SpecCase {
        SpecCase {
            name: "t".into(),
            covers: vec!["x".into()],
            cols: 10,
            rows: 3,
            steps: vec![SpecStep::Bytes(bytes.to_vec())],
            expect,
            config: CaseConfig::default(),
            sources: vec!["s".into()],
            principle: 1,
        }
    }

    fn plain(screen: &[&str]) -> Expect {
        Expect {
            screen: Some(screen.iter().map(|s| (*s).to_owned()).collect()),
            cursor: Some((1, 2)),
            ..Expect::default()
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
                ..CellExpect::default()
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
                ..Expect::default()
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
            cells: vec![CellExpect {
                attrs: Some(attrs.iter().map(|s| (*s).to_owned()).collect()),
                ..CellExpect::default()
            }],
            ..Expect::default()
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
}
