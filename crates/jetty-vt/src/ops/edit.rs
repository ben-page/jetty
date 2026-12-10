//! Editing operations: insert and delete characters and lines, REP, DECALN, insert mode.
//!
//! Every cell or row an edit opens is the screen's blank (the pen's background only), and a wide character cut
//! by an edit loses its other half too. Edits clear a pending wrap; line edits outside the scroll region do
//! nothing at all.

use crate::grid::{Cell, CellKind, StyleId};
use crate::ops::{Ctx, cursor, print};
use crate::parser::Sequence;
use crate::state::{DecMode, Screen, State};
use crate::width::{Width, width};

/// Called before every control, ESC, CSI other than REP, OSC and DCS: they end what `REP` would repeat.
pub(crate) fn note_control(state: &mut State) {
    state.last_printed = None;
}

/// Opens `cells` columns at the cursor before a write in insert mode (IRM).
pub(crate) fn make_room(screen: &mut Screen, cells: u16) {
    insert_blanks(screen, cells);
}

/// Inserts blank characters (ICH).
pub(crate) fn insert_chars(ctx: &mut Ctx<'_>, seq: &Sequence<'_>) {
    let screen = ctx.screen();
    insert_blanks(screen, seq.params.value_or(0, 1));
    screen.cursor.pending_wrap = false;
}

/// Deletes characters (DCH); the rest of the line moves left.
pub(crate) fn delete_chars(ctx: &mut Ctx<'_>, seq: &Sequence<'_>) {
    let screen = ctx.screen();
    let (row, col) = (screen.cursor.row, screen.cursor.col);
    let n = seq
        .params
        .value_or(0, 1)
        .min(screen.grid.size().cols() - col);
    screen.grid.clear_wide_pair(row, col);
    screen.grid.clear_wide_pair(row, col + n - 1);
    let blank = screen.blank();
    let line = screen.grid.row_mut(row);
    // A leading spacer belongs only in the last column, so before the shift moves it, it becomes the blank it shows.
    if let Some(spacer) = line
        .cells()
        .last()
        .copied()
        .filter(|cell| cell.kind() == CellKind::LeadingSpacer)
    {
        let last = line.len() - 1;
        line.fill(last..last + 1, Cell::new(' ', spacer.style()));
    }
    line.delete_cells(usize::from(col), usize::from(n), blank);
    screen.cursor.pending_wrap = false;
}

/// Inserts blank lines at the cursor row (IL), pushing the rows below it toward the bottom margin.
pub(crate) fn insert_lines(ctx: &mut Ctx<'_>, seq: &Sequence<'_>) {
    edit_lines(ctx.screen(), seq.params.value_or(0, 1), Direction::Insert);
}

/// Deletes lines at the cursor row (DL), pulling the rows below it up from the bottom margin.
pub(crate) fn delete_lines(ctx: &mut Ctx<'_>, seq: &Sequence<'_>) {
    edit_lines(ctx.screen(), seq.params.value_or(0, 1), Direction::Delete);
}

/// Repeats the last printed character (REP). It does nothing unless a character was printed right before.
pub(crate) fn repeat(ctx: &mut Ctx<'_>, seq: &Sequence<'_>) {
    let state = &mut *ctx.state;
    if let Some(c) = state.last_printed.take()
        && matches!(width(c), Some(Width::Narrow | Width::Wide))
    {
        for _ in 0..seq.params.value_or(0, 1) {
            print::print(state, c);
        }
        state.last_printed = None;
    }
}

/// Fills the screen with `E` (DECALN) and resets the cursor, margins, pen and origin mode.
pub(crate) fn alignment_test(ctx: &mut Ctx<'_>) {
    ctx.state.modes.set_dec(DecMode::Origin, false);
    let screen = ctx.screen();
    let size = screen.grid.size();
    screen.cursor.pen = StyleId::DEFAULT;
    screen.cursor.erase = StyleId::DEFAULT;
    screen.margins.top = 0;
    screen.margins.bottom = size.rows() - 1;
    let fill = Cell::new('E', StyleId::DEFAULT);
    for row in 0..size.rows() {
        let line = screen.grid.row_mut(row);
        line.fill(0..usize::from(size.cols()), fill);
        line.set_wraps(false);
    }
    cursor::go_to(screen, false, 0, 0);
}

/// Opens `n` blank cells at the cursor, clamped to the line; what is pushed past the last column is lost.
fn insert_blanks(screen: &mut Screen, n: u16) {
    let (row, col) = (screen.cursor.row, screen.cursor.col);
    let cols = screen.grid.size().cols();
    let n = n.min(cols - col);
    let blank = screen.blank();
    if screen.grid.rows()[usize::from(row)].cells()[usize::from(col)].kind() == CellKind::Spacer {
        screen.grid.clear_wide_pair(row, col);
        screen
            .grid
            .row_mut(row)
            .fill(usize::from(col)..usize::from(col) + 1, blank);
    }
    let line = screen.grid.row_mut(row);
    line.insert_cells(usize::from(col), usize::from(n), blank);
    // A wide character whose spacer was pushed off the line is left as its head alone.
    let last = usize::from(cols) - 1;
    if line.cells()[last].kind() == CellKind::Wide {
        line.fill(last..last + 1, blank);
    }
}

#[derive(Clone, Copy)]
enum Direction {
    Insert,
    Delete,
}

fn edit_lines(screen: &mut Screen, n: u16, direction: Direction) {
    let row = screen.cursor.row;
    if !screen.margins.region().contains(&row) {
        return;
    }
    let region = row..=screen.margins.bottom;
    let blank = screen.blank();
    match direction {
        Direction::Insert => screen.grid.scroll_down(region, n, blank),
        Direction::Delete => screen.grid.scroll_up(region, n, blank),
    }
    screen.carriage_return();
}
