//! Row snapshots (taken under the terminal lock) and their encoding (outside it).

use alacritty_terminal::term::cell::{Cell, Flags};
use alacritty_terminal::vte::ansi::{Color as AlacColor, NamedColor};
use jetty_protocol::{Color, EncodedRow, RowBuilder, Style, flags};

/// One cell, reduced to what the wire format needs.
#[derive(Clone, Copy, Debug)]
struct RawCell {
    ch: char,
    style: Style,
    /// Range into [`RawRow::zerowidth`].
    zw_start: u32,
    zw_len: u16,
}

/// A copied screen row, opaque to the server. Reuse the same buffers across snapshots.
#[derive(Clone, Debug, Default)]
pub struct RawRow {
    index: u16,
    cells: Vec<RawCell>,
    /// Zero-width chars of all cells in this row, back to back.
    zerowidth: Vec<char>,
}

impl RawRow {
    /// Refills this row from `line`, skipping wide-char spacer cells.
    pub(crate) fn fill<'a>(&mut self, index: u16, line: impl Iterator<Item = &'a Cell>) {
        self.index = index;
        self.cells.clear();
        self.zerowidth.clear();
        for cell in line {
            if cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
                continue;
            }
            let zw = cell.zerowidth().unwrap_or_default();
            let zw_start = u32::try_from(self.zerowidth.len()).unwrap_or(u32::MAX);
            self.zerowidth.extend_from_slice(zw);
            self.cells.push(RawCell {
                ch: cell.c,
                style: style_of(cell),
                zw_start,
                zw_len: u16::try_from(zw.len()).unwrap_or(u16::MAX),
            });
        }
    }
}

/// Encodes `raw` rows into `out` (one [`EncodedRow`] each), reusing `builder`'s scratch space.
/// Runs outside the terminal lock.
pub fn encode_rows(raw: &[RawRow], builder: &mut RowBuilder, out: &mut Vec<EncodedRow>) {
    for row in raw {
        for cell in &row.cells {
            let start = cell.zw_start as usize;
            let zw = &row.zerowidth[start..start + usize::from(cell.zw_len)];
            builder.push_cell(cell.ch, zw, cell.style);
        }
        out.push(builder.finish(row.index));
    }
}

fn style_of(cell: &Cell) -> Style {
    let mut style = Style::default();
    let (fg, fg_dim) = color_of(cell.fg);
    let (bg, bg_dim) = color_of(cell.bg);
    style.fg = fg;
    style.bg = bg;
    let f = cell.flags;
    let mut bits = 0;
    for (from, to) in [
        (Flags::BOLD, flags::BOLD),
        (Flags::ITALIC, flags::ITALIC),
        (Flags::ALL_UNDERLINES, flags::UNDERLINE),
        (Flags::INVERSE, flags::INVERSE),
        (Flags::DIM, flags::DIM),
        (Flags::WIDE_CHAR, flags::WIDE),
        (Flags::STRIKEOUT, flags::STRIKE),
        (Flags::HIDDEN, flags::HIDDEN),
    ] {
        if f.intersects(from) {
            bits |= to;
        }
    }
    if fg_dim || bg_dim {
        bits |= flags::DIM;
    }
    style.flags = bits;
    style
}

/// Maps an alacritty colour to a wire colour plus "needs the DIM flag".
fn color_of(c: AlacColor) -> (Color, bool) {
    match c {
        AlacColor::Spec(rgb) => (Color::Rgb(rgb.r, rgb.g, rgb.b), false),
        AlacColor::Indexed(i) => (Color::Indexed(i), false),
        AlacColor::Named(n) => named(n),
    }
}

fn named(n: NamedColor) -> (Color, bool) {
    use NamedColor::{
        BrightForeground, BrightWhite, Cursor, DimBlack, DimForeground, DimWhite, Foreground,
    };
    let v = n as usize;
    if v <= BrightWhite as usize {
        // Black..BrightWhite are 0..=15 (the Bright* variants follow White).
        return (Color::Indexed(u8::try_from(v).unwrap_or(0)), false);
    }
    match n {
        DimForeground => (Color::Default, true),
        Foreground | BrightForeground | Cursor => (Color::Default, false),
        _ if (DimBlack as usize..=DimWhite as usize).contains(&v) => (
            Color::Indexed(u8::try_from(v - DimBlack as usize).unwrap_or(0)),
            true,
        ),
        _ => (Color::Default, false),
    }
}
