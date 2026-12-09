//! `Row`: a line of cells plus the metadata that belongs to the line.

use std::ops::Range;
use std::sync::Arc;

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
    /// The raw OSC 7 payload that was current at the row's last shell mark.
    cwd: Option<Arc<[u8]>>,
    /// Zero-width characters per column, in column order.
    zero_width: Vec<(usize, String)>,
}

impl Extras {
    fn is_empty(&self) -> bool {
        self.exit_status.is_none() && self.cwd.is_none() && self.zero_width.is_empty()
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

    /// The raw OSC 7 payload that was current when the row's last shell mark was recorded.
    #[must_use]
    pub fn cwd(&self) -> Option<&Arc<[u8]>> {
        self.extras.as_ref().and_then(|extras| extras.cwd.as_ref())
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

    /// Stores the working folder of a mark on this row, replacing any earlier one; `None` clears it.
    pub(crate) fn set_cwd(&mut self, cwd: Option<Arc<[u8]>>) {
        if cwd.is_some() {
            self.extras.get_or_insert_with(Box::default).cwd = cwd;
        } else if let Some(extras) = &mut self.extras {
            extras.cwd = None;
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

/// Where a row's text ends. Five rules answer it, one per kind of caller, and they differ on style and flags:
/// [`is_blank_at`](Self::is_blank_at) and [`occupied_len`](Self::occupied_len) ignore style, so a trailing blank
/// with a background colour is not text for copy or search; [`reflow_len`](Self::reflow_len) and
/// [`is_blank`](Self::is_blank) compare cells with [`Cell::BLANK`], so that blank, a blank holding a zero-width mark
/// or a tab start counts, and a reflow carries it onto the new rows; [`content_len`](Self::content_len) counts every
/// cell, text or not, and drops only a wrapping row's trailing leading spacer, so line offsets stay fixed. Only
/// `is_blank` looks at shell marks and the exit status. The soft-wrap flag matters to four of them: a wrapping row is
/// never blank, `occupied_len` takes its whole row, `reflow_len` takes `content_len`, and `content_len` drops the
/// trailing leading spacer. Unifying the rules would change what copy, search or reflow return, so each keeps its
/// answer.
impl Row {
    /// Whether the cell at `col` is a space (narrow or a leading spacer) without zero-width marks, in any style; a
    /// column past the row counts as blank. Copy, search and the tab-start rule use it.
    #[must_use]
    pub(crate) fn is_blank_at(&self, col: usize) -> bool {
        self.cells.get(col).is_none_or(|cell| {
            cell.ch() == ' '
                && matches!(cell.kind(), CellKind::Narrow | CellKind::LeadingSpacer)
                && self.zero_width(col).is_empty()
        })
    }

    /// The cells that copy and search treat as text: all of them when the row wraps, else up to the last cell that
    /// is not [`is_blank_at`](Self::is_blank_at).
    #[must_use]
    pub(crate) fn occupied_len(&self) -> usize {
        if self.wraps {
            return self.cells.len();
        }
        (0..self.cells.len())
            .rev()
            .find(|&col| !self.is_blank_at(col))
            .map_or(0, |col| col + 1)
    }

    /// The cells a reflow carries into the row's line: [`content_len`](Self::content_len) when the row wraps, else
    /// up to the last cell that is not exactly [`Cell::BLANK`].
    #[must_use]
    pub(crate) fn reflow_len(&self) -> usize {
        if self.wraps {
            return self.content_cells();
        }
        self.cells
            .iter()
            .rposition(|cell| *cell != Cell::BLANK)
            .map_or(0, |last| last + 1)
    }

    /// The cells the row adds to its line's offsets: all of them, less a trailing leading spacer on a wrapping row.
    #[must_use]
    pub(in crate::grid) fn content_len(&self) -> u32 {
        u32::try_from(self.content_cells()).unwrap_or(u32::MAX)
    }

    /// Whether the row is untouched: every cell exactly [`Cell::BLANK`], no shell marks, no exit status and not
    /// wrapping. Pushing the screen into history, a reflow and a rows shrink use it to find the last row worth
    /// keeping.
    #[must_use]
    pub(in crate::grid) fn is_blank(&self) -> bool {
        !self.wraps
            && self.marks.is_empty()
            && self.exit_status().is_none()
            && self.cells.iter().all(|cell| *cell == Cell::BLANK)
    }

    fn content_cells(&self) -> usize {
        let spacer = self.wraps
            && self
                .cells
                .last()
                .is_some_and(|cell| cell.kind() == CellKind::LeadingSpacer);
        self.cells.len() - usize::from(spacer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grid::{Color, Style, StyleId, Styles};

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
    fn the_text_end_rules_differ_only_as_documented() {
        let mut styles = Styles::new();
        let blue = styles.intern(&Style {
            bg: Color::Indexed(4),
            ..Style::default()
        });
        let mut tinted = row_of("ab ");
        tinted.put(2, Cell::new(' ', blue));
        let mut wrapping = row_of("ab  ");
        wrapping.put(3, Cell::BLANK.with_kind(CellKind::LeadingSpacer));
        wrapping.set_wraps(true);
        let mut zero_width = row_of("a  ");
        assert!(zero_width.push_zero_width(2, '\u{301}'));
        let mut marked = row_of("   ");
        marked.set_marks(MarkKinds::PROMPT);
        let mut tab_start = row_of("   ");
        tab_start.set_tab_start(2);
        let untouched = row_of("   ");

        // Per row: is_blank_at(last column), is_blank, reflow_len, content_len, occupied_len.
        let rules = |row: &Row| {
            (
                row.is_blank_at(row.len() - 1),
                row.is_blank(),
                row.reflow_len(),
                row.content_len(),
                row.occupied_len(),
            )
        };
        assert_eq!(
            rules(&tinted),
            (true, false, 3, 3, 2),
            "a background-coloured blank"
        );
        assert_eq!(rules(&wrapping), (true, false, 3, 3, 4), "a wrapping row");
        assert_eq!(
            rules(&zero_width),
            (false, false, 3, 3, 3),
            "a zero-width mark on a blank"
        );
        assert_eq!(rules(&marked), (true, false, 0, 3, 0), "a shell mark");
        assert_eq!(
            rules(&tab_start),
            (true, false, 3, 3, 0),
            "a tab start on a blank"
        );
        assert_eq!(rules(&untouched), (true, true, 0, 3, 0), "an untouched row");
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
