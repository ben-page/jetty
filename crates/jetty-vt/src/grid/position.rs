//! `Position`: a stable name for a place in a screen's text.

use super::history::HistoryHit;
use super::{CellKind, Grid, Point, Row, ScreenKind};

/// A place in a screen's text, named so that it survives scrolling until the text itself is gone.
///
/// A position is a logical line number plus a cell offset in that line. Line numbers rise as text is written and
/// are never reused on a screen. A history row's position never changes. Live rows carry no line id, so a soft-wrap
/// flag changing on one live row renumbers every live row below it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Position {
    screen: ScreenKind,
    line: u64,
    offset: u32,
}

impl Position {
    /// Rebuilds a position from its parts, as [`screen`](Self::screen), [`line`](Self::line) and
    /// [`offset`](Self::offset) return them.
    #[must_use]
    pub fn new(screen: ScreenKind, line: u64, offset: u32) -> Self {
        Self {
            screen,
            line,
            offset,
        }
    }

    /// The screen the position is on.
    #[must_use]
    pub fn screen(self) -> ScreenKind {
        self.screen
    }

    /// The number of the position's logical line on its screen.
    #[must_use]
    pub fn line(self) -> u64 {
        self.line
    }

    /// The cells from the start of the line: a wide character counts 2 and a leading spacer 0.
    #[must_use]
    pub fn offset(self) -> u32 {
        self.offset
    }

    /// The position without its screen.
    pub(crate) fn at(self) -> LineOffset {
        LineOffset {
            line: self.line,
            offset: self.offset,
        }
    }
}

/// A place in one grid's text: a logical line and a cell offset in it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct LineOffset {
    pub(crate) line: u64,
    pub(crate) offset: u32,
}

impl LineOffset {
    /// Where the row after `row` starts when `row` starts here: further along the line if `row` wraps, else at the
    /// start of the next line.
    pub(in crate::grid) fn after(self, row: &Row) -> Self {
        if row.wraps() {
            Self {
                line: self.line,
                offset: self.offset.saturating_add(content_len(row)),
            }
        } else {
            Self {
                line: self.line.saturating_add(1),
                offset: 0,
            }
        }
    }
}

/// The cells `row` adds to its line: all of them, less a trailing leading spacer on a wrapping row.
pub(in crate::grid) fn content_len(row: &Row) -> u32 {
    let spacer = row.wraps()
        && row
            .cells()
            .last()
            .is_some_and(|cell| cell.kind() == CellKind::LeadingSpacer);
    let cells = row.len() - usize::from(spacer);
    u32::try_from(cells).unwrap_or(u32::MAX)
}

impl Grid {
    /// The text position of `point`; `None` off the grid or when the offset would pass `u32::MAX`.
    pub(crate) fn position_at(&self, point: Point) -> Option<LineOffset> {
        if point.col >= self.size.cols() {
            return None;
        }
        let start = if point.row >= 0 {
            self.live_starts().nth(usize::try_from(point.row).ok()?)?
        } else {
            let back = usize::try_from(point.row.unsigned_abs()).ok()?;
            let index = self.history.len().checked_sub(back)?;
            self.history.row_start(index)?
        };
        Some(LineOffset {
            line: start.line,
            offset: start.offset.checked_add(u32::from(point.col))?,
        })
    }

    /// Where the text at `at` is now; `None` when it was evicted or cleared, or is not written yet. An offset past
    /// the end of its line is on the line's last row, in the last column it can be.
    pub(crate) fn locate(&self, at: LineOffset) -> Option<Point> {
        let last_col = self.size.cols().saturating_sub(1);
        let column = |start: LineOffset| {
            u16::try_from(at.offset.saturating_sub(start.offset))
                .map_or(last_col, |c| c.min(last_col))
        };
        match self.history.find(at) {
            HistoryHit::Gone => None,
            HistoryHit::Row(index) => {
                let start = self.history.row_start(index)?;
                let row = i64::try_from(index).ok()? - i64::try_from(self.history.len()).ok()?;
                Some(Point {
                    row,
                    col: column(start),
                })
            }
            HistoryHit::Later => self.live_starts().zip(0_u16..).zip(&self.rows).find_map(
                |((start, row_index), row)| {
                    let next = start.after(row);
                    let holds = at.line == start.line
                        && at.offset >= start.offset
                        && (!row.wraps() || at.offset < next.offset);
                    holds.then(|| Point {
                        row: i64::from(row_index),
                        col: column(start),
                    })
                },
            ),
        }
    }

    /// Where each live row starts, top first.
    pub(super) fn live_starts(&self) -> impl Iterator<Item = LineOffset> {
        self.rows
            .iter()
            .scan(self.history.live_start(), |start, row| {
                let this = *start;
                *start = this.after(row);
                Some(this)
            })
    }
}

#[cfg(test)]
mod tests {
    use super::super::Cell;
    use super::*;
    use crate::grid::testing::{check_invariants, grid, row};

    fn lo(line: u64, offset: u32) -> LineOffset {
        LineOffset { line, offset }
    }

    fn pt(row: i64, col: u16) -> Point {
        Point { row, col }
    }

    #[test]
    fn live_rows_number_from_the_live_line() {
        let grid = grid(5, 3, 10, &["abcde+", "fg", "h"]);
        assert_eq!(grid.position_at(pt(0, 2)), Some(lo(0, 2)));
        assert_eq!(grid.position_at(pt(1, 1)), Some(lo(0, 6)));
        assert_eq!(grid.position_at(pt(2, 0)), Some(lo(1, 0)));
    }

    #[test]
    fn history_rows_keep_their_numbers() {
        let mut grid = grid(5, 3, 10, &["abcde+", "fg", "h"]);
        grid.scroll_up(0..=2, 2, Cell::BLANK);
        assert_eq!(grid.position_at(pt(-2, 2)), Some(lo(0, 2)));
        assert_eq!(grid.position_at(pt(-1, 1)), Some(lo(0, 6)));
        assert_eq!(grid.position_at(pt(0, 0)), Some(lo(1, 0)));
    }

    #[test]
    fn locate_inverts_position_at() {
        let grid = grid(5, 3, 10, &["ab", "cdefg+", "hi", "中x", "jklm>+", "中"]);
        assert_eq!(grid.history().len(), 3);
        for row in -3..3 {
            for col in 0..5 {
                let point = pt(row, col);
                let cell = if row < 0 {
                    grid.history().get(usize::try_from(3 + row).unwrap())
                } else {
                    grid.rows().get(usize::try_from(row).unwrap())
                }
                .map(|r| r.cells()[usize::from(col)].kind());
                if cell == Some(CellKind::LeadingSpacer) {
                    continue;
                }
                let at = grid.position_at(point).unwrap();
                assert_eq!(grid.locate(at), Some(point), "{point:?}");
            }
        }
        check_invariants(&grid);
    }

    #[test]
    fn a_leading_spacer_cell_names_the_next_row_start() {
        let grid = grid(5, 2, 0, &["abcd>+", "中"]);
        assert_eq!(grid.position_at(pt(0, 4)), Some(lo(0, 4)));
        assert_eq!(grid.position_at(pt(1, 0)), Some(lo(0, 4)));
        assert_eq!(grid.locate(lo(0, 4)), Some(pt(1, 0)));
    }

    #[test]
    fn offsets_in_blank_space_locate_on_the_last_row() {
        let grid = grid(5, 1, 0, &["ab"]);
        assert_eq!(grid.locate(lo(0, 4)), Some(pt(0, 4)));
        assert_eq!(grid.locate(lo(0, 99)), Some(pt(0, 4)));
    }

    #[test]
    fn out_of_range_points_have_no_position() {
        let grid = grid(5, 2, 10, &["a", "b", "c"]);
        assert_eq!(grid.history().len(), 1);
        assert_eq!(grid.position_at(pt(2, 0)), None);
        assert_eq!(grid.position_at(pt(0, 5)), None);
        assert_eq!(grid.position_at(pt(-2, 0)), None);
        assert_eq!(grid.position_at(pt(-1, 0)), Some(lo(0, 0)));
    }

    #[test]
    fn evicted_text_has_no_location() {
        let grid = grid(5, 1, 1, &["a", "b", "c"]);
        assert_eq!(grid.locate(lo(0, 0)), None);
        assert_eq!(grid.locate(lo(1, 0)), Some(pt(-1, 0)));
    }

    #[test]
    fn unwritten_numbers_have_no_location() {
        let grid = grid(5, 2, 0, &["a"]);
        assert_eq!(grid.locate(lo(5, 0)), None);
    }

    #[test]
    fn a_partial_region_scroll_keeps_numbers_below_the_margin() {
        let mut grid = grid(5, 3, 10, &["a", "b", "c"]);
        let at = grid.position_at(pt(2, 0)).unwrap();
        grid.scroll_up(0..=1, 1, Cell::BLANK);
        assert!(grid.history().is_empty());
        assert_eq!(grid.locate(at), Some(pt(2, 0)));
    }

    #[test]
    fn scroll_up_numbers_rows_in_order() {
        let mut grid = grid(5, 3, 10, &["a", "b", "c"]);
        grid.scroll_up(0..=2, 2, Cell::BLANK);
        assert_eq!(grid.history().row_start(0), Some(lo(0, 0)));
        assert_eq!(grid.history().row_start(1), Some(lo(1, 0)));
        assert_eq!(grid.history().live_start(), lo(2, 0));
    }

    #[test]
    fn locate_deep_in_a_long_line() {
        let mut grid = grid(10, 2, 10_000, &[]);
        for i in 0..5_000 {
            let mut row = row(10, "xxxxxxxxxx");
            row.set_wraps(i != 4_999);
            grid.history.push(row);
        }
        assert_eq!(grid.locate(lo(0, 45_678)), Some(pt(-433, 8)));
        assert_eq!(grid.position_at(pt(-433, 8)), Some(lo(0, 45_678)));
    }

    #[test]
    fn offsets_past_u32_max_have_no_position() {
        let mut grid = grid(5, 1, 0, &["abcde"]);
        grid.history.set_live_for_test(lo(0, u32::MAX - 3));
        assert_eq!(grid.position_at(pt(0, 3)), Some(lo(0, u32::MAX)));
        assert_eq!(grid.position_at(pt(0, 4)), None);
    }

    #[test]
    fn position_parts_round_trip() {
        let position = Position::new(ScreenKind::Alternate, 7, 3);
        assert_eq!(position.screen(), ScreenKind::Alternate);
        assert_eq!(position.line(), 7);
        assert_eq!(position.offset(), 3);
        assert_eq!(position.at(), LineOffset { line: 7, offset: 3 });
        let low = Position::new(ScreenKind::Primary, 1, 9);
        let high = Position::new(ScreenKind::Primary, 2, 0);
        let other = Position::new(ScreenKind::Alternate, 0, 0);
        assert!(low < high && high < other);
        assert!(size_of::<Position>() <= 16);
    }
}
