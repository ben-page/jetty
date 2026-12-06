//! Row snapshots (taken under the terminal lock) and their encoding (outside it).

use alacritty_terminal::term::cell::{Cell, Flags};
use alacritty_terminal::vte::ansi::{Color as AlacColor, NamedColor};
use jetty_protocol::{Color, EncodedRow, MAX_ZEROWIDTH_PER_CELL, RowBuilder, Style, flags};

/// One cell, reduced to what the wire format needs.
#[derive(Clone, Copy, Debug)]
struct RawCell {
    ch: char,
    style: Style,
    /// Range into [`RawRow::zerowidth`].
    zw_start: u32,
    zw_len: u16,
}

/// A pool of copied screen rows, opaque to the server. Keep one per session and pass it to every
/// snapshot: rows (and their cell buffers) beyond the current length stay allocated, so a
/// Partial then Full damage sequence does not reallocate.
#[derive(Clone, Debug, Default)]
pub struct RawRows {
    rows: Vec<RawRow>,
    len: usize,
}

impl RawRows {
    /// An empty pool.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Number of rows in the current snapshot.
    #[must_use]
    pub fn len(&self) -> usize {
        self.len
    }

    /// True if the current snapshot holds no rows.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Starts a new snapshot; pooled buffers are kept.
    pub(crate) fn clear(&mut self) {
        self.len = 0;
    }

    /// The next pooled row, allocating one only if the pool is exhausted.
    pub(crate) fn next_row(&mut self) -> &mut RawRow {
        if self.len == self.rows.len() {
            self.rows.push(RawRow::default());
        }
        self.len += 1;
        &mut self.rows[self.len - 1]
    }

    /// Cell capacity of pooled row `i` (test hook for buffer retention).
    #[cfg(test)]
    pub(crate) fn cell_capacity(&self, i: usize) -> usize {
        self.rows[i].cells.capacity()
    }

    fn current(&self) -> &[RawRow] {
        &self.rows[..self.len]
    }
}

/// One copied screen row.
#[derive(Clone, Debug, Default)]
pub(crate) struct RawRow {
    index: u16,
    cells: Vec<RawCell>,
    /// Zero-width chars of all cells in this row, back to back.
    zerowidth: Vec<char>,
}

impl RawRow {
    /// Refills this row from `line`, skipping wide-char spacer cells and
    /// keeping at most [`MAX_ZEROWIDTH_PER_CELL`] zero-width chars per cell
    /// (the renderer draws no more; a program stacking thousands of marks on
    /// one cell must not bloat every update of its row).
    pub(crate) fn fill<'a>(&mut self, index: u16, line: impl Iterator<Item = &'a Cell>) {
        self.index = index;
        self.cells.clear();
        self.zerowidth.clear();
        for cell in line {
            if cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
                continue;
            }
            let zw = cell.zerowidth().unwrap_or_default();
            let zw = &zw[..zw.len().min(MAX_ZEROWIDTH_PER_CELL)];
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

/// Encodes the rows of `raw` into `out` (one [`EncodedRow`] each), reusing `builder`'s scratch space.
/// Runs outside the terminal lock.
pub fn encode_rows(raw: &RawRows, builder: &mut RowBuilder, out: &mut Vec<EncodedRow>) {
    for row in raw.current() {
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
