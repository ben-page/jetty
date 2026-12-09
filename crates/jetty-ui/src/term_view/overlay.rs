//! The preedit overlay (D9, D10): an input method's preedit drawn as cells on the cursor row of a
//! [`GridView`], with the cells it covers saved so they can be put back. It is display only: it
//! never touches row starts or positions, and the selection check reads the saved cells
//! ([`Overlay::under`]). Buffers are reused: drawing it again after an update allocates nothing
//! once they have grown.

use jetty_protocol::{CursorView, DecodedCell, Style, flags};
use jetty_render::grid::GridView;

use super::{blank_cell, copy_cell};
use crate::ime::PreeditCell;

/// The preedit cells, where they are drawn, and what they cover.
#[derive(Debug, Default)]
pub(super) struct Overlay {
    /// The cells as laid out; only `..len` are live, the rest keep their buffers.
    cells: Vec<PreeditCell>,
    len: usize,
    /// The layout's first column, its width in columns, and the caret's offset from `first`.
    /// Only offsets from `first` matter: the overlay is placed at the real cursor.
    first: u16,
    span: u16,
    caret: u16,
    /// Where it is drawn: the row and the first saved column; `None` while not drawn.
    drawn: Option<(u16, u16)>,
    /// The grid cells under it; only `..saved_len` are live.
    saved: Vec<DecodedCell>,
    saved_len: usize,
}

impl Overlay {
    /// Keeps a copy of `cells` and their `caret` column, as offsets from the first cell.
    pub(super) fn set(&mut self, cells: &[PreeditCell], caret: u16) {
        for (i, c) in cells.iter().enumerate() {
            if let Some(d) = self.cells.get_mut(i) {
                d.col = c.col;
                d.text.clone_from(&c.text);
                d.wide = c.wide;
                d.active = c.active;
            } else {
                self.cells.push(c.clone());
            }
        }
        self.len = cells.len();
        self.first = cells.iter().map(|c| c.col).min().unwrap_or(0);
        let end = cells
            .iter()
            .map(|c| c.col.saturating_add(if c.wide { 2 } else { 1 }))
            .max()
            .unwrap_or(0);
        self.span = end - self.first;
        self.caret = caret.saturating_sub(self.first);
    }

    /// Whether cells are set (drawn, or waiting to be drawn).
    pub(super) fn is_set(&self) -> bool {
        self.len > 0
    }

    /// Whether the cells are drawn on the grid.
    pub(super) fn is_drawn(&self) -> bool {
        self.drawn.is_some()
    }

    /// Forgets the cells and anything saved, without touching the grid.
    pub(super) fn discard(&mut self) {
        self.len = 0;
        self.drawn = None;
    }

    /// Puts the saved cells back into `g` and the cursor back at `real`, if drawn. Returns the row
    /// it was drawn on, for the caller to mark dirty.
    pub(super) fn lift(&mut self, g: &mut GridView, real: CursorView) -> Option<u16> {
        let (row, lo) = self.drawn.take()?;
        let start = usize::from(row) * usize::from(g.cols) + usize::from(lo);
        if let Some(dst) = g.cells.get_mut(start..start + self.saved_len) {
            for (d, s) in dst.iter_mut().zip(&self.saved) {
                copy_cell(d, s);
            }
        }
        g.cursor = real;
        Some(row)
    }

    /// Draws the cells on the row of the real cursor `real`, saving what they cover, and moves
    /// `g`'s cursor to the caret. They start at the cursor, shifted left to end by the last column,
    /// as [`crate::ime::layout`] places them; the columns they were laid out at do not matter. A
    /// wide char of the grid that the overlay cuts in half is blanked. Nothing is drawn while the
    /// grid is inconsistent, the cursor is off the screen or the cells do not fit. Returns the row
    /// drawn on, for the caller to mark dirty.
    pub(super) fn draw(&mut self, g: &mut GridView, real: CursorView) -> Option<u16> {
        if self.len == 0
            || self.drawn.is_some()
            || !g.is_consistent()
            || real.row >= g.rows
            || self.span > g.cols
        {
            return None;
        }
        let start = real.col.min(g.cols - self.span);
        let cols = usize::from(g.cols);
        let base = usize::from(real.row) * cols;
        let row = g.cells.get_mut(base..base + cols)?;
        let mut lo = usize::from(start);
        let mut hi = lo + usize::from(self.span);
        if lo > 0 && row.get(lo).is_some_and(|c| c.wide_spacer) {
            lo -= 1;
        }
        if row.get(hi).is_some_and(|c| c.wide_spacer) {
            hi += 1;
        }
        let covered = row.get_mut(lo..hi).unwrap_or_default();
        for (i, cell) in covered.iter_mut().enumerate() {
            if let Some(s) = self.saved.get_mut(i) {
                copy_cell(s, cell);
            } else {
                self.saved.push(cell.clone());
            }
            blank_cell(cell);
        }
        self.saved_len = covered.len();
        for c in &self.cells[..self.len] {
            let col = usize::from(start + (c.col - self.first));
            let mut style = Style::default();
            style.flags = flags::UNDERLINE
                | if c.active { flags::INVERSE } else { 0 }
                | if c.wide { flags::WIDE } else { 0 };
            if let Some(d) = row.get_mut(col) {
                d.text.clone_from(&c.text);
                d.style = style;
                d.wide_spacer = false;
            }
            if c.wide
                && let Some(d) = row.get_mut(col + 1)
            {
                d.text.clear();
                d.style = style;
                d.wide_spacer = true;
            }
        }
        g.cursor = real;
        g.cursor.col = start.saturating_add(self.caret).min(g.cols - 1);
        self.drawn = Some((real.row, u16::try_from(lo).unwrap_or(u16::MAX)));
        Some(real.row)
    }

    /// The real cell under the overlay at viewport `row`, `col`; `None` where it is not drawn.
    pub(super) fn under(&self, row: usize, col: usize) -> Option<&DecodedCell> {
        let (r, lo) = self.drawn?;
        let i = col.checked_sub(usize::from(lo))?;
        (usize::from(r) == row && i < self.saved_len)
            .then(|| self.saved.get(i))
            .flatten()
    }

    /// The text buffer address of each saved cell that has one (for tests).
    #[cfg(test)]
    pub(super) fn saved_buffers(&self) -> Vec<*const u8> {
        self.saved[..self.saved_len]
            .iter()
            .filter(|c| c.text.capacity() > 0)
            .map(|c| c.text.as_ptr())
            .collect()
    }
}
