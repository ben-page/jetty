//! Extracting text between two positions.

use std::ops::RangeInclusive;

use super::lines::{Lines, TextCell, occupied_len};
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
    /// The row budget ran out; call again with these endpoints, the same shape and a new budget.
    ///
    /// The endpoints are ordered (the earlier of a stream, the upper of a block, comes first), so resuming never
    /// depends on which way the original call was given.
    More {
        /// Where the next call starts.
        from: Position,
        /// Where the next call ends.
        to: Position,
    },
}

/// Appends the text from `from` to `to` to `out`, visiting at most `budget` rows (0 behaves as 1).
///
/// A stream reads from the earlier endpoint to the later; a block reads the rows and columns the endpoints span.
/// The endpoints may be given in either order. To continue after [`TextProgress::More`], call again with the
/// endpoints it carries and the same shape.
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
    let (first, last) = ordered(from, to, shape);
    let screen = screens.active();
    let writer = Writer {
        lines: Lines::new(&screen.grid),
        screen,
    };
    let budget = budget.max(1);
    let resume = match shape {
        TextShape::Stream => writer.stream(first, last, budget, out),
        TextShape::Block => writer.block(first, last, budget, out),
    };
    match resume {
        Some(point) => Ok(TextProgress::More {
            from: to_position(screens, point)?,
            to: to_position(screens, last)?,
        }),
        None => Ok(TextProgress::Done),
    }
}

/// Orders the endpoints: a stream by (row, column), a block by row, keeping each endpoint's own column.
fn ordered(from: Point, to: Point, shape: TextShape) -> (Point, Point) {
    let reversed = match shape {
        TextShape::Stream => (to.row, to.col) < (from.row, from.col),
        TextShape::Block => to.row < from.row,
    };
    if reversed { (to, from) } else { (from, to) }
}

/// Writes rows of one screen as text.
struct Writer<'a> {
    lines: Lines<'a>,
    screen: &'a Screen,
}

impl Writer<'_> {
    /// Writes the rows from `first` to `last` (already ordered), joining soft wraps; returns where to resume if the
    /// budget ran out.
    fn stream(&self, first: Point, last: Point, budget: usize, out: &mut String) -> Option<Point> {
        let last_col = self.lines.cols().saturating_sub(1);
        for (written, row) in (first.row..=last.row).enumerate() {
            if written == budget {
                return Some(Point { row, col: 0 });
            }
            let start = if row == first.row { first.col } else { 0 };
            let end = if row == last.row { last.col } else { last_col };
            self.segment(out, row, start..=end, TextShape::Stream);
            if row != last.row && !self.lines.row(row).is_some_and(Row::wraps) {
                out.push('\n');
            }
        }
        None
    }

    /// Writes the rectangle spanned by `first` and `last` (`first` the upper), one line per row; returns where to
    /// resume if the budget ran out.
    fn block(&self, first: Point, last: Point, budget: usize, out: &mut String) -> Option<Point> {
        let cols = first.col.min(last.col)..=first.col.max(last.col);
        for (written, row) in (first.row..=last.row).enumerate() {
            if written == budget {
                return Some(Point {
                    row,
                    col: first.col,
                });
            }
            self.segment(out, row, cols.clone(), TextShape::Block);
            if row != last.row {
                out.push('\n');
            }
        }
        None
    }

    /// Appends the text of `row` in `cols`. A stream segment keeps every cell it covers and drops only the blank
    /// tail past the row's text (`occupied_len`, so a wrapping row has none); a block segment drops trailing
    /// blanks unless it ends at the last column of a row that soft-wraps. A tab the segment cuts is dropped.
    fn segment(&self, out: &mut String, row: i64, cols: RangeInclusive<u16>, shape: TextShape) {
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
                if end <= usize::from(*cols.end()) + 1 {
                    out.push('\t');
                }
                skip_until = end;
            } else {
                out.push(cell.ch);
                out.push_str(cell.marks);
            }
        }
        let last_col = self.lines.cols().saturating_sub(1);
        let trim = match shape {
            TextShape::Stream => usize::from(*cols.end()) >= occupied_len(found),
            TextShape::Block => !(found.wraps() && *cols.end() >= last_col),
        };
        if trim {
            let kept = out[start..].trim_end_matches([' ', '\t']).len();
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
        let last = self.lines.cols().saturating_sub(1);
        let stop = usize::from(self.screen.tabs.next(cell.point.col, last));
        let end = stop.min(occupied_len(row));
        (col + 1..end)
            .all(|next| row.is_blank_at(next))
            .then_some(end.max(col + 1))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Config, Size};
    use crate::grid::{Cell, ScreenKind, StyleId};

    /// The bit is set by hand here; `tests/text.rs` covers it set by HT.
    #[test]
    fn a_tab_start_cell_with_blanks_to_the_stop_is_a_tab() {
        let mut screens = Screens::new(&Config::new(Size::new(20, 1)));
        let grid = &mut screens.get_mut(ScreenKind::Primary).grid;
        let row = grid.row_mut(0);
        for (col, ch) in [(0, 'a'), (8, 'b')] {
            row.cells_mut()[col] = Cell::new(ch, StyleId::DEFAULT);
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
        row.cells_mut()[4] = Cell::new('X', StyleId::DEFAULT);
        assert_eq!(all(&screens), "a   X   b");
    }
}
