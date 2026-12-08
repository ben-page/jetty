//! Extracting text between two positions.

use std::ops::RangeInclusive;

use super::lines::{Lines, TextCell, is_blank, occupied_len};
use super::{QueryError, active_point, to_position};
use crate::grid::{Point, Position, Row};
use crate::state::{Screen, Screens};

/// How extracted text is laid out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextShape {
    /// Everything from the start to the end, as a stream of lines.
    Stream,
    /// The rectangle with the two positions as corners.
    Block,
}

/// How far an extraction got.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextProgress {
    /// The whole range was extracted.
    Done,
    /// The row budget ran out; call again from this position.
    More(Position),
}

/// Appends the text from `from` to `to` to `out`, visiting at most `budget` rows (0 behaves as 1).
///
/// A stream reads from the earlier endpoint to the later; a block reads the rows and columns the endpoints span.
/// To continue after [`TextProgress::More`], call again with the position it carries as `from` and the same `to`
/// and shape, with `from` the earlier endpoint of a stream or the upper endpoint of a block.
pub(crate) fn text(
    screens: &Screens,
    from: Position,
    to: Position,
    shape: TextShape,
    budget: usize,
    out: &mut String,
) -> Result<TextProgress, QueryError> {
    let from = active_point(screens, from)?;
    let to = active_point(screens, to)?;
    let screen = screens.active();
    let writer = Writer {
        lines: Lines::new(&screen.grid),
        screen,
    };
    let budget = budget.max(1);
    let resume = match shape {
        TextShape::Stream => writer.stream(from, to, budget, out),
        TextShape::Block => writer.block(from, to, budget, out),
    };
    match resume {
        Some(point) => to_position(screens, point).map(TextProgress::More),
        None => Ok(TextProgress::Done),
    }
}

/// Writes rows of one screen as text.
struct Writer<'a> {
    lines: Lines<'a>,
    screen: &'a Screen,
}

impl Writer<'_> {
    /// Writes the rows from `from` to `to`, joining soft wraps; returns where to resume if the budget ran out.
    fn stream(&self, from: Point, to: Point, budget: usize, out: &mut String) -> Option<Point> {
        let (first, last) = if (to.row, to.col) < (from.row, from.col) {
            (to, from)
        } else {
            (from, to)
        };
        let last_col = self.lines.cols().saturating_sub(1);
        for (written, row) in (first.row..=last.row).enumerate() {
            if written == budget {
                return Some(Point { row, col: 0 });
            }
            let start = if row == first.row { first.col } else { 0 };
            let end = if row == last.row { last.col } else { last_col };
            self.segment(out, row, start..=end);
            if row != last.row && !self.lines.row(row).is_some_and(Row::wraps) {
                out.push('\n');
            }
        }
        None
    }

    /// Writes the rectangle spanned by `from` and `to`, one line per row; returns where to resume if the budget
    /// ran out.
    fn block(&self, from: Point, to: Point, budget: usize, out: &mut String) -> Option<Point> {
        let cols = from.col.min(to.col)..=from.col.max(to.col);
        let (first, last) = (from.row.min(to.row), from.row.max(to.row));
        for (written, row) in (first..=last).enumerate() {
            if written == budget {
                return Some(Point { row, col: from.col });
            }
            self.segment(out, row, cols.clone());
            if row != last {
                out.push('\n');
            }
        }
        None
    }

    /// Appends the text of `row` in `cols`, dropping trailing blanks unless the segment ends at the last column
    /// of a row that soft-wraps.
    fn segment(&self, out: &mut String, row: i64, cols: RangeInclusive<u16>) {
        let Some(found) = self.lines.row(row) else {
            return;
        };
        let start = out.len();
        let mut skip_until = 0;
        let range = self.lines.text_cells(
            Point {
                row,
                col: *cols.start(),
            },
            Point {
                row,
                col: *cols.end(),
            },
        );
        for cell in range {
            if usize::from(cell.point.col) < skip_until {
                continue;
            }
            if let Some(end) = self.tab_end(found, &cell) {
                out.push('\t');
                skip_until = end;
            } else {
                out.push(cell.ch);
                out.push_str(cell.marks);
            }
        }
        let wraps_through = found.wraps() && *cols.end() >= self.lines.cols().saturating_sub(1);
        if !wraps_through {
            let kept = out[start..].trim_end_matches(' ').len();
            out.truncate(start + kept);
        }
    }

    /// When `cell` is where a tab began and the blanks after it reach the next tab stop (or the end of the row's
    /// text), the column the tab ends at.
    fn tab_end(&self, row: &Row, cell: &TextCell<'_>) -> Option<usize> {
        let col = usize::from(cell.point.col);
        let started = row.cells().get(col).is_some_and(|c| c.is_tab_start());
        if !started || cell.ch != ' ' || !cell.marks.is_empty() {
            return None;
        }
        let stop = usize::from(self.screen.tabs.next(cell.point.col, self.lines.cols()));
        let end = stop.min(occupied_len(row));
        (col + 1..end)
            .all(|next| is_blank(row, next))
            .then_some(end.max(col + 1))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Config, Size};
    use crate::grid::ScreenKind;

    /// 01's grid keeps the tab-start bit, but nothing writes it yet (plan 02 R2 follow-up), so the test sets it.
    #[test]
    fn a_tab_start_cell_with_blanks_to_the_stop_is_a_tab() {
        let mut screens = Screens::new(&Config::new(Size::new(20, 1)));
        let grid = &mut screens.get_mut(ScreenKind::Primary).grid;
        let row = grid.row_mut(0);
        for (col, ch) in [(0, 'a'), (8, 'b')] {
            row.cells_mut()[col] = crate::grid::Cell::new(ch, crate::grid::StyleId::DEFAULT);
        }
        let start = row.cells()[1].with_tab_start(true);
        row.cells_mut()[1] = start;
        let all = |screens: &Screens| {
            let at = |col| screens.position_at(Point { row: 0, col }).unwrap();
            let mut out = String::new();
            text(screens, at(0), at(19), TextShape::Stream, 64, &mut out).unwrap();
            out
        };
        assert_eq!(all(&screens), "a\tb");

        let row = screens.get_mut(ScreenKind::Primary).grid.row_mut(0);
        row.cells_mut()[4] = crate::grid::Cell::new('X', crate::grid::StyleId::DEFAULT);
        assert_eq!(all(&screens), "a   X   b");
    }
}
