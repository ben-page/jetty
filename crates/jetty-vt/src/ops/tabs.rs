//! Tab stops and tabbing.

use crate::ops::Ctx;
use crate::parser::Sequence;
use crate::state::Screen;

/// The last column of the screen.
fn last_column(screen: &Screen) -> u16 {
    screen.grid.size().cols() - 1
}

/// Moves to the next tab stop, or the last column. A pending wrap stays (xterm's `TabToNextStop`).
fn tab_forward(screen: &mut Screen) {
    let last = last_column(screen);
    screen.cursor.col = screen.tabs.next(screen.cursor.col, last);
}

/// Moves to the next tab stop (HT). When it crosses only blank cells, the first gets the tab-start bit so text
/// extraction can restore the tab (kitty does the same).
pub(crate) fn horizontal_tab(ctx: &mut Ctx<'_>) {
    let screen = ctx.screen();
    let from = usize::from(screen.cursor.col);
    tab_forward(screen);
    let to = usize::from(screen.cursor.col);
    let row = screen.cursor.row;
    let crossed_blanks =
        (from..to).all(|col| screen.grid.rows()[usize::from(row)].is_blank_at(col));
    if from < to && crossed_blanks {
        screen.grid.set_tab_start(row, from);
    }
}

/// Sets a tab stop at the cursor (HTS).
pub(crate) fn set_tab_stop(ctx: &mut Ctx<'_>) {
    let screen = ctx.screen();
    screen.tabs.set(screen.cursor.col);
}

/// Moves forward by `Ps` tab stops (CHT), stopping early at the last column.
pub(crate) fn forward_tab(ctx: &mut Ctx<'_>, seq: &Sequence<'_>) {
    let screen = ctx.screen();
    for _ in 0..seq.params.value_or(0, 1) {
        let before = screen.cursor.col;
        tab_forward(screen);
        if screen.cursor.col == before {
            break;
        }
    }
}

/// Moves back by `Ps` tab stops (CBT), stopping early at column 0. Clears the pending wrap, which xterm's
/// `TabToPrevStop` leaves (principle 3: a wrap pending off the last column would wrap from mid-line).
pub(crate) fn backward_tab(ctx: &mut Ctx<'_>, seq: &Sequence<'_>) {
    let screen = ctx.screen();
    for _ in 0..seq.params.value_or(0, 1) {
        let before = screen.cursor.col;
        screen.cursor.col = screen.tabs.previous(before);
        if screen.cursor.col == before {
            break;
        }
    }
    screen.cursor.pending_wrap = false;
}

/// Clears the stop at the cursor (TBC 0 or none) or every stop (TBC 3); other values do nothing.
pub(crate) fn clear_tab_stops(ctx: &mut Ctx<'_>, seq: &Sequence<'_>) {
    let screen = ctx.screen();
    match seq.params.value(0) {
        0 => screen.tabs.clear(screen.cursor.col),
        3 => screen.tabs.clear_all(),
        _ => {}
    }
}
