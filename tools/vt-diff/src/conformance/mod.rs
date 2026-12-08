//! Runs conformance cases on the engines and compares the result with each case's expectation.

mod compare;
mod observe;
mod ratchet;
mod support;

use crate::SCROLLBACK;
use crate::engine::{Alacritty, Engine, JettyVt, Rio};
use crate::spec::SpecCase;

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
    /// `jetty-vt`, the engine under development.
    JettyVt,
}

impl EngineKind {
    /// Every engine.
    pub const ALL: [EngineKind; 3] = [EngineKind::Alacritty, EngineKind::Rio, EngineKind::JettyVt];

    /// The engine's name as printed in reports and written in `known-failures.toml`.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            EngineKind::Alacritty => "alacritty",
            EngineKind::Rio => "rio",
            EngineKind::JettyVt => "jetty-vt",
        }
    }

    /// An engine of the case's size, with the settings the case asks for.
    fn build(self, case: &SpecCase) -> Box<dyn Engine> {
        let (cols, rows) = (case.cols, case.rows);
        let scrollback = case.config.scrollback.unwrap_or(SCROLLBACK);
        match self {
            EngineKind::Alacritty => Box::new(Alacritty::new(cols, rows, scrollback)),
            EngineKind::Rio => Box::new(Rio::new(cols, rows, scrollback)),
            EngineKind::JettyVt => Box::new(JettyVt::for_case(case)),
        }
    }
}

/// What running one case on one engine came to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Every expectation held.
    Pass,
    /// The engine ran the case and these expectations did not hold.
    Fail(Vec<String>),
    /// The engine cannot express the case, for this reason; it did not run.
    NotSupported(String),
}

/// The result of one case across all engines.
#[derive(Debug)]
pub struct CaseResult {
    /// The case name.
    pub name: String,
    /// The engines that failed the case, each with its mismatches.
    pub failures: Vec<(EngineKind, Vec<String>)>,
    /// The engines that cannot run the case, each with the reason.
    pub unsupported: Vec<(EngineKind, String)>,
}

impl CaseResult {
    /// Whether the case ran on `engine` and every expectation held.
    #[must_use]
    pub fn passes(&self, engine: EngineKind) -> bool {
        let failed = self.failures.iter().any(|(kind, _)| *kind == engine);
        let unsupported = self.unsupported.iter().any(|(kind, _)| *kind == engine);
        !failed && !unsupported
    }
}

/// Runs `case` on `engine`.
#[must_use]
pub fn check(case: &SpecCase, engine: EngineKind) -> Outcome {
    if let Err(why) = engine.supports(case) {
        return Outcome::NotSupported(why);
    }
    let mut running = engine.build(case);
    let observed = observe::observe(case, running.as_mut());
    let mismatches = compare::compare(case, &observed);
    if mismatches.is_empty() {
        Outcome::Pass
    } else {
        Outcome::Fail(mismatches)
    }
}

/// Runs every case on every engine; only engines that failed or cannot run a case appear in its result.
#[must_use]
pub fn run(cases: &[SpecCase]) -> Vec<CaseResult> {
    cases
        .iter()
        .map(|case| {
            let mut result = CaseResult {
                name: case.name.clone(),
                failures: Vec::new(),
                unsupported: Vec::new(),
            };
            for engine in EngineKind::ALL {
                match check(case, engine) {
                    Outcome::Pass => {}
                    Outcome::Fail(mismatches) => result.failures.push((engine, mismatches)),
                    Outcome::NotSupported(why) => result.unsupported.push((engine, why)),
                }
            }
            result
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spec::{
        CaseConfig, CellExpect, DamageExpect, Expect, KindExpect, ModesExpect, OutputExpect,
        SpecStep, ViewportExpect, ViewportScroll,
    };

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

    /// The mismatches of a run that is expected to have run; a pass is none.
    fn mismatches(case: &SpecCase, engine: EngineKind) -> Vec<String> {
        match check(case, engine) {
            Outcome::Pass => Vec::new(),
            Outcome::Fail(mismatches) => mismatches,
            Outcome::NotSupported(why) => panic!("{}: not supported: {why}", engine.name()),
        }
    }

    #[test]
    fn a_plain_case_passes_on_every_engine() {
        let c = case(b"ab\r\ncd", plain(&["ab", "cd", ""]));
        for e in EngineKind::ALL {
            assert_eq!(check(&c, e), Outcome::Pass, "{}", e.name());
        }
    }

    #[test]
    fn a_wrong_expectation_is_reported() {
        let c = case(b"ab\r\ncd", plain(&["ab", "XX", ""]));
        for e in EngineKind::ALL {
            let m = mismatches(&c, e);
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
            let m = mismatches(&case(b"ab\r\ncd", want.clone()), e);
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
            let m = mismatches(&case(b"ab", want.clone()), e);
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
            assert_eq!(check(&c, e), Outcome::Pass, "{}", e.name());
        }
    }

    #[test]
    fn a_height_mismatch_reports_only_the_height() {
        let mut c = case(b"ab", plain(&["ab", ""]));
        c.rows = 3;
        for e in EngineKind::ALL {
            assert_eq!(
                mismatches(&c, e),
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
        // jetty-vt's SGR body is plan 02's.
        for e in [EngineKind::Alacritty, EngineKind::Rio] {
            let bytes = b"\x1b[1;4mX";
            assert_eq!(
                mismatches(&case(bytes, cell(&["bold"])), e).len(),
                1,
                "{}",
                e.name()
            );
            assert_eq!(
                check(&case(bytes, cell(&["bold", "underline", "bold"])), e),
                Outcome::Pass,
                "{}",
                e.name()
            );
        }
    }

    fn output(entries: Vec<OutputExpect>) -> Expect {
        Expect {
            output: Some(entries),
            ..Expect::default()
        }
    }

    #[test]
    fn replies_and_bell_compare_in_order() {
        let reply = OutputExpect::Reply(b"\x1b[0n".to_vec());
        let bell = OutputExpect::Event("bell".into());
        let bytes = b"\x1b[5n\x07";
        for e in [EngineKind::Rio, EngineKind::Alacritty] {
            let in_order = case(bytes, output(vec![reply.clone(), bell.clone()]));
            assert_eq!(check(&in_order, e), Outcome::Pass, "{}", e.name());
            let reversed = case(bytes, output(vec![bell.clone(), reply.clone()]));
            let m = mismatches(&reversed, e);
            assert_eq!(m.len(), 1, "{}: {m:?}", e.name());
            assert!(m[0].starts_with("output"), "{}", m[0]);
        }
    }

    #[test]
    fn pending_wrap_and_wrapped_compare_on_every_engine() {
        let mut c = case(
            b"abcdef",
            Expect {
                wrapped: Some(vec![0]),
                pending_wrap: Some(false),
                ..Expect::default()
            },
        );
        c.cols = 5;
        c.rows = 2;
        for e in EngineKind::ALL {
            assert_eq!(check(&c, e), Outcome::Pass, "{}", e.name());
        }
        let mut c = case(
            b"abcde",
            Expect {
                pending_wrap: Some(true),
                ..Expect::default()
            },
        );
        c.cols = 5;
        c.rows = 2;
        for e in EngineKind::ALL {
            assert_eq!(check(&c, e), Outcome::Pass, "{}", e.name());
        }
    }

    #[test]
    fn what_rio_and_alacritty_cannot_express_is_not_supported() {
        let step = |step: SpecStep| {
            let mut c = case(b"x", plain(&["x", "", ""]));
            c.steps.push(step);
            c
        };
        let expecting = |expect: Expect| case(b"x", expect);
        let cell_attrs = |names: &[&str]| Expect {
            cells: vec![CellExpect {
                attrs: Some(names.iter().map(|s| (*s).to_owned()).collect()),
                ..CellExpect::default()
            }],
            ..Expect::default()
        };
        let mut replies_off = case(b"x", plain(&["x", "", ""]));
        replies_off.config.replies_off = vec![jetty_vt::ReplyKind::Status];
        let mut kitty_config = case(b"x", plain(&["x", "", ""]));
        kitty_config.config.kitty_keyboard = Some(true);
        let cases = [
            ("config kitty_keyboard", kitty_config),
            (
                "output input entry",
                expecting(output(vec![OutputExpect::Input(b"x".to_vec())])),
            ),
            ("step paste", step(SpecStep::Paste("p".into()))),
            ("step commit", step(SpecStep::Commit("c".into()))),
            (
                "step scroll_viewport",
                step(SpecStep::ScrollViewport(ViewportScroll::Bottom)),
            ),
            (
                "expectation modes",
                expecting(Expect {
                    modes: Some(ModesExpect::default()),
                    ..Expect::default()
                }),
            ),
            (
                "expectation viewport",
                expecting(Expect {
                    viewport: Some(ViewportExpect {
                        offset: 0,
                        rows: vec![String::new(); 3],
                    }),
                    ..Expect::default()
                }),
            ),
            (
                "event cwd",
                expecting(output(vec![OutputExpect::Event("cwd x".into())])),
            ),
            ("attribute blink", expecting(cell_attrs(&["blink"]))),
            (
                "expectation damage",
                expecting(Expect {
                    damage: Some(DamageExpect::default()),
                    ..Expect::default()
                }),
            ),
            ("config replies_off", replies_off),
        ];
        for (why, c) in cases {
            for e in [EngineKind::Rio, EngineKind::Alacritty] {
                assert_eq!(
                    check(&c, e),
                    Outcome::NotSupported(why.to_owned()),
                    "{}",
                    e.name()
                );
            }
        }
    }

    #[test]
    fn a_supported_case_is_not_reported_as_unsupported() {
        let c = case(b"x", cell_text("x"));
        for e in EngineKind::ALL {
            assert!(e.supports(&c).is_ok(), "{}", e.name());
        }
    }

    fn cell_text(text: &str) -> Expect {
        Expect {
            cells: vec![CellExpect {
                text: Some(text.into()),
                ..CellExpect::default()
            }],
            ..Expect::default()
        }
    }

    #[test]
    fn jetty_vt_reports_modes_and_damage() {
        let modes = case(
            b"\x1b[?2004h",
            Expect {
                modes: Some(ModesExpect {
                    set: vec![crate::spec::ModeName::Dec(
                        jetty_vt::DecMode::BracketedPaste,
                    )],
                    reset: Vec::new(),
                }),
                ..Expect::default()
            },
        );
        assert_eq!(check(&modes, EngineKind::JettyVt), Outcome::Pass);
        let mut damage = case(
            b"x",
            Expect {
                damage: Some(DamageExpect {
                    rows: Some(vec![0]),
                    full: Some(false),
                    cursor_or_modes: Some(true),
                }),
                ..Expect::default()
            },
        );
        damage.steps.insert(0, SpecStep::TakeDamage);
        assert_eq!(check(&damage, EngineKind::JettyVt), Outcome::Pass);
    }

    #[test]
    fn wide_cells_and_default_colors_compare_on_every_engine() {
        let cell = |col, text: Option<&str>, kind, fg, bg| CellExpect {
            row: 0,
            col,
            text: text.map(Into::into),
            kind: Some(kind),
            fg,
            bg,
            ..CellExpect::default()
        };
        let default = Some(jetty_vt::Color::Default);
        let c = case(
            "\u{4e2d}a".as_bytes(),
            Expect {
                cells: vec![
                    cell(0, Some("\u{4e2d}"), KindExpect::Wide, default, default),
                    cell(1, Some(""), KindExpect::Spacer, default, default),
                    cell(2, Some("a"), KindExpect::Narrow, default, default),
                ],
                ..Expect::default()
            },
        );
        for e in EngineKind::ALL {
            assert_eq!(check(&c, e), Outcome::Pass, "{}", e.name());
        }
    }

    #[test]
    fn jetty_vt_reports_the_bell_as_output() {
        let c = case(b"\x07", output(vec![OutputExpect::Event("bell".into())]));
        for e in EngineKind::ALL {
            assert_eq!(check(&c, e), Outcome::Pass, "{}", e.name());
        }
    }
}
