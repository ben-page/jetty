//! Compares an engine's snapshot with a case's expectations.

use crate::engine::{Cell, Snap, attr};
use crate::spec::{ATTR_NAMES, SpecCase};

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

/// The mismatches between `snap` and the expectations of `case`; empty when it passes.
#[must_use]
pub(super) fn compare(case: &SpecCase, snap: &Snap) -> Vec<String> {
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
