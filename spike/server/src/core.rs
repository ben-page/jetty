//! `TermCore`: wraps `alacritty_terminal` and turns its damage into protocol updates.

use alacritty_terminal::event::VoidListener;
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::test::TermSize;
use alacritty_terminal::term::{Config, Term, TermDamage, TermMode};
use alacritty_terminal::vte::ansi::{Color, NamedColor, Processor};
use spike_proto::{Cell, Cursor, Rgb, Row, ServerMsg, flags};

pub const DEFAULT_FG: Rgb = Rgb(0xd8, 0xd8, 0xd8);
pub const DEFAULT_BG: Rgb = Rgb(0x18, 0x18, 0x18);

pub struct TermCore {
    term: Term<VoidListener>,
    parser: Processor,
    palette: [Rgb; 256],
    /// Set by `feed`/`resize`; `take_update` returns `None` when nothing happened since the last call.
    dirty: bool,
}

impl TermCore {
    pub fn new(cols: u16, rows: u16) -> Self {
        let size = TermSize::new(cols as usize, rows as usize);
        Self {
            term: Term::new(Config::default(), &size, VoidListener),
            parser: Processor::new(),
            palette: build_palette(),
            dirty: true,
        }
    }

    pub fn feed(&mut self, bytes: &[u8]) {
        self.parser.advance(&mut self.term, bytes);
        self.dirty = true;
    }

    pub fn resize(&mut self, cols: u16, rows: u16) {
        self.term
            .resize(TermSize::new(cols.max(1) as usize, rows.max(1) as usize));
        self.dirty = true;
    }

    /// True if something was fed or resized since the last `take_update`/`snapshot`.
    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    pub fn cols(&self) -> u16 {
        self.term.columns() as u16
    }

    pub fn rows(&self) -> u16 {
        self.term.screen_lines() as u16
    }

    /// Changed rows since the last call, or `None` if nothing was fed or resized.
    pub fn take_update(&mut self, seq: u64) -> Option<ServerMsg> {
        if !self.dirty {
            return None;
        }
        self.dirty = false;
        let rows = self.rows();
        let damaged: Vec<u16> = match self.term.damage() {
            TermDamage::Full => (0..rows).collect(),
            TermDamage::Partial(iter) => iter
                .filter(|d| d.is_damaged())
                .map(|d| d.line as u16)
                .collect(),
        };
        self.term.reset_damage();
        let changed = damaged
            .into_iter()
            .filter(|&r| r < rows)
            .map(|r| self.row(r))
            .collect();
        Some(ServerMsg::Update {
            seq,
            cols: self.cols(),
            rows,
            changed,
            cursor: self.cursor(),
            sent_at_us: 0,
        })
    }

    /// Full visible screen; also clears pending damage.
    pub fn snapshot(&mut self) -> ServerMsg {
        let _ = self.term.damage();
        self.term.reset_damage();
        self.dirty = false;
        let lines = (0..self.rows()).map(|r| self.row(r)).collect();
        ServerMsg::Snapshot {
            cols: self.cols(),
            rows: self.rows(),
            lines,
            cursor: self.cursor(),
        }
    }

    fn cursor(&self) -> Cursor {
        let p = self.term.grid().cursor.point;
        Cursor {
            row: p.line.0.max(0) as u16,
            col: p.column.0 as u16,
            visible: self.term.mode().contains(TermMode::SHOW_CURSOR),
        }
    }

    fn row(&self, index: u16) -> Row {
        let grid = self.term.grid();
        let line = &grid[Line(index as i32)];
        let cells = (0..grid.columns())
            .map(|c| {
                let cell = &line[Column(c)];
                Cell {
                    ch: cell.c,
                    fg: self.resolve(cell.fg),
                    bg: self.resolve(cell.bg),
                    flags: map_flags(cell.flags),
                }
            })
            .collect();
        Row { index, cells }
    }

    fn resolve(&self, color: Color) -> Rgb {
        match color {
            Color::Spec(c) => Rgb(c.r, c.g, c.b),
            Color::Indexed(i) => self.indexed(i as usize),
            Color::Named(n) => {
                let i = n as usize;
                match n {
                    _ if i < 16 => self.indexed(i),
                    NamedColor::Foreground | NamedColor::BrightForeground | NamedColor::Cursor => {
                        DEFAULT_FG
                    }
                    NamedColor::DimForeground => dim(DEFAULT_FG),
                    NamedColor::Background => DEFAULT_BG,
                    _ => dim(self.indexed(i - NamedColor::DimBlack as usize)),
                }
            }
        }
    }

    fn indexed(&self, i: usize) -> Rgb {
        match self.term.colors()[i] {
            Some(c) => Rgb(c.r, c.g, c.b),
            None => self.palette[i],
        }
    }
}

fn dim(c: Rgb) -> Rgb {
    Rgb(c.0 * 2 / 3, c.1 * 2 / 3, c.2 * 2 / 3)
}

fn map_flags(f: Flags) -> u16 {
    let mut out = 0;
    for (from, to) in [
        (Flags::BOLD, flags::BOLD),
        (Flags::ITALIC, flags::ITALIC),
        (Flags::UNDERLINE, flags::UNDERLINE),
        (Flags::INVERSE, flags::INVERSE),
        (Flags::WIDE_CHAR, flags::WIDE),
        (Flags::WIDE_CHAR_SPACER, flags::WIDE_SPACER),
    ] {
        if f.contains(from) {
            out |= to;
        }
    }
    out
}

/// xterm-style 256-color palette.
fn build_palette() -> [Rgb; 256] {
    const BASE: [Rgb; 16] = [
        Rgb(0x1d, 0x1f, 0x21),
        Rgb(0xcc, 0x66, 0x66),
        Rgb(0xb5, 0xbd, 0x68),
        Rgb(0xf0, 0xc6, 0x74),
        Rgb(0x81, 0xa2, 0xbe),
        Rgb(0xb2, 0x94, 0xbb),
        Rgb(0x8a, 0xbe, 0xb7),
        Rgb(0xc5, 0xc8, 0xc6),
        Rgb(0x66, 0x66, 0x66),
        Rgb(0xd5, 0x4e, 0x53),
        Rgb(0xb9, 0xca, 0x4a),
        Rgb(0xe7, 0xc5, 0x47),
        Rgb(0x7a, 0xa6, 0xda),
        Rgb(0xc3, 0x97, 0xd8),
        Rgb(0x70, 0xc0, 0xb1),
        Rgb(0xea, 0xea, 0xea),
    ];
    let mut p = [Rgb::default(); 256];
    p[..16].copy_from_slice(&BASE);
    let level = |v: u8| if v == 0 { 0 } else { 55 + v * 40 };
    for i in 0..216u16 {
        let (r, g, b) = ((i / 36) as u8, ((i / 6) % 6) as u8, (i % 6) as u8);
        p[16 + i as usize] = Rgb(level(r), level(g), level(b));
    }
    for i in 0..24u8 {
        let v = 8 + i * 10;
        p[232 + i as usize] = Rgb(v, v, v);
    }
    p
}
