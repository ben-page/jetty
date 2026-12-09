//! Storage: cells, styles, rows, history and damage tracking, with the primitives that keep their invariants.

mod cell;
mod damage;
mod history;
mod link;
mod position;
mod reflow;
mod row;
mod style;
#[cfg(test)]
pub(crate) mod testing;

use std::mem;
use std::ops::RangeInclusive;

pub use cell::{Cell, CellKind};
pub use damage::DamageReport;
pub use history::History;
pub use link::LinkId;
pub(crate) use link::{Links, Refused};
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

    /// Sets the tab-start bit of a cell. The bit is invisible, so the row is not damaged.
    pub(crate) fn set_tab_start(&mut self, row: u16, col: usize) {
        self.rows[usize::from(row)].set_tab_start(col);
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
    /// that leave go to history, top first, only when `region` is the whole grid, and keep their soft-wrap flags.
    /// A live row whose continuation moved away stops wrapping, and so does the newest history row when a region at
    /// the top scrolls without reaching history (see [`Grid::end_moved_lines`]). A row entering history keeps its flag.
    pub(crate) fn scroll_up(&mut self, region: RangeInclusive<u16>, n: u16, blank: Cell) {
        let Some((top, len, n)) = self.region_shift(&region, n) else {
            return;
        };
        let cols = usize::from(self.size.cols());
        let to_history = len == self.rows.len();
        self.rows[top..top + len].rotate_left(n);
        self.end_moved_lines(top, to_history, (n < len).then(|| top + len - n - 1));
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

    /// Scrolls `region` up by one row for a soft wrap: the row that was last in `region` moves up and keeps wrapping,
    /// continuing on the row that opened below it. A scroll ends the line of a wrapping row it moves up
    /// ([`Grid::end_moved_lines`]), which would also blank a leading spacer, so that row is flagged only after the
    /// scroll. A row that scrolls out of a one-row region has nowhere to be moved to: it is flagged before, so it
    /// keeps the flag when that region is the whole screen and the row enters history.
    ///
    /// `region` must lie on the grid with its top at or above its bottom.
    pub(crate) fn scroll_up_continuing(&mut self, region: RangeInclusive<u16>, blank: Cell) {
        let bottom = usize::from(*region.end());
        let moves_up = region.start() < region.end();
        self.rows[bottom].set_wraps(!moves_up);
        self.scroll_up(region, 1, blank);
        if moves_up {
            self.rows[bottom - 1].set_wraps(true);
        }
    }

    /// Scrolls `region` down by `n` rows, blanking the rows that open at the top with `blank`. Rows
    /// that leave are dropped. A live row whose continuation moved away stops wrapping, and so does the newest
    /// history row when the region starts at row 0 (see [`Grid::end_moved_lines`]).
    pub(crate) fn scroll_down(&mut self, region: RangeInclusive<u16>, n: u16, blank: Cell) {
        let Some((top, len, n)) = self.region_shift(&region, n) else {
            return;
        };
        let cols = usize::from(self.size.cols());
        self.rows[top..top + len].rotate_right(n);
        self.end_moved_lines(top, false, (n < len).then(|| top + len - 1));
        for slot in &mut self.rows[top..top + n] {
            slot.reset(cols, blank);
        }
        self.damage
            .mark_range(*region.start()..region.end().saturating_add(1));
    }

    /// Ends the lines of the rows a region shift left without their continuation: the row above the region, whose
    /// next row was replaced, and `last_moved`, the shifted row now just above the opened rows (`None` when nothing
    /// was shifted), whose continuation left the region or stayed behind below it. Above a region at the top, the
    /// row above is the newest history row ([`History::end_line_before_live`]), except when `to_history`: then live
    /// row 0 follows it into history. Rows within the shifted block moved with their continuations and keep their
    /// flags; the opened rows are reset. Two rows, so a scroll of the whole screen does no per-row work.
    ///
    /// Only wrapping rows are touched. A soft wrap that is still being written survives this: `Screen::wrap_line`
    /// (through [`Grid::scroll_up_continuing`]) lowers the flag before the scroll and raises it again on the row the
    /// scroll moved up, whose continuation is the row that opened below it.
    fn end_moved_lines(&mut self, top: usize, to_history: bool, last_moved: Option<usize>) {
        match top.checked_sub(1) {
            Some(above) => end_wrapping_line(&mut self.rows[above]),
            None if !to_history => self.history.end_line_before_live(),
            None => {}
        }
        if let Some(last) = last_moved {
            end_wrapping_line(&mut self.rows[last]);
        }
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

/// Ends `row`'s line if it wraps.
fn end_wrapping_line(row: &mut Row) {
    if row.wraps() {
        row.end_line();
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
