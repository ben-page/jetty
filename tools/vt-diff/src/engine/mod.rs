//! The engines under test behind one trait, and a common, engine-neutral snapshot of a terminal:
//! every line of scrollback and screen, every cell's text, colors and attributes, plus the cursor.

mod alacritty;
mod rio;

use std::fmt::Write as _;

pub use alacritty::Alacritty;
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
}

#[derive(Debug)]
pub struct Snap {
    pub history: usize,
    pub lines: Vec<Vec<Cell>>,
    pub cursor: (i32, usize),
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
            lines: a
                .lines
                .iter()
                .map(|l| l.iter().map(norm).collect())
                .collect(),
        };
        let r = &Snap {
            history: r.history,
            cursor: r.cursor,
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

pub trait Engine {
    fn feed(&mut self, bytes: &[u8]);
    fn resize(&mut self, cols: usize, rows: usize);
    fn snap(&self) -> Snap;
}
