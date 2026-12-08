//! Storage: cells, styles, rows, history and damage tracking, with the primitives that keep their invariants.

mod cell;
mod damage;
mod history;
mod position;
mod reflow;
mod row;
mod style;

use std::mem;
use std::ops::{Range, RangeInclusive};

pub use cell::{Cell, CellKind};
pub use damage::DamageReport;
pub use history::History;
pub(crate) use position::LineOffset;
pub use position::Position;
pub(crate) use reflow::{ColumnResize, GridCursor};
#[cfg(test)]
pub(crate) use row::MAX_ZERO_WIDTH_PER_CELL;
pub use row::{MarkKinds, Row};
pub use style::{Attrs, Blink, Color, Style, StyleId, Styles, Underline};

use crate::config::Size;
use damage::Damage;

/// Which of a terminal's two screens.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ScreenKind {
    /// The main screen, which keeps scrollback.
    #[default]
    Primary,
    /// The alternate screen of full-screen programs.
    Alternate,
}

/// A position in a screen's text. Row 0 is the top of the live screen; history rows are negative.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Point {
    /// The row: 0 is the top of the live screen, negative rows are history.
    pub row: i64,
    /// The column.
    pub col: u16,
}

/// A screen's rows, its scrollback and which rows changed.
#[derive(Debug)]
pub struct Grid {
    rows: Vec<Row>,
    size: Size,
    history: History,
    damage: Damage,
}

impl Grid {
    /// A blank grid of `size` keeping up to `scrollback` rows of history.
    pub(crate) fn new(size: Size, scrollback: usize) -> Self {
        let rows = (0..size.rows())
            .map(|_| Row::new(usize::from(size.cols()), Cell::BLANK))
            .collect();
        Self {
            rows,
            size,
            history: History::new(scrollback),
            damage: Damage::new(size.rows()),
        }
    }

    /// The grid's size.
    #[must_use]
    pub fn size(&self) -> Size {
        self.size
    }

    /// The live rows, top first.
    #[must_use]
    pub fn rows(&self) -> &[Row] {
        &self.rows
    }

    /// The rows that scrolled off the top.
    #[must_use]
    pub fn history(&self) -> &History {
        &self.history
    }

    /// The live row `row`, for writing; it is marked damaged. `row` must be on the screen.
    pub(crate) fn row_mut(&mut self, row: u16) -> &mut Row {
        self.damage.mark(row);
        &mut self.rows[usize::from(row)]
    }

    /// Records a horizontal tab over `cols` of row `row` (see [`Row::mark_tab_start`]). The bit is invisible, so
    /// the row is not damaged.
    pub(crate) fn mark_tab_start(&mut self, row: u16, cols: Range<usize>) {
        self.rows[usize::from(row)].mark_tab_start(cols);
    }

    #[expect(dead_code, reason = "used by plan 02")]
    /// Marks `rows` damaged.
    pub(crate) fn mark_rows(&mut self, rows: Range<u16>) {
        self.damage.mark_range(rows);
    }

    /// Marks every row damaged.
    pub(crate) fn mark_all(&mut self) {
        self.damage.mark_all();
    }

    /// Appends the damaged rows to `out` and clears the damage; returns whether every row was damaged.
    pub(crate) fn take_damage(&mut self, out: &mut Vec<u16>) -> bool {
        self.damage.take(out)
    }

    /// Blanks the other half of the wide character that the cell at (`row`, `col`) is half of, keeping its
    /// style. Does nothing when the cell is not half of a pair.
    pub(crate) fn clear_wide_pair(&mut self, row: u16, col: u16) {
        let col = usize::from(col);
        let cells = self.rows[usize::from(row)].cells();
        let other = match cells.get(col).map(|cell| cell.kind()) {
            Some(CellKind::Wide) => col + 1,
            Some(CellKind::Spacer) if col > 0 => col - 1,
            _ => return,
        };
        let Some(&cell) = cells.get(other) else {
            return;
        };
        self.row_mut(row)
            .fill(other..other + 1, Cell::new(' ', cell.style()));
    }

    /// Scrolls `region` up by `n` rows, blanking the rows that open at the bottom with `blank`. The rows
    /// that leave go to history, top first, only when `region` is the whole grid.
    pub(crate) fn scroll_up(&mut self, region: RangeInclusive<u16>, n: u16, blank: Cell) {
        let Some((top, len, n)) = self.region_shift(&region, n) else {
            return;
        };
        let cols = usize::from(self.size.cols());
        let to_history = len == self.rows.len();
        self.rows[top..top + len].rotate_left(n);
        for slot in &mut self.rows[top + len - n..top + len] {
            if to_history {
                let leaving = mem::replace(slot, Row::new(0, blank));
                *slot = self
                    .history
                    .push(leaving)
                    .unwrap_or_else(|| Row::new(0, blank));
            }
            slot.reset(cols, blank);
        }
        self.damage
            .mark_range(*region.start()..region.end().saturating_add(1));
    }

    /// Scrolls `region` down by `n` rows, blanking the rows that open at the top with `blank`. Rows
    /// that leave are dropped.
    pub(crate) fn scroll_down(&mut self, region: RangeInclusive<u16>, n: u16, blank: Cell) {
        let Some((top, len, n)) = self.region_shift(&region, n) else {
            return;
        };
        let cols = usize::from(self.size.cols());
        self.rows[top..top + len].rotate_right(n);
        for slot in &mut self.rows[top..top + n] {
            slot.reset(cols, blank);
        }
        self.damage
            .mark_range(*region.start()..region.end().saturating_add(1));
    }

    /// The region as (first row, row count, rows to shift clamped to the count); `None` if there is nothing to move.
    fn region_shift(&self, region: &RangeInclusive<u16>, n: u16) -> Option<(usize, usize, usize)> {
        let top = usize::from(*region.start());
        let bottom = usize::from(*region.end()).min(self.rows.len().checked_sub(1)?);
        let len = (bottom + 1).checked_sub(top).filter(|&len| len > 0)?;
        let n = usize::from(n).min(len);
        (n > 0).then_some((top, len, n))
    }
}

#[cfg(test)]
impl Grid {
    /// The text of live row `row`, for tests: no spacers or marks, trailing spaces trimmed.
    pub(crate) fn text(&self, row: u16) -> String {
        self.rows[usize::from(row)].text()
    }
}

#[cfg(test)]
mod tests;
