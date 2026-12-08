//! Resizing a grid: the rows by xterm's rules, the columns by truncation (reflow follows).

use super::{Cell, CellKind, Grid, Row};
use crate::config::Size;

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
    /// Gives the grid `rows` rows, keeping the bottom of the text on the bottom as xterm does. Shrinking pushes
    /// only as many top rows into history as keep `cursor` on the screen and drops rows from the bottom; growing
    /// pulls rows back from history, then appends blank ones. Damages every row.
    #[must_use]
    pub(crate) fn resize_rows(&mut self, rows: u16, cursor: GridCursor) -> RowsResized {
        let old = self.size.rows();
        let (cursor_row, moved) = if rows < old {
            let pushed = (cursor.row + 1).saturating_sub(rows);
            for row in self.rows.drain(..usize::from(pushed)) {
                self.history.push(row);
            }
            self.rows.truncate(usize::from(rows));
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
        match how {
            ColumnResize::Reflow | ColumnResize::Truncate => self.truncate_cols(cols),
        }
        self.size = Size::new(cols, self.size.rows());
        self.damage.resize(self.size.rows());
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

    fn truncate_cols(&mut self, cols: u16) {
        let cols = usize::from(cols);
        let cut = |row: &mut Row| cut_row(row, cols);
        self.history.edit_rows(cut);
        self.rows.iter_mut().for_each(cut);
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
mod tests {
    use super::super::position::testing::{check_invariants, grid, history_text, screen_text};
    use super::super::{Cell, CellKind, LineOffset, Point};
    use super::*;

    fn cursor(row: u16, col: u16) -> GridCursor {
        GridCursor {
            row,
            col,
            pending_wrap: false,
        }
    }

    fn pending(row: u16, col: u16) -> GridCursor {
        GridCursor {
            pending_wrap: true,
            ..cursor(row, col)
        }
    }

    #[test]
    fn rows_shrink_pushes_only_to_keep_the_cursor() {
        let mut grid = grid(5, 4, 10, &["a", "b", "c", "d"]);
        let resized = grid.resize_rows(2, cursor(3, 1));
        assert_eq!(resized.cursor, cursor(1, 1));
        assert_eq!(resized.moved, -2);
        assert_eq!(screen_text(&grid), ["c", "d"]);
        assert_eq!(history_text(&grid), ["a", "b"]);
        check_invariants(&grid);
    }

    #[test]
    fn rows_shrink_drops_rows_below_the_cursor() {
        let mut grid = grid(5, 4, 10, &["a", "b", "c", "d"]);
        let resized = grid.resize_rows(2, cursor(1, 0));
        assert_eq!(resized.cursor, cursor(1, 0));
        assert_eq!(resized.moved, 0);
        assert_eq!(screen_text(&grid), ["a", "b"]);
        assert_eq!(history_text(&grid), Vec::<String>::new());
        check_invariants(&grid);
    }

    #[test]
    fn rows_grow_pulls_from_history() {
        let mut grid = grid(5, 2, 10, &["a", "b", "c", "d"]);
        let resized = grid.resize_rows(4, cursor(1, 1));
        assert_eq!(resized.cursor, cursor(3, 1));
        assert_eq!(resized.moved, 2);
        assert_eq!(screen_text(&grid), ["a", "b", "c", "d"]);
        assert_eq!(history_text(&grid), Vec::<String>::new());
        check_invariants(&grid);
    }

    #[test]
    fn rows_grow_past_history_appends_blank_rows() {
        let mut grid = grid(5, 2, 10, &["a", "b", "c"]);
        let resized = grid.resize_rows(4, cursor(1, 1));
        assert_eq!(screen_text(&grid), ["a", "b", "c", ""]);
        assert_eq!(resized.cursor, cursor(2, 1));
        assert_eq!(resized.moved, 1);
        check_invariants(&grid);
    }

    #[test]
    fn rows_resize_keeps_numbers() {
        let mut grid = grid(5, 2, 10, &["a", "b", "c"]);
        let p = grid.position_at(Point { row: -1, col: 0 }).unwrap();
        let _ = grid.resize_rows(3, cursor(1, 0));
        assert_eq!(grid.locate(p), Some(Point { row: 0, col: 0 }));
        check_invariants(&grid);
    }

    #[test]
    fn rows_shrink_with_cap_zero_drops_rows() {
        let mut grid = grid(5, 3, 0, &["a", "b", "c"]);
        let _ = grid.resize_rows(1, cursor(2, 1));
        assert_eq!(screen_text(&grid), ["c"]);
        assert_eq!(history_text(&grid), Vec::<String>::new());
        assert_eq!(
            grid.history().live_start(),
            LineOffset { line: 2, offset: 0 }
        );
    }

    #[test]
    fn truncate_clamps_the_cursor_and_blanks_a_split_wide_char() {
        let mut grid = grid(5, 1, 0, &["abc中"]);
        let cursor_after = grid.resize_cols(4, ColumnResize::Truncate, cursor(0, 4));
        assert_eq!(cursor_after, cursor(0, 3));
        let cell = grid.rows()[0].cells()[3];
        assert_eq!((cell, cell.kind()), (Cell::BLANK, CellKind::Narrow));
        check_invariants(&grid);

        let mut grid = self::grid(4, 1, 0, &["abcd"]);
        let cursor_after = grid.resize_cols(6, ColumnResize::Truncate, pending(0, 3));
        assert_eq!(cursor_after, cursor(0, 4));
    }

    #[test]
    fn truncate_cuts_history_rows_and_keeps_numbering_whole() {
        let mut grid = grid(6, 2, 10, &["abcdef+", "ghijkl", "m"]);
        let _ = grid.resize_cols(4, ColumnResize::Truncate, cursor(1, 0));
        assert_eq!(history_text(&grid), ["abcd"]);
        assert_eq!(screen_text(&grid), ["ghij", "m"]);
        check_invariants(&grid);
    }
}
