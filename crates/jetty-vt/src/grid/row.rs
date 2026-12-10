//! `Row`: a line of cells plus the metadata that belongs to the line.

use std::ops::Range;

use super::{Cell, CellKind, StyleId};

/// The most zero-width characters one cell keeps; further marks are dropped.
pub(crate) const MAX_ZERO_WIDTH_PER_CELL: usize = 32;

flags! {
    /// The kinds of shell mark that start on a row.
    pub struct MarkKinds(u8) {
        /// A prompt starts here.
        PROMPT = 1,
        /// The command input starts here.
        INPUT = 2,
        /// The command output starts here.
        OUTPUT = 4,
        /// A command ended here.
        COMMAND_END = 8,
    }
}

/// Rarely used row data, allocated only while some exists.
#[derive(Debug, Default)]
struct Extras {
    exit_status: Option<i32>,
    /// Zero-width characters per column, in column order.
    zero_width: Vec<(usize, String)>,
}

impl Extras {
    fn is_empty(&self) -> bool {
        self.exit_status.is_none() && self.zero_width.is_empty()
    }
}

/// One line of the screen or of history.
#[derive(Debug)]
pub struct Row {
    cells: Vec<Cell>,
    wraps: bool,
    marks: MarkKinds,
    extras: Option<Box<Extras>>,
}

/// A cell as stored after a write: no row-owned flags carried over.
fn plain(cell: Cell) -> Cell {
    cell.with_extras(false).with_tab_start(false)
}

impl Row {
    /// A row of `cols` copies of `blank`.
    pub(crate) fn new(cols: usize, blank: Cell) -> Self {
        Self {
            cells: vec![plain(blank); cols],
            wraps: false,
            marks: MarkKinds::empty(),
            extras: None,
        }
    }

    /// The row's cells.
    #[must_use]
    pub fn cells(&self) -> &[Cell] {
        &self.cells
    }

    /// The number of cells.
    #[must_use]
    pub fn len(&self) -> usize {
        self.cells.len()
    }

    /// Whether the row has no cells.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.cells.is_empty()
    }

    /// Whether the row's text continues on the next row (a soft wrap).
    #[must_use]
    pub fn wraps(&self) -> bool {
        self.wraps
    }

    /// The shell marks that start on this row.
    ///
    /// No product code calls this yet; prompt navigation (#62) and command blocks (#115) will.
    #[must_use]
    pub fn marks(&self) -> MarkKinds {
        self.marks
    }

    /// The exit status of a `COMMAND_END` mark on this row.
    ///
    /// No product code calls this yet; command blocks (#115) will show it, and failed-only filtering needs it.
    #[must_use]
    pub fn exit_status(&self) -> Option<i32> {
        self.extras.as_ref().and_then(|extras| extras.exit_status)
    }

    /// The zero-width characters attached to the cell at `col`; empty if none.
    #[must_use]
    pub fn zero_width(&self, col: usize) -> &str {
        self.extras
            .as_ref()
            .and_then(|extras| extras.zero_width.iter().find(|(c, _)| *c == col))
            .map_or("", |(_, marks)| marks.as_str())
    }

    /// The row's text for tests: spacers and zero-width marks skipped, trailing spaces trimmed.
    #[cfg(test)]
    pub(crate) fn text(&self) -> String {
        let text: String = self
            .cells
            .iter()
            .filter(|cell| !cell.is_spacer())
            .map(|cell| cell.ch())
            .collect();
        text.trim_end().to_owned()
    }

    #[cfg(test)]
    pub(crate) fn cells_mut(&mut self) -> &mut [Cell] {
        &mut self.cells
    }

    /// Whether the cell at `col` is a space without zero-width marks; a column past the row counts as blank.
    #[must_use]
    pub(crate) fn is_blank_at(&self, col: usize) -> bool {
        self.cells.get(col).is_none_or(|cell| {
            cell.ch() == ' '
                && matches!(cell.kind(), CellKind::Narrow | CellKind::LeadingSpacer)
                && self.zero_width(col).is_empty()
        })
    }

    /// Sets the tab-start bit of the cell at `col`; a write to the cell clears it. A column past the row is ignored.
    pub(crate) fn set_tab_start(&mut self, col: usize) {
        if let Some(cell) = self.cells.get_mut(col) {
            *cell = cell.with_tab_start(true);
        }
    }

    pub(crate) fn set_wraps(&mut self, on: bool) {
        self.wraps = on;
    }

    /// Ends the row's line at its last column: clears the soft-wrap flag, and a leading spacer there, which only a
    /// wrapping row holds, becomes a blank in its style.
    pub(crate) fn end_line(&mut self) {
        self.wraps = false;
        self.blank_leading_spacer();
    }

    /// Turns a leading spacer in the last column into a blank in its style: a spacer belongs only there, on a row
    /// whose line goes on, so it must not be moved or kept on a row that ends its line.
    fn blank_leading_spacer(&mut self) {
        if let Some(last) = self
            .cells
            .last_mut()
            .filter(|cell| cell.kind() == CellKind::LeadingSpacer)
        {
            *last = Cell::new(' ', last.style());
        }
    }

    pub(crate) fn set_marks(&mut self, marks: MarkKinds) {
        self.marks = marks;
    }

    pub(crate) fn set_exit_status(&mut self, status: Option<i32>) {
        if status.is_some() {
            self.extras.get_or_insert_with(Box::default).exit_status = status;
        } else if let Some(extras) = &mut self.extras {
            extras.exit_status = None;
        }
        self.prune_extras();
    }

    /// Attaches `c` to the cell at `col`. Returns false when the cell is out of range or already at
    /// [`MAX_ZERO_WIDTH_PER_CELL`].
    pub(crate) fn push_zero_width(&mut self, col: usize, c: char) -> bool {
        let Some(cell) = self.cells.get_mut(col) else {
            return false;
        };
        let extras = self.extras.get_or_insert_with(Box::default);
        let at = match extras.zero_width.binary_search_by_key(&col, |(c, _)| *c) {
            Ok(at) => at,
            Err(at) => {
                extras.zero_width.insert(at, (col, String::new()));
                at
            }
        };
        let marks = &mut extras.zero_width[at].1;
        if marks.chars().count() >= MAX_ZERO_WIDTH_PER_CELL {
            return false;
        }
        marks.push(c);
        *cell = cell.with_extras(true);
        true
    }

    /// Removes the zero-width characters of the cells in `cols`.
    pub(crate) fn clear_zero_width(&mut self, cols: Range<usize>) {
        let Some(extras) = &mut self.extras else {
            return;
        };
        extras.zero_width.retain(|(col, _)| !cols.contains(col));
        let end = cols.end.min(self.cells.len());
        for cell in &mut self.cells[cols.start.min(end)..end] {
            *cell = cell.with_extras(false);
        }
        self.prune_extras();
    }

    /// Writes `cell` over `cols` (clamped to the row) and drops their zero-width characters.
    pub(crate) fn fill(&mut self, cols: Range<usize>, cell: Cell) {
        let end = cols.end.min(self.cells.len());
        let cols = cols.start.min(end)..end;
        self.clear_zero_width(cols.clone());
        self.cells[cols].fill(plain(cell));
    }

    /// Writes `cell` at `col`, dropping its zero-width characters. A column past the row is ignored.
    pub(crate) fn put(&mut self, col: usize, cell: Cell) {
        self.fill(col..col + 1, cell);
    }

    /// Writes the printable ASCII bytes of `run` as plain cells in `style` from `col`, dropping the zero-width
    /// characters they replace. Bytes past the end of the row are ignored.
    pub(crate) fn write_ascii(&mut self, col: usize, run: &[u8], style: StyleId) {
        self.clear_zero_width(col..col + run.len());
        let cells = self.cells.get_mut(col..).unwrap_or_default();
        for (cell, &byte) in cells.iter_mut().zip(run) {
            *cell = Cell::new(char::from(byte), style);
        }
    }

    /// Inserts `n` copies of `blank` at `col`; the cells to its right move right with their zero-width
    /// characters, and the ones pushed off the end are dropped.
    pub(crate) fn insert_cells(&mut self, col: usize, n: usize, blank: Cell) {
        let len = self.cells.len();
        if col >= len {
            return;
        }
        let shift = n.min(len - col);
        self.cells[col..].rotate_right(shift);
        self.cells[col..col + shift].fill(plain(blank));
        self.remap_zero_width(|c| {
            if c < col {
                Some(c)
            } else {
                c.checked_add(n).filter(|&moved| moved < len)
            }
        });
    }

    /// Removes `n` cells at `col`; the cells to its right move left with their zero-width characters and
    /// `blank` fills the end. A leading spacer in the last column becomes a blank before it moves.
    pub(crate) fn delete_cells(&mut self, col: usize, n: usize, blank: Cell) {
        let len = self.cells.len();
        if col >= len {
            return;
        }
        self.blank_leading_spacer();
        let shift = n.min(len - col);
        self.cells[col..].rotate_left(shift);
        self.cells[len - shift..].fill(plain(blank));
        self.remap_zero_width(|c| {
            if c < col {
                Some(c)
            } else {
                c.checked_sub(n).filter(|&moved| moved >= col)
            }
        });
    }

    /// Makes the row `cols` blank cells with no metadata, reusing the cell buffer.
    pub(crate) fn reset(&mut self, cols: usize, blank: Cell) {
        self.cells.clear();
        self.cells.resize(cols, plain(blank));
        self.wraps = false;
        self.marks = MarkKinds::empty();
        self.extras = None;
    }

    /// Truncates the row to `cols` cells, or extends it with `blank`.
    pub(crate) fn resize(&mut self, cols: usize, blank: Cell) {
        if cols < self.cells.len() {
            self.clear_zero_width(cols..self.cells.len());
        }
        self.cells.resize(cols, plain(blank));
    }

    /// Moves every zero-width entry to the column `map` returns, dropping those it maps to `None`. `map` must
    /// preserve order.
    fn remap_zero_width(&mut self, map: impl Fn(usize) -> Option<usize>) {
        let Some(extras) = &mut self.extras else {
            return;
        };
        extras.zero_width.retain_mut(|(col, _)| match map(*col) {
            Some(moved) => {
                *col = moved;
                true
            }
            None => false,
        });
        self.prune_extras();
    }

    fn prune_extras(&mut self) {
        if self.extras.as_ref().is_some_and(|extras| extras.is_empty()) {
            self.extras = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grid::StyleId;

    fn row_of(text: &str) -> Row {
        let mut row = Row::new(text.chars().count(), Cell::BLANK);
        for (cell, ch) in row.cells_mut().iter_mut().zip(text.chars()) {
            *cell = Cell::new(ch, StyleId::DEFAULT);
        }
        row
    }

    fn text(row: &Row) -> String {
        row.cells().iter().map(|cell| cell.ch()).collect()
    }

    #[test]
    fn new_row_is_blank() {
        let row = Row::new(4, Cell::BLANK);
        assert_eq!(row.len(), 4);
        assert!(row.cells().iter().all(|cell| *cell == Cell::BLANK));
        assert!(!row.wraps());
        assert!(row.marks().is_empty());
        assert_eq!(row.zero_width(0), "");
    }

    #[test]
    fn reset_reuses_the_buffer_and_clears_metadata() {
        let mut row = row_of("abcd");
        row.set_wraps(true);
        row.set_marks(MarkKinds::PROMPT);
        row.set_exit_status(Some(2));
        assert!(row.push_zero_width(1, '\u{301}'));
        let before = row.cells().as_ptr();
        row.reset(4, Cell::BLANK);
        assert_eq!(row.cells().as_ptr(), before);
        assert!(!row.wraps());
        assert!(row.marks().is_empty());
        assert_eq!(row.exit_status(), None);
        assert_eq!(row.zero_width(1), "");
        assert_eq!(text(&row), "    ");
    }

    #[test]
    fn zero_width_marks_attach_and_cap() {
        let mut row = row_of("a   ");
        for _ in 0..MAX_ZERO_WIDTH_PER_CELL {
            assert!(row.push_zero_width(0, '\u{301}'));
        }
        assert!(!row.push_zero_width(0, '\u{301}'));
        assert!(!row.push_zero_width(9, '\u{301}'));
        assert!(row.cells()[0].has_extras());
        assert_eq!(row.zero_width(0).chars().count(), MAX_ZERO_WIDTH_PER_CELL);
    }

    #[test]
    fn clear_zero_width_clears_the_range_and_the_bit() {
        let mut row = row_of("abc");
        row.push_zero_width(0, '\u{301}');
        row.push_zero_width(2, '\u{302}');
        row.clear_zero_width(0..2);
        assert_eq!(row.zero_width(0), "");
        assert!(!row.cells()[0].has_extras());
        assert_eq!(row.zero_width(2), "\u{302}");
        assert!(row.cells()[2].has_extras());
    }

    #[test]
    fn write_ascii_and_put_drop_the_marks_they_overwrite() {
        let mut row = row_of("abcd");
        for col in 0..4 {
            row.push_zero_width(col, '\u{301}');
        }
        row.write_ascii(1, b"xy", StyleId::DEFAULT);
        row.put(3, Cell::new('z', StyleId::DEFAULT));
        assert_eq!(text(&row), "axyz");
        assert_eq!(row.zero_width(0), "\u{301}");
        for col in 1..4 {
            assert_eq!(row.zero_width(col), "", "col {col}");
            assert!(!row.cells()[col].has_extras(), "col {col}");
        }
        row.write_ascii(3, b"pqr", StyleId::DEFAULT);
        row.put(9, Cell::BLANK);
        assert_eq!(text(&row), "axyp");
    }

    #[test]
    fn fill_writes_cells_and_clears_their_marks() {
        let mut row = row_of("abcd");
        row.push_zero_width(1, '\u{301}');
        row.push_zero_width(3, '\u{302}');
        row.fill(1..3, Cell::new('x', StyleId::DEFAULT));
        assert_eq!(text(&row), "axxd");
        assert_eq!(row.zero_width(1), "");
        assert_eq!(row.zero_width(3), "\u{302}");
    }

    #[test]
    fn insert_and_delete_cells_move_marks() {
        let mut row = row_of("abcde");
        row.push_zero_width(2, '\u{301}');
        row.insert_cells(1, 2, Cell::BLANK);
        assert_eq!(text(&row), "a  bc");
        assert_eq!(row.zero_width(4), "\u{301}");
        assert!(row.cells()[4].has_extras());
        assert_eq!(row.zero_width(2), "");

        row.delete_cells(0, 3, Cell::BLANK);
        assert_eq!(text(&row), "bc   ");
        assert_eq!(row.zero_width(1), "\u{301}");
        assert!(row.cells()[1].has_extras());
    }

    #[test]
    fn delete_cells_blanks_a_leading_spacer_instead_of_moving_it() {
        let mut row = row_of("abcd ");
        row.put(4, Cell::BLANK.with_kind(CellKind::LeadingSpacer));
        row.set_wraps(true);
        row.delete_cells(0, 1, Cell::BLANK);
        let kinds: Vec<_> = row.cells().iter().map(|cell| cell.kind()).collect();
        assert_eq!(kinds, [CellKind::Narrow; 5]);
        assert_eq!(text(&row), "bcd  ");
        assert!(row.wraps(), "the row still continues on the next");
    }

    #[test]
    fn cells_pushed_off_the_end_drop_their_marks() {
        let mut row = row_of("abc");
        row.push_zero_width(2, '\u{301}');
        row.insert_cells(0, 1, Cell::BLANK);
        assert_eq!(text(&row), " ab");
        assert!((0..3).all(|col| row.zero_width(col).is_empty()));
        assert!(row.extras.is_none());
    }
}
