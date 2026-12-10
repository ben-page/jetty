//! Erasing parts of the display and the line.
//!
//! Every erased cell becomes the screen's blank (the pen's background only), a wide character cut at either end
//! of an erased span loses its other half too, and erasing a row's last column ends its soft wrap. Shell marks
//! stay. ED 0, EL 0 and ECH clear a pending wrap; ED 1, EL 1 and EL 2 keep it.

use std::num::NonZeroU16;
use std::ops::Range;

use crate::ops::Ctx;
use crate::state::Screen;

/// Erases from the cursor to the end of the display (`ED 0`).
pub(crate) fn erase_below(ctx: &mut Ctx<'_>) {
    let screen = ctx.screen();
    let (rows, cols) = dimensions(screen);
    let (row, col) = (screen.cursor.row(), screen.cursor.col());
    erase_cells(screen, row, col..cols);
    for below in row + 1..rows {
        erase_cells(screen, below, 0..cols);
    }
    screen.cursor.clear_pending_wrap();
}

/// Erases from the start of the display to the cursor, inclusive (`ED 1`).
pub(crate) fn erase_above(ctx: &mut Ctx<'_>) {
    let screen = ctx.screen();
    let (_, cols) = dimensions(screen);
    let (row, col) = (screen.cursor.row(), screen.cursor.col());
    for above in 0..row {
        erase_cells(screen, above, 0..cols);
    }
    erase_cells(screen, row, 0..col + 1);
}

/// Erases from the cursor to the end of the line (`EL 0`).
pub(crate) fn erase_line_right(ctx: &mut Ctx<'_>) {
    let screen = ctx.screen();
    let (_, cols) = dimensions(screen);
    let (row, col) = (screen.cursor.row(), screen.cursor.col());
    erase_cells(screen, row, col..cols);
    screen.cursor.clear_pending_wrap();
}

/// Erases from the start of the line to the cursor, inclusive (`EL 1`).
pub(crate) fn erase_line_left(ctx: &mut Ctx<'_>) {
    let screen = ctx.screen();
    let (row, col) = (screen.cursor.row(), screen.cursor.col());
    erase_cells(screen, row, 0..col + 1);
}

/// Erases the whole line (`EL 2`).
pub(crate) fn erase_line(ctx: &mut Ctx<'_>) {
    let screen = ctx.screen();
    let (_, cols) = dimensions(screen);
    let row = screen.cursor.row();
    erase_cells(screen, row, 0..cols);
}

/// Erases `count` characters from the cursor without moving it (ECH); a count past the line erases to its end.
pub(crate) fn erase_chars(ctx: &mut Ctx<'_>, count: NonZeroU16) {
    let count = count.get();
    let screen = ctx.screen();
    let (_, cols) = dimensions(screen);
    let (row, col) = (screen.cursor.row(), screen.cursor.col());
    let count = count.min(cols - col);
    erase_cells(screen, row, col..col + count);
    screen.cursor.clear_pending_wrap();
}

fn dimensions(screen: &Screen) -> (u16, u16) {
    let size = screen.grid.size();
    (size.rows(), size.cols())
}

/// Blanks `cols` of `row`, repairing a wide character cut at either end.
fn erase_cells(screen: &mut Screen, row: u16, cols: Range<u16>) {
    if cols.is_empty() {
        return;
    }
    screen.grid.clear_wide_pair(row, cols.start);
    screen.grid.clear_wide_pair(row, cols.end - 1);
    let blank = screen.blank();
    let ends_line = cols.end == screen.grid.size().cols();
    let line = screen.grid.row_mut(row);
    line.fill(usize::from(cols.start)..usize::from(cols.end), blank);
    if ends_line {
        line.set_wraps(false);
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::*;
    use crate::config::{Config, Size};
    use crate::event::Event;
    use crate::grid::MarkKinds;
    use crate::state::State;

    #[test]
    fn erase_keeps_shell_marks() {
        let mut state = State::new(Config::new(Size::new(5, 3)));
        state
            .screens
            .active_mut()
            .grid
            .row_mut(1)
            .set_marks(MarkKinds::PROMPT);
        let mut events: Vec<Event> = Vec::new();
        let mut ctx = Ctx {
            state: &mut state,
            sink: &mut events,
            now: Instant::now(),
        };
        erase_below(&mut ctx);
        erase_line(&mut ctx);
        ctx.screen().cursor.move_to(1, 0);
        erase_line(&mut ctx);
        assert_eq!(ctx.screen().grid.rows()[1].marks(), MarkKinds::PROMPT);
    }
}
