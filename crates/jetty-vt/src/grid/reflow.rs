//! Resizing a grid: the rows keeping the text below the cursor where they can, the columns by reflow or truncation.

mod rewrap;

use std::mem;

use super::{Cell, CellKind, Grid, LineOffset, Point, Row};
use crate::config::Size;
use rewrap::{Rewrapped, Rewrapper, take_row};

/// A cursor as the grid sees it: a place on the screen and whether the next character wraps first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct GridCursor {
    pub(crate) row: u16,
    pub(crate) col: u16,
    pub(crate) pending_wrap: bool,
}

/// What a column change does to the text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ColumnResize {
    /// Soft-wrapped lines are re-split at the new width.
    Reflow,
    /// Every row is cut or padded at the new width.
    Truncate,
}

/// The cursor after a row change, and how far the text moved under it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct RowsResized {
    pub(crate) cursor: GridCursor,
    /// Rows pulled back from history (positive) or pushed into it (negative).
    pub(crate) moved: i32,
}

impl Grid {
    /// Gives the grid `rows` rows. Shrinking loses as little text as it can while `cursor` keeps its row: it drops
    /// blank rows below the cursor first, then pushes top rows into history (a grid with no history drops them),
    /// and drops rows below the cursor that hold text only when the cursor has reached the top. Growing pulls rows
    /// back from history, then appends blank ones. Damages every row.
    #[must_use]
    pub(crate) fn resize_rows(&mut self, rows: u16, cursor: GridCursor) -> RowsResized {
        let old = self.size.rows();
        let (cursor_row, moved) = if rows < old {
            let blank_below = self
                .rows
                .iter()
                .skip(usize::from(cursor.row) + 1)
                .rev()
                .take_while(|row| row.is_blank())
                .count();
            let trimmed = u16::try_from(blank_below).unwrap_or(u16::MAX);
            let pushed = (old - rows).saturating_sub(trimmed).min(cursor.row);
            for row in self.rows.drain(..usize::from(pushed)) {
                self.history.push(row);
            }
            self.rows.truncate(usize::from(rows));
            if let Some(last) = self.rows.last_mut() {
                last.end_line();
            }
            (cursor.row - pushed, -i32::from(pushed))
        } else {
            let wanted = usize::from(rows - old);
            let mut pulled = 0_u16;
            while usize::from(pulled) < wanted {
                let Some(row) = self.history.pop_newest() else {
                    break;
                };
                self.rows.insert(0, row);
                pulled += 1;
            }
            let cols = usize::from(self.size.cols());
            self.rows
                .resize_with(usize::from(rows), || Row::new(cols, Cell::BLANK));
            (cursor.row + pulled, i32::from(pulled))
        };
        self.size = Size::new(self.size.cols(), rows);
        self.damage.resize(rows);
        RowsResized {
            cursor: GridCursor {
                row: cursor_row,
                ..cursor
            },
            moved,
        }
    }

    /// Gives the grid `cols` columns and returns where `cursor` goes. Damages every row.
    #[must_use]
    pub(crate) fn resize_cols(
        &mut self,
        cols: u16,
        how: ColumnResize,
        cursor: GridCursor,
    ) -> GridCursor {
        let cursor = match how {
            ColumnResize::Reflow => self.reflow_cols(cols, cursor),
            ColumnResize::Truncate => self.truncate_cols(cols, cursor),
        };
        self.size = Size::new(cols, self.size.rows());
        self.damage.resize(self.size.rows());
        cursor
    }

    /// Re-splits every soft-wrapped line, scrollback included, at `cols`. The screen keeps the text at its top
    /// where it can, and the cursor stays on its character. Rows that overflow the screen go to history.
    fn reflow_cols(&mut self, cols: u16, cursor: GridCursor) -> GridCursor {
        let rows = usize::from(self.size.rows());
        let used = self.used_rows(cursor.row);
        let top = self.history.live_start();
        let cursor_at = self
            .position_at(Point {
                row: i64::from(cursor.row),
                col: 0,
            })
            .map_or(top, |start| LineOffset {
                offset: start
                    .offset
                    .saturating_add(u32::from(cursor.col) + u32::from(cursor.pending_wrap)),
                ..start
            });

        let (first, held) = self.history.take_rows();
        let mut rewrapper = Rewrapper::new(cols, first);
        let mut screen = mem::take(&mut self.rows);
        for row in screen.split_off(used) {
            rewrapper.recycle(row);
        }
        for row in held.into_iter().chain(screen) {
            rewrapper.push(row);
        }
        let Rewrapped {
            rows: mut out,
            starts,
            mut spare,
        } = rewrapper.finish();

        let holding = |at: LineOffset| {
            starts
                .partition_point(|start| *start <= at)
                .saturating_sub(1)
        };
        // `starts` is never empty: `used_rows` is at least 1, so at least one row was pushed. `holding` and the
        // clamps below keep `cursor_row` and `screen_top` inside it.
        let cursor_row = holding(cursor_at);
        let screen_top = holding(top)
            .max(out.len().saturating_sub(rows))
            .min(cursor_row);
        self.rows = out.split_off(screen_top);
        self.rows.truncate(rows);
        if let Some(last) = self.rows.last_mut() {
            last.end_line();
        }
        let width = usize::from(cols);
        self.rows.resize_with(rows, || take_row(&mut spare, width));
        self.history
            .rebuild(out, &starts[..screen_top], starts[screen_top]);

        let column = cursor_at.offset.saturating_sub(starts[cursor_row].offset);
        let row = u16::try_from(cursor_row - screen_top).unwrap_or(self.size.rows() - 1);
        match u16::try_from(column) {
            Ok(col) if col < cols => GridCursor {
                row,
                col,
                pending_wrap: false,
            },
            _ => GridCursor {
                row,
                col: cols - 1,
                pending_wrap: column == u32::from(cols),
            },
        }
    }

    /// The number of top screen rows holding text: through the cursor row or the last row with content, and on
    /// through the rows that line wraps onto.
    fn used_rows(&self, cursor_row: u16) -> usize {
        let content = self.rows.iter().rposition(|row| !row.is_blank());
        let mut last = content.unwrap_or(0).max(usize::from(cursor_row));
        while self.rows[last].wraps() && last + 1 < self.rows.len() {
            last += 1;
        }
        last + 1
    }

    /// Cuts or pads every row at `cols` and clamps the cursor.
    fn truncate_cols(&mut self, cols: u16, cursor: GridCursor) -> GridCursor {
        let width = usize::from(cols);
        debug_assert!(
            self.history.is_empty(),
            "truncating columns needs an empty history: only the alternate grid does it"
        );
        self.rows.iter_mut().for_each(|row| cut_row(row, width));
        let logical = cursor.col + u16::from(cursor.pending_wrap);
        if logical < cols {
            GridCursor {
                col: logical,
                pending_wrap: false,
                ..cursor
            }
        } else {
            GridCursor {
                col: cols - 1,
                ..cursor
            }
        }
    }
}

/// Makes `row` `cols` cells wide. A wide head left without its spacer, or a leading spacer no longer in the last
/// column, becomes a blank in its style.
fn cut_row(row: &mut Row, cols: usize) {
    row.resize(cols, Cell::BLANK);
    for col in 0..cols {
        let cell = row.cells()[col];
        let broken = match cell.kind() {
            CellKind::Wide => col + 1 == cols,
            CellKind::LeadingSpacer => col + 1 != cols,
            CellKind::Narrow | CellKind::Spacer => false,
        };
        if broken {
            row.fill(col..col + 1, Cell::new(' ', cell.style()));
        }
    }
}

#[cfg(test)]
mod tests;
