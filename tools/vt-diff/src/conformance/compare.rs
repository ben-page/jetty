//! Compares what an engine did with a case's expectations.

use jetty_vt::Color;

use super::observe::Observed;
use crate::engine::{Cell, Col, EngineState, Output, attr, row_text};
use crate::spec::{
    ATTR_NAMES, CellExpect, DamageExpect, Expect, KindExpect, ModeName, ModesExpect, OutputExpect,
    PositionExpect, SpecCase, cursor_shape_name, escape, modify_other_keys_level,
};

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

/// The mismatches between `observed` and the expectations of `case`; empty when it passes.
#[must_use]
pub(super) fn compare(case: &SpecCase, observed: &Observed) -> Vec<String> {
    let mut out = Vec::new();
    let lines = &observed.snap.lines;
    let (history, screen) = lines.split_at(lines.len().saturating_sub(case.final_size().1));
    let expect = &case.expect;
    if let Some(want) = &expect.screen {
        rows_match(&mut out, "screen", want, screen);
    }
    if let Some(want) = &expect.scrollback {
        rows_match(&mut out, "scrollback", want, history);
    }
    if let Some((row, col)) = expect.cursor {
        let got = (i64::from(observed.snap.cursor.0), observed.snap.cursor.1);
        if got != (i64::try_from(row).unwrap_or(i64::MAX), col) {
            out.push(format!("cursor: expected ({row}, {col}) got {got:?}"));
        }
    }
    if let Some(want) = expect.pending_wrap
        && want != observed.snap.pending_wrap
    {
        out.push(format!(
            "pending_wrap: expected {want} got {}",
            observed.snap.pending_wrap
        ));
    }
    if let Some(want) = &expect.wrapped {
        let got: Vec<usize> = screen
            .iter()
            .enumerate()
            .filter(|(_, row)| row.last().is_some_and(|c| c.attrs & attr::WRAP != 0))
            .map(|(i, _)| i)
            .collect();
        let mut want = want.clone();
        want.sort_unstable();
        if want != got {
            out.push(format!("wrapped: expected {want:?} got {got:?}"));
        }
    }
    for c in &expect.cells {
        cell_matches(&mut out, c, screen);
    }
    state_matches(&mut out, expect, observed.state.as_ref());
    if let Some(want) = &expect.output {
        output_matches(&mut out, want, &observed.output);
    }
    if let Some(want) = &expect.damage {
        damage_matches(&mut out, want, observed);
    }
    for (name, want) in &expect.positions {
        let got = observed.positions.get(name).copied().flatten();
        position_matches(&mut out, name, *want, got);
    }
    if let Some(want) = &expect.viewport {
        match &observed.viewport {
            Some(got) if got.offset != want.offset => out.push(format!(
                "viewport offset: expected {} got {}",
                want.offset, got.offset
            )),
            Some(got) => text_rows_match(&mut out, "viewport", &want.rows, &got.rows),
            None => out.push("viewport: the engine does not report one".to_owned()),
        }
    }
    out.extend(observed.query_mismatches.iter().cloned());
    out
}

/// Compares expected row texts with an engine's rows; with different counts only the count is reported.
fn rows_match(out: &mut Vec<String>, what: &str, want: &[String], got: &[Vec<Cell>]) {
    let got: Vec<String> = got.iter().map(|row| row_text(row)).collect();
    text_rows_match(out, what, want, &got);
}

fn text_rows_match(out: &mut Vec<String>, what: &str, want: &[String], got: &[String]) {
    if want.len() != got.len() {
        out.push(format!(
            "{what} rows: expected {} got {}",
            want.len(),
            got.len()
        ));
        return;
    }
    for (i, (want, got)) in want.iter().zip(got).enumerate() {
        if got != want {
            out.push(format!("{what} row {i}: expected {want:?} got {got:?}"));
        }
    }
}

fn cell_matches(out: &mut Vec<String>, want: &CellExpect, screen: &[Vec<Cell>]) {
    let at = format!("cell ({}, {})", want.row, want.col);
    let Some(cell) = screen.get(want.row).and_then(|r| r.get(want.col)) else {
        out.push(format!("{at}: outside the screen"));
        return;
    };
    if let Some(text) = &want.text
        && cell.text != *text
    {
        out.push(format!("{at} text: expected {text:?} got {:?}", cell.text));
    }
    if let Some(kind) = want.kind {
        let got = if cell.attrs & attr::WIDE != 0 {
            KindExpect::Wide
        } else if cell.attrs & attr::SPACER != 0 {
            KindExpect::Spacer
        } else {
            KindExpect::Narrow
        };
        if got != kind {
            out.push(format!("{at} kind: expected {kind:?} got {got:?}"));
        }
    }
    if let Some(attrs) = &want.attrs {
        let mut names: Vec<&str> = attrs.iter().map(String::as_str).collect();
        names.sort_unstable();
        names.dedup();
        let got = attr_names(cell.attrs);
        if names != got {
            out.push(format!("{at} attrs: expected {names:?} got {got:?}"));
        }
    }
    let colors = [
        ("fg", want.fg, Some(&cell.fg), "Foreground"),
        ("bg", want.bg, Some(&cell.bg), "Background"),
        (
            "underline_color",
            want.underline_color,
            cell.ul.as_ref(),
            "Foreground",
        ),
    ];
    for (name, want, got, default) in colors {
        if let Some(want) = want
            && got.is_none_or(|got| !color_matches(want, got, default))
        {
            out.push(format!("{at} {name}: expected {want:?} got {got:?}"));
        }
    }
}

/// Whether an engine's color is the expected one; `default` is the name an engine gives the default color.
fn color_matches(want: Color, got: &Col, default: &str) -> bool {
    match (want, got) {
        (Color::Default, Col::Named(name)) => name == default,
        (Color::Indexed(want), Col::Indexed(got)) => want == *got,
        (Color::Rgb(r, g, b), Col::Rgb(gr, gg, gb)) => (r, g, b) == (*gr, *gg, *gb),
        _ => false,
    }
}

fn state_matches(out: &mut Vec<String>, expect: &Expect, state: Option<&EngineState>) {
    let wants_state = expect.modes.is_some()
        || expect.kitty_flags.is_some()
        || expect.modify_other_keys.is_some()
        || expect.cursor_shape.is_some()
        || expect.cursor_blink.is_some();
    let Some(state) = state else {
        if wants_state {
            out.push("state: the engine does not report it".to_owned());
        }
        return;
    };
    if let Some(modes) = &expect.modes {
        modes_match(out, modes, state);
    }
    if let Some(want) = expect.kitty_flags
        && want.bits() != state.kitty_flags
    {
        out.push(format!(
            "kitty_flags: expected {} got {}",
            want.bits(),
            state.kitty_flags
        ));
    }
    if let Some(want) = expect.modify_other_keys.map(modify_other_keys_level)
        && want != state.modify_other_keys
    {
        out.push(format!(
            "modify_other_keys: expected {want} got {}",
            state.modify_other_keys
        ));
    }
    if let Some(want) = expect.cursor_shape.map(cursor_shape_name)
        && want != state.cursor_shape
    {
        out.push(format!(
            "cursor_shape: expected {want} got {}",
            state.cursor_shape
        ));
    }
    if let Some(want) = expect.cursor_blink
        && want != state.cursor_blink
    {
        out.push(format!(
            "cursor_blink: expected {want} got {}",
            state.cursor_blink
        ));
    }
}

/// Only the listed modes are checked.
fn modes_match(out: &mut Vec<String>, want: &ModesExpect, state: &EngineState) {
    for (names, set) in [(&want.set, true), (&want.reset, false)] {
        for name in names.iter().copied().map(ModeName::name) {
            match state.modes.get(&name) {
                Some(&got) if got == set => {}
                Some(&got) => out.push(format!("mode {name}: expected {set} got {got}")),
                None => out.push(format!("mode {name}: the engine does not report it")),
            }
        }
    }
}

fn entry_text(entry: &OutputExpect) -> String {
    match entry {
        OutputExpect::Reply(bytes) => format!("reply {}", escape(bytes)),
        OutputExpect::Input(bytes) => format!("input {}", escape(bytes)),
        OutputExpect::Event(text) => format!("event {text}"),
    }
}

fn output_matches(out: &mut Vec<String>, want: &[OutputExpect], got: &[Output]) {
    let got: Vec<OutputExpect> = got
        .iter()
        .map(|entry| match entry {
            Output::Reply(bytes) => OutputExpect::Reply(bytes.clone()),
            Output::Input(bytes) => OutputExpect::Input(bytes.clone()),
            Output::Event(text) => OutputExpect::Event(text.clone()),
        })
        .collect();
    if want != got {
        let list = |entries: &[OutputExpect]| {
            entries
                .iter()
                .map(entry_text)
                .collect::<Vec<_>>()
                .join(", ")
        };
        out.push(format!(
            "output: expected [{}] got [{}]",
            list(want),
            list(&got)
        ));
    }
}

fn damage_matches(out: &mut Vec<String>, want: &DamageExpect, observed: &Observed) {
    let Some(got) = &observed.damage else {
        out.push("damage: the engine does not report it".to_owned());
        return;
    };
    if let Some(rows) = &want.rows {
        let mut rows = rows.clone();
        rows.sort_unstable();
        let mut got_rows = got.rows.clone();
        got_rows.sort_unstable();
        if rows != got_rows {
            out.push(format!("damage rows: expected {rows:?} got {got_rows:?}"));
        }
    }
    if let Some(full) = want.full
        && full != got.full
    {
        out.push(format!("damage full: expected {full} got {}", got.full));
    }
    if let Some(flag) = want.cursor_or_modes
        && flag != got.cursor_or_modes
    {
        out.push(format!(
            "damage cursor_or_modes: expected {flag} got {}",
            got.cursor_or_modes
        ));
    }
}

fn position_matches(
    out: &mut Vec<String>,
    name: &str,
    want: PositionExpect,
    got: Option<PositionExpect>,
) {
    let describe = |at: Option<PositionExpect>| match at {
        Some(PositionExpect::At(row, col)) => format!("({row}, {col})"),
        Some(PositionExpect::Gone) => "gone".to_owned(),
        None => "unknown".to_owned(),
    };
    if got != Some(want) {
        out.push(format!(
            "position {name}: expected {} got {}",
            describe(Some(want)),
            describe(got)
        ));
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::engine::{DamageSnap, Snap, ViewportSnap};
    use crate::spec::{CaseConfig, ViewportExpect};

    fn observed() -> Observed {
        Observed {
            snap: Snap {
                history: 0,
                lines: vec![Vec::new(); 2],
                cursor: (0, 0),
                pending_wrap: false,
            },
            state: Some(EngineState {
                modes: BTreeMap::from([("?7".to_owned(), true), ("4".to_owned(), false)]),
                kitty_flags: 1,
                modify_other_keys: 0,
                cursor_shape: "bar",
                cursor_blink: false,
            }),
            output: Vec::new(),
            damage: Some(DamageSnap {
                rows: vec![1, 0],
                full: false,
                cursor_or_modes: true,
            }),
            viewport: Some(ViewportSnap {
                offset: 1,
                rows: vec!["a".into(), "b".into()],
            }),
            positions: BTreeMap::from([
                ("gone".to_owned(), Some(PositionExpect::Gone)),
                ("here".to_owned(), Some(PositionExpect::At(0, 2))),
            ]),
            query_mismatches: vec!["step 3 query: expected None got Text(\"x\")".into()],
        }
    }

    fn compare_with(expect: Expect) -> Vec<String> {
        let case = SpecCase {
            name: "t".into(),
            covers: vec!["x".into()],
            cols: 3,
            rows: 2,
            steps: Vec::new(),
            expect,
            config: CaseConfig::default(),
            sources: vec!["s".into()],
            principle: 1,
        };
        compare(&case, &observed())
    }

    #[test]
    fn a_matching_engine_state_reports_nothing_and_a_wrong_one_names_each_field() {
        let right = Expect {
            modes: Some(ModesExpect {
                set: vec![ModeName::Dec(jetty_vt::DecMode::AutoWrap)],
                reset: vec![ModeName::Ansi(jetty_vt::AnsiMode::Insert)],
            }),
            kitty_flags: Some(jetty_vt::KittyFlags::DISAMBIGUATE),
            cursor_shape: Some(jetty_vt::CursorShape::Bar),
            cursor_blink: Some(false),
            damage: Some(DamageExpect {
                rows: Some(vec![0, 1]),
                full: Some(false),
                cursor_or_modes: Some(true),
            }),
            positions: BTreeMap::from([
                ("gone".to_owned(), PositionExpect::Gone),
                ("here".to_owned(), PositionExpect::At(0, 2)),
            ]),
            viewport: Some(ViewportExpect {
                offset: 1,
                rows: vec!["a".into(), "b".into()],
            }),
            ..Expect::default()
        };
        assert_eq!(
            compare_with(right),
            ["step 3 query: expected None got Text(\"x\")"]
        );
        let wrong = Expect {
            modes: Some(ModesExpect {
                set: vec![ModeName::Ansi(jetty_vt::AnsiMode::Insert)],
                reset: vec![ModeName::Dec(jetty_vt::DecMode::AutoWrap)],
            }),
            kitty_flags: Some(jetty_vt::KittyFlags::empty()),
            modify_other_keys: Some(jetty_vt::ModifyOtherKeys::Level2),
            cursor_shape: Some(jetty_vt::CursorShape::Block),
            cursor_blink: Some(true),
            damage: Some(DamageExpect {
                rows: Some(vec![0]),
                full: Some(true),
                cursor_or_modes: Some(false),
            }),
            positions: BTreeMap::from([
                ("gone".to_owned(), PositionExpect::At(1, 1)),
                ("here".to_owned(), PositionExpect::Gone),
            ]),
            viewport: Some(ViewportExpect {
                offset: 0,
                rows: vec!["a".into(), "b".into()],
            }),
            ..Expect::default()
        };
        assert_eq!(
            compare_with(wrong),
            [
                "mode 4: expected true got false",
                "mode ?7: expected false got true",
                "kitty_flags: expected 0 got 1",
                "modify_other_keys: expected 2 got 0",
                "cursor_shape: expected block got bar",
                "cursor_blink: expected true got false",
                "damage rows: expected [0] got [0, 1]",
                "damage full: expected true got false",
                "damage cursor_or_modes: expected false got true",
                "position gone: expected (1, 1) got gone",
                "position here: expected gone got (0, 2)",
                "viewport offset: expected 0 got 1",
                "step 3 query: expected None got Text(\"x\")",
            ]
        );
    }

    #[test]
    fn output_entries_are_listed_with_escaped_bytes() {
        let want = [OutputExpect::Reply(b"\x1b[0n".to_vec())];
        let mut out = Vec::new();
        output_matches(&mut out, &want, &[Output::Event("bell".into())]);
        assert_eq!(out, ["output: expected [reply \\e[0n] got [event bell]"]);
    }

    #[test]
    fn colors_match_by_value_and_the_default_by_the_engine_s_name() {
        let named = |name: &str| Col::Named(name.into());
        assert!(color_matches(
            Color::Default,
            &named("Foreground"),
            "Foreground"
        ));
        assert!(!color_matches(
            Color::Default,
            &named("Background"),
            "Foreground"
        ));
        assert!(color_matches(
            Color::Indexed(4),
            &Col::Indexed(4),
            "Foreground"
        ));
        assert!(!color_matches(
            Color::Indexed(4),
            &Col::Indexed(5),
            "Foreground"
        ));
        assert!(color_matches(
            Color::Rgb(1, 2, 3),
            &Col::Rgb(1, 2, 3),
            "Foreground"
        ));
        assert!(!color_matches(
            Color::Rgb(1, 2, 3),
            &Col::Indexed(1),
            "Foreground"
        ));
    }
}
