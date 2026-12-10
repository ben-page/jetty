//! The reference engines' supported-feature rule, checked case by case.

use vt_diff::conformance::{Outcome, check};
use vt_diff::spec::{
    ATTR_NAMES, CaseConfig, CellExpect, DamageExpect, Expect, ModesExpect, ViewportExpect,
    ViewportScroll,
};

use super::*;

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

fn output(entries: Vec<OutputExpect>) -> Expect {
    Expect {
        output: Some(entries),
        ..Expect::default()
    }
}

/// A case with one cell expectation: these attribute names at (0, 0).
fn one_cell_with(names: &[&str]) -> SpecCase {
    case(
        b"x",
        Expect {
            cells: vec![CellExpect {
                attrs: Some(names.iter().map(|s| (*s).to_owned()).collect()),
                ..CellExpect::default()
            }],
            ..Expect::default()
        },
    )
}

#[test]
fn reference_engines_support_exactly_the_named_attributes() {
    // By name, so a reordered or longer ATTR_NAMES cannot change what counts as supported.
    let supported = [
        "bold",
        "italic",
        "underline",
        "inverse",
        "dim",
        "strike",
        "hidden",
        "double-underline",
        "undercurl",
    ];
    for name in supported {
        assert!(
            ATTR_NAMES.iter().any(|(known, _)| *known == name),
            "{name} is not an attribute name"
        );
    }
    for (name, _) in ATTR_NAMES {
        let c = one_cell_with(&[name]);
        let want = if supported.contains(&name) {
            Ok(())
        } else {
            Err(format!("attribute {name}"))
        };
        for e in EngineKind::REFERENCES {
            assert_eq!(e.supports(&c), want, "{} on {name}", e.name());
        }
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
                check(&c, &e),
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
