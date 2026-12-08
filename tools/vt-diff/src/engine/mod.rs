//! The engines under test behind one trait, and a common, engine-neutral snapshot of a terminal:
//! every line of scrollback and screen, every cell's text, colors and attributes, plus the cursor.

mod alacritty;
mod jetty;
mod output;
mod rio;

use std::collections::BTreeMap;
use std::fmt::Write as _;

use crate::spec::{PositionExpect, Query, QueryResult, SpecStep, ViewportScroll};

pub use alacritty::Alacritty;
pub use jetty::JettyVt;
pub use rio::Rio;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Col {
    Named(String),
    Indexed(u8),
    Rgb(u8, u8, u8),
}

/// Attributes compared across engines.
pub mod attr {
    pub const BOLD: u16 = 1;
    pub const ITALIC: u16 = 2;
    pub const UNDERLINE: u16 = 4;
    pub const INVERSE: u16 = 8;
    pub const DIM: u16 = 16;
    pub const STRIKE: u16 = 32;
    pub const HIDDEN: u16 = 64;
    pub const DOUBLE_UNDERLINE: u16 = 128;
    pub const UNDERCURL: u16 = 256;
    pub const WIDE: u16 = 512;
    pub const SPACER: u16 = 1024;
    pub const WRAP: u16 = 2048;
    pub const BLINK: u16 = 4096;
    pub const RAPID_BLINK: u16 = 8192;
    pub const DOTTED_UNDERLINE: u16 = 16384;
    pub const DASHED_UNDERLINE: u16 = 32768;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cell {
    pub text: String,
    pub fg: Col,
    pub bg: Col,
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

#[derive(Debug)]
pub struct Snap {
    pub history: usize,
    pub lines: Vec<Vec<Cell>>,
    pub cursor: (i32, usize),
    /// The cursor waits to wrap before the next printed character.
    pub pending_wrap: bool,
}

impl Snap {
    #[allow(clippy::cast_possible_wrap)] // line counts are far below i64::MAX
    /// Differences, each prefixed with its kind (`size`, `cursor`, `text`, `color`, `attrs`).
    pub fn diff(a: &Snap, r: &Snap) -> Vec<String> {
        let mut out = Vec::new();
        if a.history != r.history || a.lines.len() != r.lines.len() {
            out.push(format!(
                "size: history alacritty {} rio {}; lines alacritty {} rio {}",
                a.history,
                r.history,
                a.lines.len(),
                r.lines.len()
            ));
        }
        if a.cursor != r.cursor {
            out.push(format!(
                "cursor: alacritty {:?} rio {:?}",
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
                out.push(format!("text: line {line} (from bottom)\n          alacritty {ta:?}\n          rio       {tr:?}"));
                continue;
            }
            for (col, (ca, cr)) in la.iter().zip(lr).enumerate() {
                if ca.fg != cr.fg || ca.bg != cr.bg {
                    let mut s = String::new();
                    let _ = write!(
                        s,
                        "color: line {line} col {col} {:?}: alacritty fg {:?} bg {:?}, rio fg {:?} bg {:?}",
                        ca.text, ca.fg, ca.bg, cr.fg, cr.bg
                    );
                    out.push(s);
                    break;
                }
                if ca.attrs != cr.attrs {
                    out.push(format!(
                        "attrs: line {line} col {col} {:?}: alacritty {:#06x} rio {:#06x}",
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
/// express this", which `conformance::EngineKind::supports` checks before a case runs.
pub trait Engine {
    fn feed(&mut self, bytes: &[u8]);
    fn resize(&mut self, cols: usize, rows: usize);
    fn snap(&self) -> Snap;
    /// Everything sent since the last call: replies, bell, title, title reset.
    fn take_output(&mut self) -> Vec<Output>;
    fn state(&self) -> Option<EngineState> {
        None
    }
    fn take_damage(&mut self) -> Option<DamageSnap> {
        None
    }
    /// The bytes a Key, Paste, Commit, Focus or Mouse step produces.
    fn host(&mut self, _step: &SpecStep) -> Option<Vec<u8>> {
        None
    }
    fn scroll_viewport(&mut self, _scroll: ViewportScroll) -> Option<()> {
        None
    }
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
