//! Row snapshots (taken under the terminal lock) and their encoding (outside it).

use jetty_protocol::{Color, EncodedRow, MAX_ZEROWIDTH_PER_CELL, RowBuilder, Style, flags};
use rio_vt::config::colors::{AnsiColor, NamedColor};
use rio_vt::crosswords::grid::row::Row;
use rio_vt::crosswords::grid::{Dimensions, Grid};
use rio_vt::crosswords::square::{Square, Wide};
use rio_vt::crosswords::style::{Style as RioStyle, StyleFlags};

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
    /// Refills this row from `line` of `grid`, skipping wide-char spacer
    /// cells and keeping at most [`MAX_ZEROWIDTH_PER_CELL`] zero-width chars
    /// per cell (the renderer draws no more; a program stacking thousands of
    /// marks on one cell must not bloat every update of its row).
    ///
    /// rio-vt stores a never-written or erased cell as NUL, and a cell that only
    /// carries a background as a background-only cell; both become a space with
    /// that background.
    pub(crate) fn fill(&mut self, index: u16, grid: &Grid<Square>, line: &Row<Square>) {
        self.index = index;
        self.cells.clear();
        self.zerowidth.clear();
        for &sq in line.inner.iter().take(grid.columns()) {
            let wide = sq.wide();
            if wide == Wide::Spacer {
                continue;
            }
            let zw = sq
                .extras_id_checked()
                .and_then(|id| grid.extras_table.get(id))
                .map_or(&[][..], |e| e.zerowidth.as_slice());
            let zw = &zw[..zw.len().min(MAX_ZEROWIDTH_PER_CELL)];
            let zw_start = u32::try_from(self.zerowidth.len()).unwrap_or(u32::MAX);
            self.zerowidth.extend_from_slice(zw);
            let ch = match sq.c() {
                // No test reaches the background-only arm, and it stays: rio-vt documents the content
                // tag as the contract (square.rs: for a bg-only cell the upper bits hold the
                // background colour, so `c()` and the style id are not text), and `is_bg_only()` is
                // that tag test. Do not rely on `c()` happening to be blank.
                _ if sq.is_bg_only() || wide == Wide::LeadingSpacer => ' ',
                '\0' => ' ',
                ch => ch,
            };
            self.cells.push(RawCell {
                ch,
                style: style_of(&grid.style_of(&sq), wide == Wide::Wide),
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

fn style_of(s: &RioStyle, wide: bool) -> Style {
    let mut style = Style::default();
    let (fg, fg_dim) = color_of(s.fg);
    let (bg, bg_dim) = color_of(s.bg);
    style.fg = fg;
    style.bg = bg;
    let f = s.flags;
    let mut bits = 0;
    for (from, to) in [
        (StyleFlags::BOLD, flags::BOLD),
        (StyleFlags::ITALIC, flags::ITALIC),
        (StyleFlags::ALL_UNDERLINES, flags::UNDERLINE),
        (StyleFlags::INVERSE, flags::INVERSE),
        (StyleFlags::DIM, flags::DIM),
        (StyleFlags::STRIKEOUT, flags::STRIKE),
        (StyleFlags::HIDDEN, flags::HIDDEN),
    ] {
        if f.intersects(from) {
            bits |= to;
        }
    }
    if wide {
        bits |= flags::WIDE;
    }
    if fg_dim || bg_dim {
        bits |= flags::DIM;
    }
    style.flags = bits;
    style
}

/// Maps a rio-vt colour to a wire colour plus "needs the DIM flag".
fn color_of(c: AnsiColor) -> (Color, bool) {
    match c {
        AnsiColor::Spec(rgb) => (Color::Rgb(rgb.r, rgb.g, rgb.b), false),
        AnsiColor::Indexed(i) => (Color::Indexed(i), false),
        AnsiColor::Named(n) => named(n),
    }
}

fn named(n: NamedColor) -> (Color, bool) {
    use NamedColor::{
        Cursor, DimBlack, DimForeground, DimWhite, Foreground, LightForeground, LightWhite,
    };
    let v = n as usize;
    if v <= LightWhite as usize {
        // Black..LightWhite are 0..=15 (the Light* variants follow White).
        return (Color::Indexed(u8::try_from(v).unwrap_or(0)), false);
    }
    match n {
        DimForeground => (Color::Default, true),
        Foreground | LightForeground | Cursor => (Color::Default, false),
        _ if (DimBlack as usize..=DimWhite as usize).contains(&v) => (
            Color::Indexed(u8::try_from(v - DimBlack as usize).unwrap_or(0)),
            true,
        ),
        _ => (Color::Default, false),
    }
}
