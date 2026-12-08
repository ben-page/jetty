//! `Viewport`: which rows of the active screen the host is showing, scrolled back into history or live.

use crate::grid::{Grid, LineOffset, Point, Row};

/// The scrolled-back view, anchored to the text at its top row so that it stays on that text while output
/// arrives.
#[derive(Debug, Default)]
pub(crate) struct Viewport {
    /// Where the top row of the view starts; `None` follows the live screen.
    top: Option<LineOffset>,
    /// The start of the history row at the top of the view at the last damage report.
    shown: Option<LineOffset>,
}

impl Viewport {
    /// Scrolls `delta` rows into history (negative: toward live), clamped to the history held.
    pub(crate) fn scroll(&mut self, grid: &Grid, delta: i64) {
        let held = grid.history().len();
        let max = i64::try_from(held).unwrap_or(i64::MAX);
        let current = i64::try_from(self.offset(grid)).unwrap_or(i64::MAX);
        let target = current.saturating_add(delta).clamp(0, max);
        self.top = history_start(grid, usize::try_from(target).unwrap_or(usize::MAX));
    }

    /// Returns to the live screen.
    pub(crate) fn scroll_to_bottom(&mut self) {
        self.top = None;
    }

    /// How many rows into history the view is. A view whose top text was evicted pins to the oldest row.
    pub(crate) fn offset(&self, grid: &Grid) -> usize {
        let Some(top) = self.top else { return 0 };
        match grid.locate(top) {
            Some(Point { row, .. }) if row < 0 => {
                usize::try_from(row.unsigned_abs()).unwrap_or(usize::MAX)
            }
            Some(_) => 0,
            None => grid.history().len(),
        }
    }

    /// The row shown at screen row `row`.
    pub(crate) fn row<'g>(&self, grid: &'g Grid, row: u16) -> Option<&'g Row> {
        if row >= grid.size().rows() {
            return None;
        }
        let offset = self.offset(grid);
        let row = usize::from(row);
        match row.checked_sub(offset) {
            Some(live) => grid.rows().get(live),
            None => grid.history().get(grid.history().len() - offset + row),
        }
    }

    /// Appends the screen rows that changed to `out`; returns whether every row did.
    pub(crate) fn take_damage(&mut self, grid: &mut Grid, out: &mut Vec<u16>) -> bool {
        let offset = self.offset(grid);
        let top = history_start(grid, offset);
        let base = out.len();
        let full = grid.take_damage(out);
        if top != self.shown {
            self.shown = top;
            out.truncate(base);
            out.extend(0..grid.size().rows());
            return true;
        }
        if offset == 0 || full {
            return full;
        }
        let rows = usize::from(grid.size().rows());
        let mut tail = out.split_off(base);
        tail.retain_mut(|row| {
            let shifted = usize::from(*row) + offset;
            match u16::try_from(shifted) {
                Ok(shifted) if usize::from(shifted) < rows => {
                    *row = shifted;
                    true
                }
                _ => false,
            }
        });
        out.extend(tail);
        false
    }
}

/// Where the history row `n` rows above the live screen starts; `None` for 0 or a row that is not held.
fn history_start(grid: &Grid, n: usize) -> Option<LineOffset> {
    let row = -i64::try_from(n).unwrap_or(i64::MAX);
    (n > 0)
        .then(|| grid.position_at(Point { row, col: 0 }))
        .flatten()
}
