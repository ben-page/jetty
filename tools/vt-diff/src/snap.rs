//! A common, engine-neutral snapshot of a terminal: every line of scrollback and screen, every
//! cell's text, colors and attributes, plus the cursor.

use std::fmt::Write as _;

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

// ---------------------------------------------------------------- alacritty_terminal

mod a {
    pub use alacritty_terminal::event::VoidListener;
    pub use alacritty_terminal::grid::Dimensions;
    pub use alacritty_terminal::index::{Column, Line};
    pub use alacritty_terminal::term::cell::Flags;
    pub use alacritty_terminal::term::{Config, Term};
    pub use alacritty_terminal::vte::ansi::{Color, Processor};
}

struct ASize(usize, usize);
impl a::Dimensions for ASize {
    fn total_lines(&self) -> usize {
        self.1
    }
    fn screen_lines(&self) -> usize {
        self.1
    }
    fn columns(&self) -> usize {
        self.0
    }
}

pub struct Alacritty {
    term: a::Term<a::VoidListener>,
    parser: a::Processor,
}

impl Alacritty {
    pub fn new(cols: usize, rows: usize, scrollback: usize) -> Self {
        let config = a::Config {
            scrolling_history: scrollback,
            ..a::Config::default()
        };
        Self {
            term: a::Term::new(config, &ASize(cols, rows), a::VoidListener),
            parser: a::Processor::new(),
        }
    }
}

#[allow(clippy::cast_possible_truncation)] // guarded by `< 16`
fn a_col(c: a::Color) -> Col {
    match c {
        a::Color::Named(n) if (n as usize) < 16 => Col::Indexed(n as u8),
        a::Color::Named(n) => Col::Named(format!("{n:?}")),
        a::Color::Indexed(i) => Col::Indexed(i),
        a::Color::Spec(rgb) => Col::Rgb(rgb.r, rgb.g, rgb.b),
    }
}

impl Engine for Alacritty {
    fn feed(&mut self, bytes: &[u8]) {
        self.parser.advance(&mut self.term, bytes);
    }

    fn resize(&mut self, cols: usize, rows: usize) {
        self.term.resize(ASize(cols, rows));
    }

    #[allow(clippy::cast_possible_truncation, clippy::cast_possible_wrap)] // grid sizes are far below i32::MAX
    fn snap(&self) -> Snap {
        use a::Dimensions as _;
        let grid = self.term.grid();
        let history = grid.history_size();
        let mut lines = Vec::new();
        for l in -(history as i32)..grid.screen_lines() as i32 {
            let row = &grid[a::Line(l)];
            let mut cells = Vec::with_capacity(grid.columns());
            for c in 0..grid.columns() {
                let cell = &row[a::Column(c)];
                let mut text = String::new();
                if !cell
                    .flags
                    .intersects(a::Flags::WIDE_CHAR_SPACER | a::Flags::LEADING_WIDE_CHAR_SPACER)
                {
                    text.push(cell.c);
                    if let Some(z) = cell.zerowidth() {
                        text.extend(z);
                    }
                }
                let f = cell.flags;
                let mut attrs = 0;
                for (af, bit) in [
                    (a::Flags::BOLD, attr::BOLD),
                    (a::Flags::ITALIC, attr::ITALIC),
                    (a::Flags::UNDERLINE, attr::UNDERLINE),
                    (a::Flags::INVERSE, attr::INVERSE),
                    (a::Flags::DIM, attr::DIM),
                    (a::Flags::STRIKEOUT, attr::STRIKE),
                    (a::Flags::HIDDEN, attr::HIDDEN),
                    (a::Flags::DOUBLE_UNDERLINE, attr::DOUBLE_UNDERLINE),
                    (a::Flags::UNDERCURL, attr::UNDERCURL),
                    (a::Flags::WIDE_CHAR, attr::WIDE),
                    (
                        a::Flags::WIDE_CHAR_SPACER | a::Flags::LEADING_WIDE_CHAR_SPACER,
                        attr::SPACER,
                    ),
                    (a::Flags::WRAPLINE, attr::WRAP),
                ] {
                    if f.intersects(af) {
                        attrs |= bit;
                    }
                }
                cells.push(Cell {
                    text,
                    fg: a_col(cell.fg),
                    bg: a_col(cell.bg),
                    attrs,
                });
            }
            lines.push(cells);
        }
        let p = grid.cursor.point;
        Snap {
            history,
            lines,
            cursor: (p.line.0, p.column.0),
        }
    }
}

// ---------------------------------------------------------------- rio-vt

mod r {
    pub use rio_vt::ansi::CursorShape;
    pub use rio_vt::config::colors::AnsiColor;
    pub use rio_vt::crosswords::grid::Dimensions;
    pub use rio_vt::crosswords::pos::{Column, Line};
    pub use rio_vt::crosswords::square::Wide;
    pub use rio_vt::crosswords::style::StyleFlags;
    pub use rio_vt::crosswords::{Crosswords, CrosswordsSize};
    pub use rio_vt::event::{VoidListener, WindowId};
    pub use rio_vt::performer::handler::Processor;
}

pub struct Rio {
    term: r::Crosswords<r::VoidListener>,
    parser: r::Processor,
}

impl Rio {
    pub fn new(cols: usize, rows: usize, scrollback: usize) -> Self {
        let size = r::CrosswordsSize::new(cols, rows);
        let mut term = r::Crosswords::new(
            size,
            r::CursorShape::Block,
            r::VoidListener,
            r::WindowId::from(0),
            0,
            scrollback,
        );
        // Like for like: alacritty has no mode 2027; rio defaults it on. The corpus turns it on explicitly.
        term.set_grapheme_clustering(false);
        Self {
            term,
            parser: r::Processor::default(),
        }
    }
}

#[allow(clippy::cast_possible_truncation)] // guarded by `< 16`
fn r_col(c: r::AnsiColor) -> Col {
    match c {
        r::AnsiColor::Named(n) if (n as usize) < 16 => Col::Indexed(n as u8),
        r::AnsiColor::Named(n) => Col::Named(format!("{n:?}")),
        r::AnsiColor::Indexed(i) => Col::Indexed(i),
        r::AnsiColor::Spec(rgb) => Col::Rgb(rgb.r, rgb.g, rgb.b),
    }
}

impl Engine for Rio {
    fn feed(&mut self, bytes: &[u8]) {
        self.parser.advance(&mut self.term, bytes);
    }

    fn resize(&mut self, cols: usize, rows: usize) {
        self.term.resize(r::CrosswordsSize::new(cols, rows));
    }

    #[allow(clippy::cast_possible_truncation, clippy::cast_possible_wrap)] // grid sizes are far below i32::MAX
    fn snap(&self) -> Snap {
        use r::Dimensions as _;
        let grid = &self.term.grid;
        let history = grid.history_size();
        let mut lines = Vec::new();
        for l in -(history as i32)..grid.screen_lines() as i32 {
            let row = &grid[r::Line(l)];
            let mut cells = Vec::with_capacity(grid.columns());
            for c in 0..grid.columns() {
                let sq = row[r::Column(c)];
                let wide = sq.wide();
                let spacer = !matches!(wide, r::Wide::Narrow | r::Wide::Wide);
                let mut text = String::new();
                if !spacer {
                    // rio stores an empty cell as NUL; alacritty as a space.
                    text.push(if sq.c() == '\0' { ' ' } else { sq.c() });
                    // Checked: a background-only cell keeps its blue channel in the extras-id bits.
                    if let Some(e) = sq
                        .extras_id_checked()
                        .and_then(|id| grid.extras_table.get(id))
                    {
                        text.extend(e.zerowidth.iter());
                    }
                }
                let style = grid.style_of(&sq);
                let f = style.flags;
                let mut attrs = 0;
                for (rf, bit) in [
                    (r::StyleFlags::BOLD, attr::BOLD),
                    (r::StyleFlags::ITALIC, attr::ITALIC),
                    (r::StyleFlags::UNDERLINE, attr::UNDERLINE),
                    (r::StyleFlags::INVERSE, attr::INVERSE),
                    (r::StyleFlags::DIM, attr::DIM),
                    (r::StyleFlags::STRIKEOUT, attr::STRIKE),
                    (r::StyleFlags::HIDDEN, attr::HIDDEN),
                    (r::StyleFlags::DOUBLE_UNDERLINE, attr::DOUBLE_UNDERLINE),
                    (r::StyleFlags::UNDERCURL, attr::UNDERCURL),
                ] {
                    if f.intersects(rf) {
                        attrs |= bit;
                    }
                }
                if matches!(wide, r::Wide::Wide) {
                    attrs |= attr::WIDE;
                }
                if spacer {
                    attrs |= attr::SPACER;
                }
                if sq.wrapline() {
                    attrs |= attr::WRAP;
                }
                cells.push(Cell {
                    text,
                    fg: r_col(style.fg),
                    bg: r_col(style.bg),
                    attrs,
                });
            }
            lines.push(cells);
        }
        let p = grid.cursor.pos;
        Snap {
            history,
            lines,
            cursor: (p.row.0, p.col.0),
        }
    }
}
