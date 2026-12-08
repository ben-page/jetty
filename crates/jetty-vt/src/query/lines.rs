//! A grid's rows numbered from the oldest history row, their logical lines and the text cells of a range.

use std::ops::RangeInclusive;

use crate::grid::{CellKind, Grid, Point, Row};

/// The cells of `row` that are text: all of them when the row wraps, else up to the last non-blank cell.
#[cfg_attr(not(test), expect(dead_code, reason = "used by plan 06 Task 2"))]
#[must_use]
pub(super) fn occupied_len(row: &Row) -> usize {
    if row.wraps() {
        return row.len();
    }
    (0..row.len())
        .rev()
        .find(|&col| !is_blank(row, col))
        .map_or(0, |col| col + 1)
}

/// Whether the cell at `col` is a space that carries no zero-width mark.
#[must_use]
fn is_blank(row: &Row, col: usize) -> bool {
    row.cells().get(col).is_none_or(|cell| {
        cell.ch() == ' '
            && matches!(cell.kind(), CellKind::Narrow | CellKind::LeadingSpacer)
            && row.zero_width(col).is_empty()
    })
}

/// The column of the cell holding the character that `col` belongs to: a spacer's wide character.
#[cfg_attr(not(test), expect(dead_code, reason = "used by plan 06 Task 2"))]
#[must_use]
pub(super) fn head(row: &Row, col: usize) -> usize {
    match row.cells().get(col).map(|cell| cell.kind()) {
        Some(CellKind::Spacer) if col > 0 => col - 1,
        _ => col,
    }
}

fn to_i64(n: usize) -> i64 {
    i64::try_from(n).unwrap_or(i64::MAX)
}

/// One grid's rows, history first, numbered as [`Point`] rows: the oldest history row is [`top`](Self::top), the
/// first live row is 0.
#[derive(Clone, Copy, Debug)]
#[cfg_attr(not(test), expect(dead_code, reason = "used by plan 06 Task 2"))]
pub(super) struct Lines<'a> {
    grid: &'a Grid,
}

#[cfg_attr(not(test), expect(dead_code, reason = "used by plan 06 Task 2"))]
impl<'a> Lines<'a> {
    pub(super) fn new(grid: &'a Grid) -> Self {
        Self { grid }
    }

    /// The oldest row: 0 when there is no history.
    pub(super) fn top(self) -> i64 {
        -to_i64(self.grid.history().len())
    }

    /// The last live row.
    pub(super) fn bottom(self) -> i64 {
        to_i64(self.grid.rows().len()) - 1
    }

    pub(super) fn cols(self) -> u16 {
        self.grid.size().cols()
    }

    /// The row numbered `row`; `None` outside [`top`](Self::top)..=[`bottom`](Self::bottom).
    pub(super) fn row(self, row: i64) -> Option<&'a Row> {
        if row < 0 {
            let back = usize::try_from(row.unsigned_abs()).ok()?;
            let index = self.grid.history().len().checked_sub(back)?;
            self.grid.history().get(index)
        } else {
            self.grid.rows().get(usize::try_from(row).ok()?)
        }
    }

    /// The rows of the logical line holding `row`: the rows joined to it by soft wraps, clamped to the grid.
    pub(super) fn logical(self, row: i64) -> RangeInclusive<i64> {
        let (top, bottom) = (self.top(), self.bottom());
        let row = row.clamp(top, bottom);
        let wraps = |row: i64| self.row(row).is_some_and(Row::wraps);
        let mut start = row;
        while start > top && wraps(start - 1) {
            start -= 1;
        }
        let mut end = row;
        while end < bottom && wraps(end) {
            end += 1;
        }
        start..=end
    }

    /// The text cells from `from` to `to`, both included, row by row. A `from` on a spacer starts at its wide
    /// character.
    pub(super) fn text_cells(self, from: Point, to: Point) -> TextCells<'a> {
        let front = self.edge(from.row, |row, _| head(row, usize::from(from.col)));
        let back = self.edge(to.row, |_, occupied| {
            (usize::from(to.col) + 1).min(occupied)
        });
        TextCells {
            lines: self,
            front,
            back,
        }
    }

    /// An iteration edge on `row`; `col` picks its column from the row and the row's occupied length.
    fn edge(self, row: i64, col: impl FnOnce(&Row, usize) -> usize) -> Edge {
        let Some(found) = self.row(row) else {
            return Edge {
                row,
                col: 0,
                occupied: 0,
            };
        };
        let occupied = occupied_len(found);
        Edge {
            row,
            col: col(found, occupied),
            occupied,
        }
    }
}

/// A character of text with the cell that holds it.
#[derive(Clone, Copy, Debug)]
#[cfg_attr(not(test), expect(dead_code, reason = "used by plan 06 Task 2"))]
pub(super) struct TextCell<'a> {
    /// The cell holding the character.
    pub(super) point: Point,
    /// The last column the character covers: a wide character's spacer.
    pub(super) last: u16,
    pub(super) ch: char,
    /// The zero-width characters attached to the cell.
    pub(super) marks: &'a str,
}

/// One end of a [`TextCells`] walk: a row, a column and the row's occupied length.
#[derive(Clone, Copy, Debug)]
#[cfg_attr(not(test), expect(dead_code, reason = "used by plan 06 Task 2"))]
struct Edge {
    row: i64,
    /// The next column to read at the front; one past the next column to read at the back.
    col: usize,
    occupied: usize,
}

/// The text cells of a range: every cell below its row's occupied length that is not a spacer.
#[derive(Clone, Debug)]
#[cfg_attr(not(test), expect(dead_code, reason = "used by plan 06 Task 2"))]
pub(super) struct TextCells<'a> {
    lines: Lines<'a>,
    front: Edge,
    back: Edge,
}

#[cfg_attr(not(test), expect(dead_code, reason = "used by plan 06 Task 2"))]
impl<'a> TextCells<'a> {
    fn cell(&self, row: i64, col: usize) -> Option<TextCell<'a>> {
        let found = self.lines.row(row)?;
        let cell = *found.cells().get(col)?;
        let col16 = u16::try_from(col).ok()?;
        let last = match cell.kind() {
            CellKind::Wide => col16 + 1,
            CellKind::Narrow => col16,
            CellKind::Spacer | CellKind::LeadingSpacer => return None,
        };
        Some(TextCell {
            point: Point { row, col: col16 },
            last,
            ch: cell.ch(),
            marks: found.zero_width(col),
        })
    }

    fn exhausted(&self) -> bool {
        (self.front.row, self.front.col) >= (self.back.row, self.back.col)
    }
}

impl<'a> Iterator for TextCells<'a> {
    type Item = TextCell<'a>;

    fn next(&mut self) -> Option<TextCell<'a>> {
        loop {
            if self.exhausted() {
                return None;
            }
            let limit = if self.front.row == self.back.row {
                self.back.col
            } else {
                self.front.occupied
            };
            if self.front.col >= limit {
                let row = self.front.row + 1;
                self.front = self.lines.edge(row, |_, _| 0);
                continue;
            }
            let col = self.front.col;
            self.front.col += 1;
            if let Some(cell) = self.cell(self.front.row, col) {
                return Some(cell);
            }
        }
    }
}

impl DoubleEndedIterator for TextCells<'_> {
    fn next_back(&mut self) -> Option<Self::Item> {
        loop {
            if self.exhausted() {
                return None;
            }
            let floor = if self.front.row == self.back.row {
                self.front.col
            } else {
                0
            };
            if self.back.col <= floor {
                let row = self.back.row - 1;
                self.back = self.lines.edge(row, |_, occupied| occupied);
                continue;
            }
            self.back.col -= 1;
            if let Some(cell) = self.cell(self.back.row, self.back.col) {
                return Some(cell);
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Size;
    use crate::grid::{Cell, CellKind, StyleId};
    use crate::width::{Width, width};

    /// A grid of `rows.len()` rows of `cols` columns holding `rows`; the rows in `wraps` soft-wrap, and the first
    /// `history` rows are scrolled into history. `«` writes a leading spacer, U+0301 attaches to the cell before.
    fn grid(cols: u16, rows: &[&str], wraps: &[usize], history: u16) -> Grid {
        let size = Size::new(cols, u16::try_from(rows.len()).unwrap());
        let mut grid = Grid::new(size, 100);
        for (index, text) in rows.iter().enumerate() {
            let row = grid.row_mut(u16::try_from(index).unwrap());
            let mut col = 0;
            for ch in text.chars() {
                match (ch, width(ch)) {
                    ('\u{301}', _) => {
                        assert!(row.push_zero_width(col - 1, ch));
                    }
                    ('«', _) => {
                        row.put(col, Cell::BLANK.with_kind(CellKind::LeadingSpacer));
                        col += 1;
                    }
                    (_, Some(Width::Wide)) => {
                        row.put(
                            col,
                            Cell::new(ch, StyleId::DEFAULT).with_kind(CellKind::Wide),
                        );
                        row.put(col + 1, Cell::BLANK.with_kind(CellKind::Spacer));
                        col += 2;
                    }
                    _ => {
                        row.put(col, Cell::new(ch, StyleId::DEFAULT));
                        col += 1;
                    }
                }
            }
            row.set_wraps(wraps.contains(&index));
        }
        let last = u16::try_from(rows.len() - 1).unwrap();
        grid.scroll_up(0..=last, history, Cell::BLANK);
        grid
    }

    fn pt(row: i64, col: u16) -> Point {
        Point { row, col }
    }

    fn cell(row: i64, col: u16, last: u16, ch: char, marks: &str) -> (Point, u16, char, String) {
        (pt(row, col), last, ch, marks.to_owned())
    }

    fn collect<'a>(cells: impl Iterator<Item = TextCell<'a>>) -> Vec<(Point, u16, char, String)> {
        cells
            .map(|c| (c.point, c.last, c.ch, c.marks.to_owned()))
            .collect()
    }

    #[test]
    fn occupied_len_trims_blanks_unless_the_row_wraps() {
        let mut g = grid(4, &["ab  ", "ab  ", "    ", " x  ", "a   "], &[1], 0);
        g.row_mut(4).push_zero_width(3, '\u{301}');
        let len = |row: usize| occupied_len(&g.rows()[row]);
        assert_eq!([len(0), len(1), len(2), len(3), len(4)], [2, 4, 0, 2, 4]);
    }

    #[test]
    fn head_maps_a_spacer_to_its_wide_char() {
        let g = grid(5, &["a中b"], &[], 0);
        let row = &g.rows()[0];
        assert_eq!([0, 1, 2, 3].map(|col| head(row, col)), [0, 1, 1, 3]);
    }

    #[test]
    fn rows_are_numbered_from_history() {
        let g = grid(4, &["h1", "h2", "g1", "g2"], &[], 2);
        let lines = Lines::new(&g);
        assert_eq!((lines.top(), lines.bottom(), lines.cols()), (-2, 3, 4));
        let text = |row| lines.row(row).map(Row::text);
        assert_eq!(text(-2).as_deref(), Some("h1"));
        assert_eq!(text(-1).as_deref(), Some("h2"));
        assert_eq!(text(0).as_deref(), Some("g1"));
        assert!(lines.row(-3).is_none() && lines.row(4).is_none());
    }

    #[test]
    fn logical_joins_rows_by_soft_wrap() {
        let g = grid(5, &["abcde", "fghij", "k", "l"], &[0, 1], 0);
        let lines = Lines::new(&g);
        let found = [0, 1, 2, 3].map(|row| lines.logical(row));
        assert_eq!(found, [0..=2, 0..=2, 0..=2, 3..=3]);
    }

    #[test]
    fn logical_crosses_into_history() {
        let g = grid(5, &["abcde", "f", "x"], &[0], 1);
        let lines = Lines::new(&g);
        assert_eq!(lines.logical(0), -1..=0);
        assert_eq!(lines.logical(-1), -1..=0);
    }

    #[test]
    fn text_cells_skip_spacers_and_keep_marks() {
        let g = grid(4, &["a\u{301}中«", "b"], &[0], 0);
        let lines = Lines::new(&g);
        let expected = vec![
            cell(0, 0, 0, 'a', "\u{301}"),
            cell(0, 1, 2, '中', ""),
            cell(1, 0, 0, 'b', ""),
        ];
        assert_eq!(collect(lines.text_cells(pt(0, 0), pt(1, 3))), expected);
        let mut reversed = collect(lines.text_cells(pt(0, 0), pt(1, 3)).rev());
        reversed.reverse();
        assert_eq!(reversed, expected);
        assert_eq!(
            collect(lines.text_cells(pt(0, 2), pt(0, 3))),
            vec![cell(0, 1, 2, '中', "")]
        );
    }

    #[test]
    fn text_cells_stop_at_the_occupied_length() {
        let g = grid(5, &["ab   "], &[], 0);
        let lines = Lines::new(&g);
        let chars = |from, to| -> String { lines.text_cells(from, to).map(|c| c.ch).collect() };
        assert_eq!(chars(pt(0, 0), pt(0, 4)), "ab");
        assert_eq!(chars(pt(0, 1), pt(0, 3)), "b");
    }
}
