//! Row snapshots (taken under the terminal lock) and their encoding (outside it).

use jetty_protocol::{Color, EncodedRow, MAX_ZEROWIDTH_PER_CELL, RowBuilder, Style, flags};
use jetty_vt::{
    Attrs, CellKind, Color as VtColor, Row as VtRow, Style as VtStyle, Styles, Underline,
};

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
    /// Refills this row from `row`, skipping wide-character spacer cells and keeping at most
    /// [`MAX_ZEROWIDTH_PER_CELL`] zero-width chars per cell (the renderer draws no more; a program
    /// stacking thousands of marks on one cell must not bloat every update of its row).
    pub(crate) fn fill(&mut self, index: u16, row: &VtRow, styles: &Styles) {
        self.index = index;
        self.cells.clear();
        self.zerowidth.clear();
        for (col, cell) in row.cells().iter().enumerate() {
            let kind = cell.kind();
            if kind == CellKind::Spacer {
                continue;
            }
            let zw_start = u32::try_from(self.zerowidth.len()).unwrap_or(u32::MAX);
            let zw = if cell.has_extras() {
                row.zero_width(col)
            } else {
                ""
            };
            self.zerowidth
                .extend(zw.chars().take(MAX_ZEROWIDTH_PER_CELL));
            self.cells.push(RawCell {
                ch: cell.ch(),
                style: style_of(styles.get(cell.style()), kind == CellKind::Wide),
                zw_start,
                zw_len: u16::try_from(self.zerowidth.len() - zw_start as usize).unwrap_or(u16::MAX),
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

fn style_of(style: &VtStyle, wide: bool) -> Style {
    let mut bits = 0;
    for (from, to) in [
        (Attrs::BOLD, flags::BOLD),
        (Attrs::FAINT, flags::DIM),
        (Attrs::ITALIC, flags::ITALIC),
        (Attrs::INVERSE, flags::INVERSE),
        (Attrs::HIDDEN, flags::HIDDEN),
        (Attrs::STRIKE, flags::STRIKE),
    ] {
        if style.attrs.contains(from) {
            bits |= to;
        }
    }
    if style.underline != Underline::None {
        bits |= flags::UNDERLINE;
    }
    if wide {
        bits |= flags::WIDE;
    }
    let mut out = Style::default();
    out.fg = color_of(style.fg);
    out.bg = color_of(style.bg);
    out.flags = bits;
    out
}

fn color_of(color: VtColor) -> Color {
    match color {
        VtColor::Default => Color::Default,
        VtColor::Indexed(i) => Color::Indexed(i),
        VtColor::Rgb(r, g, b) => Color::Rgb(r, g, b),
    }
}
