//! The engine trait, jetty-vt's adapter, and a common, engine-neutral snapshot of a terminal: every line of
//! scrollback and screen, every cell's text, colors and attributes, plus the cursor. Other engines (the reference
//! engines of `tools/vt-reference`) implement [`Engine`] outside this crate.

mod jetty;

use std::collections::BTreeMap;
use std::fmt::Write as _;

use crate::spec::{PositionExpect, Query, QueryResult, SpecStep, ViewportScroll};

pub use jetty::{JettyVt, JettyVtUnderTest};

/// A color as an engine reports it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Col {
    /// A named color, by the engine's name for it.
    Named(String),
    /// A palette index.
    Indexed(u8),
    /// A true color.
    Rgb(u8, u8, u8),
}

/// Attributes compared across engines.
pub mod attr {
    /// Bold.
    pub const BOLD: u16 = 1;
    /// Italic.
    pub const ITALIC: u16 = 2;
    /// Single underline.
    pub const UNDERLINE: u16 = 4;
    /// Inverse video.
    pub const INVERSE: u16 = 8;
    /// Dim.
    pub const DIM: u16 = 16;
    /// Strikethrough.
    pub const STRIKE: u16 = 32;
    /// Hidden.
    pub const HIDDEN: u16 = 64;
    /// Double underline.
    pub const DOUBLE_UNDERLINE: u16 = 128;
    /// Curly underline.
    pub const UNDERCURL: u16 = 256;
    /// The first cell of a wide character.
    pub const WIDE: u16 = 512;
    /// The cell a wide character covers.
    pub const SPACER: u16 = 1024;
    /// The row wraps into the next.
    pub const WRAP: u16 = 2048;
    /// Slow blink.
    pub const BLINK: u16 = 4096;
    /// Rapid blink.
    pub const RAPID_BLINK: u16 = 8192;
    /// Dotted underline.
    pub const DOTTED_UNDERLINE: u16 = 16384;
    /// Dashed underline.
    pub const DASHED_UNDERLINE: u16 = 32768;
}

/// One cell of a snapshot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cell {
    /// The cell's text.
    pub text: String,
    /// The foreground color.
    pub fg: Col,
    /// The background color.
    pub bg: Col,
    /// The [`attr`] bits.
    pub attrs: u16,
    /// The underline color; `None` when the engine cannot say.
    pub ul: Option<Col>,
}

/// A row's text: cells joined, spacer cells skipped, trailing spaces trimmed.
pub fn row_text(row: &[Cell]) -> String {
    let text: String = row
        .iter()
        .filter(|c| c.attrs & attr::SPACER == 0)
        .map(|c| c.text.as_str())
        .collect();
    text.trim_end_matches(' ').to_owned()
}

/// Every line of scrollback and screen, and the cursor.
#[derive(Debug)]
pub struct Snap {
    /// Lines of scrollback above the screen.
    pub history: usize,
    /// The scrollback, then the screen, top to bottom.
    pub lines: Vec<Vec<Cell>>,
    /// The cursor as (line, column).
    pub cursor: (i32, usize),
    /// The cursor waits to wrap before the next printed character.
    pub pending_wrap: bool,
}

impl Snap {
    #[allow(clippy::cast_possible_wrap)] // line counts are far below i64::MAX
    /// Differences between `a` and `b`, which `a_name` and `b_name` label; each is prefixed with its kind
    /// (`size`, `cursor`, `text`, `color`, `attrs`).
    pub fn diff(a: &Snap, b: &Snap, a_name: &str, b_name: &str) -> Vec<String> {
        let r = b;
        let width = a_name.len().max(b_name.len());
        let mut out = Vec::new();
        if a.history != r.history || a.lines.len() != r.lines.len() {
            out.push(format!(
                "size: history {a_name} {} {b_name} {}; lines {a_name} {} {b_name} {}",
                a.history,
                r.history,
                a.lines.len(),
                r.lines.len()
            ));
        }
        if a.cursor != r.cursor {
            out.push(format!(
                "cursor: {a_name} {:?} {b_name} {:?}",
                a.cursor, r.cursor
            ));
        }
        // Normalize what neither engine draws: a tab cell is a space on screen; on a blank cell
        // only background, inverse, underline and strike are visible (xterm's erase keeps bg only).
        let norm = |c: &Cell| -> Cell {
            let mut c = c.clone();
            if c.text == "\t" {
                c.text = " ".into();
            }
            if c.text == " " {
                use attr::{
                    DOUBLE_UNDERLINE, INVERSE, SPACER, STRIKE, UNDERCURL, UNDERLINE, WIDE, WRAP,
                };
                if c.attrs & INVERSE == 0 {
                    c.fg = Col::Named("Foreground".into());
                }
                c.attrs &= INVERSE
                    | UNDERLINE
                    | DOUBLE_UNDERLINE
                    | UNDERCURL
                    | STRIKE
                    | WIDE
                    | SPACER
                    | WRAP;
            }
            c
        };
        let a = &Snap {
            history: a.history,
            cursor: a.cursor,
            pending_wrap: a.pending_wrap,
            lines: a
                .lines
                .iter()
                .map(|l| l.iter().map(norm).collect())
                .collect(),
        };
        let r = &Snap {
            history: r.history,
            cursor: r.cursor,
            pending_wrap: r.pending_wrap,
            lines: r
                .lines
                .iter()
                .map(|l| l.iter().map(norm).collect())
                .collect(),
        };
        // Align from the bottom: the screens line up even if history lengths differ.
        for (i, (la, lr)) in a.lines.iter().rev().zip(r.lines.iter().rev()).enumerate() {
            let line = -(i as i64) - 1;
            let ta: String = la.iter().map(|c| c.text.as_str()).collect();
            let tr: String = lr.iter().map(|c| c.text.as_str()).collect();
            if ta != tr {
                out.push(format!(
                    "text: line {line} (from bottom)\n          {a_name:<width$} {ta:?}\n          {b_name:<width$} {tr:?}"
                ));
                continue;
            }
            for (col, (ca, cr)) in la.iter().zip(lr).enumerate() {
                if ca.fg != cr.fg || ca.bg != cr.bg {
                    let mut s = String::new();
                    let _ = write!(
                        s,
                        "color: line {line} col {col} {:?}: {a_name} fg {:?} bg {:?}, {b_name} fg {:?} bg {:?}",
                        ca.text, ca.fg, ca.bg, cr.fg, cr.bg
                    );
                    out.push(s);
                    break;
                }
                if ca.attrs != cr.attrs {
                    out.push(format!(
                        "attrs: line {line} col {col} {:?}: {a_name} {:#06x} {b_name} {:#06x}",
                        ca.text, ca.attrs, cr.attrs
                    ));
                    break;
                }
            }
        }
        out
    }
}

/// One thing an engine sent the host, in order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Output {
    /// Bytes for the program (a reply to a query).
    Reply(Vec<u8>),
    /// Bytes a host-input step produced.
    Input(Vec<u8>),
    /// Any other event, as its canonical text.
    Event(String),
}

/// The state beyond the screen that an engine can report.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EngineState {
    /// Whether each mode is set, keyed by `spec::mode_names()`.
    pub modes: BTreeMap<String, bool>,
    /// The kitty keyboard flags in force.
    pub kitty_flags: u8,
    /// The `modifyOtherKeys` level.
    pub modify_other_keys: u8,
    /// The cursor shape's case name (`unset`, `block`, `underline`, `bar`).
    pub cursor_shape: &'static str,
    /// Whether the cursor blinks.
    pub cursor_blink: bool,
}

/// What one damage take reported.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DamageSnap {
    /// The damaged rows.
    pub rows: Vec<usize>,
    /// Everything changed.
    pub full: bool,
    /// The cursor or a mode changed.
    pub cursor_or_modes: bool,
}

/// The viewport as an engine shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ViewportSnap {
    /// Rows scrolled into history.
    pub offset: usize,
    /// Each viewport row's text, trailing spaces trimmed.
    pub rows: Vec<String>,
}

/// An engine under test. The first three methods every engine has; the rest default to "cannot
/// express this", which `EngineUnderTest::supports` checks before a case runs.
pub trait Engine {
    /// Parses `bytes` as program output.
    fn feed(&mut self, bytes: &[u8]);
    /// Resizes the grid.
    fn resize(&mut self, cols: usize, rows: usize);
    /// The whole terminal as a snapshot.
    fn snap(&self) -> Snap;
    /// Everything sent since the last call: replies, bell, title, title reset.
    fn take_output(&mut self) -> Vec<Output>;
    /// Modes, keyboard flags and cursor style; `None` when the engine cannot say.
    fn state(&self) -> Option<EngineState> {
        None
    }
    /// What changed since the last call; `None` when the engine does not track damage.
    fn take_damage(&mut self) -> Option<DamageSnap> {
        None
    }
    /// The bytes a Key, Paste, Commit, Focus or Mouse step produces.
    fn host(&mut self, _step: &SpecStep) -> Option<Vec<u8>> {
        None
    }
    /// Scrolls the viewport; `None` when the engine has none.
    fn scroll_viewport(&mut self, _scroll: ViewportScroll) -> Option<()> {
        None
    }
    /// The viewport; `None` when the engine has none.
    fn viewport(&self) -> Option<ViewportSnap> {
        None
    }
    /// Names the position at (row, col); row 0 is the live top, negative rows are history.
    fn mark(&mut self, _name: &str, _at: (i64, usize)) -> Option<()> {
        None
    }
    /// Where a mark is now, or that its text is gone; `None` when the engine cannot say.
    fn position(&self, _name: &str) -> Option<PositionExpect> {
        None
    }
    /// The answer to a query; `None` when the engine cannot answer.
    fn query(&mut self, _query: &Query) -> Option<QueryResult> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cell(text: &str) -> Cell {
        Cell {
            text: text.into(),
            fg: Col::Named("Foreground".into()),
            bg: Col::Named("Background".into()),
            attrs: 0,
            ul: None,
        }
    }

    fn snap(history: usize, texts: &[&str]) -> Snap {
        Snap {
            history,
            lines: texts.iter().map(|t| vec![cell(t)]).collect(),
            cursor: (0, 0),
            pending_wrap: false,
        }
    }

    #[test]
    fn diff_labels_name_the_engines_given() {
        let (x, y) = (snap(0, &["x"]), snap(0, &["y"]));
        let forward = Snap::diff(&x, &y, "left", "right");
        assert_eq!(
            forward,
            ["text: line -1 (from bottom)\n          left  \"x\"\n          right \"y\""]
        );
        let backward = Snap::diff(&y, &x, "left", "right");
        assert_eq!(
            backward,
            ["text: line -1 (from bottom)\n          left  \"y\"\n          right \"x\""]
        );
        // History length alone is a difference, and each side's number sits under its own label.
        let (short, long) = (snap(0, &["x"]), snap(1, &["x"]));
        assert_eq!(
            Snap::diff(&short, &long, "a", "bb"),
            ["size: history a 0 bb 1; lines a 1 bb 1"]
        );
        assert_eq!(
            Snap::diff(&long, &short, "a", "bb"),
            ["size: history a 1 bb 0; lines a 1 bb 1"]
        );
        let none: Vec<String> = Vec::new();
        assert_eq!(Snap::diff(&x, &x, "left", "right"), none);
    }
}
