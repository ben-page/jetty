//! `Screen`: one screen's grid and cursor state, with the cursor-motion primitives.

use std::ops::RangeInclusive;

use super::charset::Charsets;
use super::modes::KittyStack;
use super::tabs::TabStops;
use crate::config::Size;
use crate::grid::{Cell, Grid, GridCursor, StyleId};

/// The cursor: where text goes and how it is drawn into cells.
///
/// Its fields are private so that its rules hold in one place:
/// - the moves [`move_to`](Self::move_to), [`move_to_row`](Self::move_to_row) and
///   [`move_to_col`](Self::move_to_col) clear a pending wrap, and a tab ([`tab_to`](Self::tab_to)) keeps it;
/// - printing ([`advance`](Self::advance)) makes a wrap pending when it passes the last column; no move does;
/// - the pen and the erase style change together ([`set_pens`](Self::set_pens));
/// - the methods that put back a saved place or follow a resize carry the pending wrap with the place:
///   [`restore_wrap_and_pens`](Self::restore_wrap_and_pens) takes the saved one, [`follow_grid`](Self::follow_grid)
///   the one the grid's resize gave, [`follow_column_resize`](Self::follow_column_resize) keeps it only on the last
///   column, and [`follow_rows_moved`](Self::follow_rows_moved) changes only the row.
///
/// The cursor does not know the screen's size: the caller keeps the place it gives on the screen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Cursor {
    row: u16,
    col: u16,
    /// The last column was written with autowrap on: the next printable character wraps first.
    pending_wrap: bool,
    /// The style of printed cells.
    pen: StyleId,
    /// The style of blanks the terminal creates: the pen's background only.
    erase: StyleId,
}

impl Cursor {
    /// A cursor at `row` and `col` with the default pens, a wrap pending if `pending_wrap`.
    #[cfg(test)]
    pub(crate) const fn at(row: u16, col: u16, pending_wrap: bool) -> Self {
        Self {
            row,
            col,
            pending_wrap,
            pen: StyleId::DEFAULT,
            erase: StyleId::DEFAULT,
        }
    }

    /// The row, 0 at the top of the screen.
    pub(crate) const fn row(&self) -> u16 {
        self.row
    }

    /// The column, 0 at the left.
    pub(crate) const fn col(&self) -> u16 {
        self.col
    }

    /// Whether the last column was written with autowrap on, so the next printable character wraps first.
    pub(crate) const fn pending_wrap(&self) -> bool {
        self.pending_wrap
    }

    /// The style of printed cells.
    pub(crate) const fn pen(&self) -> StyleId {
        self.pen
    }

    /// The style of blanks the terminal creates: the pen's background only.
    pub(crate) const fn erase(&self) -> StyleId {
        self.erase
    }

    /// Moves to `row` and `col` and clears the pending wrap.
    pub(crate) fn move_to(&mut self, row: u16, col: u16) {
        self.row = row;
        self.col = col;
        self.pending_wrap = false;
    }

    /// Moves to `row`, keeping the column, and clears the pending wrap.
    pub(crate) fn move_to_row(&mut self, row: u16) {
        self.row = row;
        self.pending_wrap = false;
    }

    /// Moves to `col`, keeping the row, and clears the pending wrap.
    pub(crate) fn move_to_col(&mut self, col: u16) {
        self.col = col;
        self.pending_wrap = false;
    }

    /// Moves to the tab stop at `col`, keeping the row and a pending wrap (xterm's `TabToNextStop`).
    pub(crate) fn tab_to(&mut self, col: u16) {
        self.col = col;
    }

    /// Forgets a pending wrap; the cursor stays.
    pub(crate) fn clear_pending_wrap(&mut self) {
        self.pending_wrap = false;
    }

    /// Moves past `span` columns just written. Past `last`, the last column, it stays on `last` with a wrap
    /// pending if `autowrap`.
    pub(crate) fn advance(&mut self, span: u16, last: u16, autowrap: bool) {
        let next = self.col + span;
        if next > last {
            self.col = last;
            self.pending_wrap = autowrap;
        } else {
            self.col = next;
        }
    }

    /// Sets the pen and the erase style, which is the pen's background only.
    pub(crate) fn set_pens(&mut self, pen: StyleId, erase: StyleId) {
        self.pen = pen;
        self.erase = erase;
    }

    /// Takes the pending wrap and the pens of `saved`, keeping the place (DECRC places the saved position itself,
    /// on the screen, first).
    pub(crate) fn restore_wrap_and_pens(&mut self, saved: &Self) {
        self.pending_wrap = saved.pending_wrap;
        self.pen = saved.pen;
        self.erase = saved.erase;
    }

    /// The place and pending wrap, as the grid sees them.
    pub(crate) const fn grid_cursor(&self) -> GridCursor {
        GridCursor {
            row: self.row,
            col: self.col,
            pending_wrap: self.pending_wrap,
        }
    }

    /// Takes the place and pending wrap that a grid resize gave `cursor`, keeping the pens.
    pub(crate) fn follow_grid(&mut self, cursor: GridCursor) {
        self.row = cursor.row;
        self.col = cursor.col;
        self.pending_wrap = cursor.pending_wrap;
    }

    /// Shifts a saved cursor's row by the rows a resize `moved` (positive: pulled back from history), clamped to
    /// the screen's `rows` (at least 1).
    pub(crate) fn follow_rows_moved(&mut self, moved: i32, rows: u16) {
        let row = (i32::from(self.row) + moved).clamp(0, i32::from(rows - 1));
        self.row = u16::try_from(row).unwrap_or(0);
    }

    /// Places a saved cursor after the screen's column count changed to `cols` (at least 1): the column, plus one
    /// if a wrap was pending, is a plain column when it fits, else the last column, keeping the wrap pending.
    /// A cursor with no pending wrap is clamped to the last column. This matches where the live cursor would
    /// print the next character.
    pub(crate) fn follow_column_resize(&mut self, cols: u16) {
        let last = cols - 1;
        let next = u32::from(self.col) + u32::from(self.pending_wrap);
        if next <= u32::from(last) {
            self.col = u16::try_from(next).unwrap_or(last);
            self.pending_wrap = false;
        } else {
            self.col = last;
        }
    }
}

/// The scroll region, as inclusive rows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Margins {
    pub(crate) top: u16,
    pub(crate) bottom: u16,
}

impl Margins {
    pub(crate) fn region(self) -> RangeInclusive<u16> {
        self.top..=self.bottom
    }
}

/// What DECSC saves and DECRC restores. The default is what DECRC restores when nothing was saved.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct SavedCursor {
    pub(crate) cursor: Cursor,
    pub(crate) charsets: Charsets,
    pub(crate) origin: bool,
}

/// A grid with the state that belongs to one screen rather than to the terminal.
#[derive(Debug)]
pub(crate) struct Screen {
    pub(crate) grid: Grid,
    pub(crate) cursor: Cursor,
    pub(crate) saved: Option<SavedCursor>,
    pub(crate) margins: Margins,
    pub(crate) tabs: TabStops,
    pub(crate) charsets: Charsets,
    pub(crate) kitty: KittyStack,
}

impl Screen {
    /// A blank screen of `size` keeping `scrollback` rows of history, the cursor at the origin.
    pub(crate) fn new(size: Size, scrollback: usize) -> Self {
        Self {
            grid: Grid::new(size, scrollback),
            cursor: Cursor::default(),
            saved: None,
            margins: Margins {
                top: 0,
                bottom: size.rows() - 1,
            },
            tabs: TabStops::new(size.cols()),
            charsets: Charsets::default(),
            kitty: KittyStack::default(),
        }
    }

    /// Back to a blank screen at the same size (RIS): the grid resets in place ([`Grid::reset`]) and every other
    /// field is as [`Screen::new`] makes it. The destructuring names every field, so a new one must be placed here.
    pub(crate) fn reset(&mut self) {
        let Self {
            grid,
            cursor,
            saved,
            margins,
            tabs,
            charsets,
            kitty,
        } = self;
        grid.reset();
        let size = grid.size();
        *cursor = Cursor::default();
        *saved = None;
        *margins = Margins {
            top: 0,
            bottom: size.rows() - 1,
        };
        *tabs = TabStops::new(size.cols());
        *charsets = Charsets::default();
        *kitty = KittyStack::default();
    }

    /// The cell erasing and scrolling leave behind: a space in the erase style.
    pub(crate) fn blank(&self) -> Cell {
        Cell::new(' ', self.cursor.erase())
    }

    /// Moves to column 0.
    pub(crate) fn carriage_return(&mut self) {
        self.cursor.move_to_col(0);
    }

    /// Moves down one row, scrolling the region when the cursor is on its bottom margin. The column is kept.
    pub(crate) fn linefeed(&mut self) {
        self.cursor.clear_pending_wrap();
        let row = self.cursor.row();
        if row == self.margins.bottom {
            let blank = self.blank();
            self.grid.scroll_up(self.margins.region(), 1, blank);
        } else if row + 1 < self.grid.size().rows() {
            self.cursor.move_to_row(row + 1);
        }
    }

    /// Moves one column left unless at column 0.
    pub(crate) fn backspace(&mut self) {
        self.cursor.move_to_col(self.cursor.col().saturating_sub(1));
    }

    /// Soft-wraps: the cursor's row continues on the next, where the cursor goes to column 0. On the last row
    /// below the bottom margin the cursor cannot move down, so the text goes on over the same row and the row
    /// does not wrap.
    pub(crate) fn wrap_line(&mut self) {
        let row = self.cursor.row();
        let scrolls = row == self.margins.bottom;
        if !scrolls && row + 1 >= self.grid.size().rows() {
            self.grid.row_mut(row).end_line();
            self.carriage_return();
            return;
        }
        if scrolls {
            let blank = self.blank();
            self.grid.scroll_up_continuing(self.margins.region(), blank);
        } else {
            self.grid.row_mut(row).set_wraps(true);
            self.linefeed();
        }
        self.carriage_return();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grid::{CellKind, Row};

    fn screen(cols: u16, rows: u16) -> Screen {
        Screen::new(Size::new(cols, rows), 100)
    }

    fn put(screen: &mut Screen, row: u16, ch: char) {
        screen.grid.row_mut(row).cells_mut()[0] = Cell::new(ch, StyleId::DEFAULT);
    }

    #[test]
    fn linefeed_at_the_bottom_margin_scrolls() {
        let mut screen = screen(5, 2);
        put(&mut screen, 0, 'a');
        put(&mut screen, 1, 'b');
        screen.cursor = Cursor::at(1, 3, false);
        screen.linefeed();
        assert_eq!(
            (screen.grid.text(0), screen.grid.text(1)),
            ("b".into(), String::new())
        );
        assert_eq!(
            screen
                .grid
                .history()
                .iter()
                .map(Row::text)
                .collect::<Vec<_>>(),
            ["a"]
        );
        assert_eq!((screen.cursor.row(), screen.cursor.col()), (1, 3));
    }

    #[test]
    fn linefeed_inside_the_region_and_on_the_last_row_below_it() {
        let mut screen = screen(5, 4);
        screen.margins = Margins { top: 0, bottom: 1 };
        screen.cursor = Cursor::at(0, 0, false);
        screen.linefeed();
        assert_eq!(screen.cursor.row(), 1);
        screen.cursor = Cursor::at(3, 0, false);
        screen.linefeed();
        assert_eq!(
            screen.cursor.row(),
            3,
            "the last row below the region does not move"
        );
    }

    #[test]
    fn cr_and_bs_clear_pending_wrap() {
        let mut screen = screen(5, 2);
        screen.cursor = Cursor::at(0, 4, true);
        screen.backspace();
        assert_eq!(
            (screen.cursor.col(), screen.cursor.pending_wrap()),
            (3, false)
        );
        screen.cursor = Cursor::at(0, 3, true);
        screen.carriage_return();
        assert_eq!(
            (screen.cursor.col(), screen.cursor.pending_wrap()),
            (0, false)
        );
        screen.backspace();
        assert_eq!(screen.cursor.col(), 0);
    }

    // Ruling (jetty-vt.md's ruling principles): a line feed ends the pending wrap, so the next print does not wrap again.
    #[test]
    fn linefeed_and_pending_wrap() {
        let mut screen = screen(5, 2);
        screen.cursor = Cursor::at(0, 4, true);
        screen.linefeed();
        assert_eq!(
            (
                screen.cursor.row(),
                screen.cursor.col(),
                screen.cursor.pending_wrap()
            ),
            (1, 4, false)
        );
    }

    // Issue #252: a row wraps only onto its continuation. The cursor cannot move down from the last row below
    // the bottom margin, so the text continues over the same row and the row does not wrap.
    #[test]
    fn wrap_line_on_the_last_row_below_the_region_does_not_wrap() {
        let mut screen = screen(5, 4);
        screen.margins = Margins { top: 0, bottom: 1 };
        screen.cursor = Cursor::at(3, 4, true);
        screen.wrap_line();
        assert!(!screen.grid.rows()[3].wraps());
        assert_eq!(
            (
                screen.cursor.row(),
                screen.cursor.col(),
                screen.cursor.pending_wrap()
            ),
            (3, 0, false)
        );
        screen.grid.row_mut(3).set_wraps(true);
        screen.wrap_line();
        assert!(
            !screen.grid.rows()[3].wraps(),
            "a flag left from earlier text is cleared"
        );
        let spacer = Cell::new(' ', StyleId::DEFAULT).with_kind(CellKind::LeadingSpacer);
        screen.grid.row_mut(3).fill(4..5, spacer);
        screen.wrap_line();
        assert_eq!(
            screen.grid.rows()[3].cells()[4].kind(),
            CellKind::Narrow,
            "a leading spacer belongs only to a wrapping row"
        );
    }

    #[test]
    fn wrap_line_marks_the_row_and_starts_the_next() {
        let mut screen = screen(5, 2);
        screen.cursor = Cursor::at(0, 4, true);
        screen.wrap_line();
        assert!(screen.grid.rows()[0].wraps());
        assert_eq!(
            (
                screen.cursor.row(),
                screen.cursor.col(),
                screen.cursor.pending_wrap()
            ),
            (1, 0, false)
        );
    }
}
