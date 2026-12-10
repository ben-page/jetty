//! Cursor motion, save and restore.

use crate::ops::Ctx;
use crate::parser::Sequence;
use crate::state::{DecMode, SavedCursor, Screen};

/// Moves the cursor to `row` and `col` (0-based) and clears the pending wrap.
///
/// With `origin` the row is relative to the top margin and stays inside the margins; otherwise it stays on the
/// screen. The column stays on the screen.
pub(crate) fn go_to(screen: &mut Screen, origin: bool, row: u16, col: u16) {
    let (top, bottom) = if origin {
        (screen.margins.top, screen.margins.bottom)
    } else {
        (0, screen.grid.size().rows() - 1)
    };
    screen.cursor.row = top.saturating_add(row).min(bottom);
    screen.cursor.col = col.min(screen.grid.size().cols() - 1);
    screen.cursor.pending_wrap = false;
}

fn origin(ctx: &Ctx<'_>) -> bool {
    ctx.state.modes.dec(DecMode::Origin)
}

/// The repeat count of a motion: parameter 0, where 0 or missing means 1.
fn count(seq: &Sequence<'_>) -> u16 {
    seq.params.value_or(0, 1)
}

/// Moves up `n` rows, stopping at the top margin when the cursor is at or below it.
fn move_up(screen: &mut Screen, n: u16) {
    let limit = if screen.cursor.row >= screen.margins.top {
        screen.margins.top
    } else {
        0
    };
    screen.cursor.row = screen.cursor.row.saturating_sub(n).max(limit);
    screen.cursor.pending_wrap = false;
}

/// Moves down `n` rows, stopping at the bottom margin when the cursor is at or above it.
fn move_down(screen: &mut Screen, n: u16) {
    let limit = if screen.cursor.row <= screen.margins.bottom {
        screen.margins.bottom
    } else {
        screen.grid.size().rows() - 1
    };
    screen.cursor.row = screen.cursor.row.saturating_add(n).min(limit);
    screen.cursor.pending_wrap = false;
}

/// Saves the cursor (DECSC): position, pending wrap, pen and erase style, character sets and origin mode.
pub(crate) fn save_cursor(ctx: &mut Ctx<'_>) {
    let origin = origin(ctx);
    let screen = ctx.screen();
    screen.saved = Some(SavedCursor {
        cursor: screen.cursor,
        charsets: screen.charsets,
        origin,
    });
}

/// Restores the saved cursor (DECRC).
///
/// Without a save the cursor homes, origin mode and the character sets reset, and the pen is cleared.
pub(crate) fn restore_cursor(ctx: &mut Ctx<'_>) {
    let saved = ctx.screen().saved.unwrap_or_default();
    ctx.state.modes.set_dec(DecMode::Origin, saved.origin);
    let screen = ctx.screen();
    screen.charsets = saved.charsets;
    // In origin mode the row counts from the top margin, which may now lie below the saved row.
    let row = if saved.origin {
        saved.cursor.row.saturating_sub(screen.margins.top)
    } else {
        saved.cursor.row
    };
    go_to(screen, saved.origin, row, saved.cursor.col);
    screen.cursor.pending_wrap = saved.cursor.pending_wrap;
    screen.cursor.pen = saved.cursor.pen;
    screen.cursor.erase = saved.cursor.erase;
}

/// Moves the cursor up (CUU).
pub(crate) fn up(ctx: &mut Ctx<'_>, seq: &Sequence<'_>) {
    move_up(ctx.screen(), count(seq));
}

/// Moves the cursor down (CUD).
pub(crate) fn down(ctx: &mut Ctx<'_>, seq: &Sequence<'_>) {
    move_down(ctx.screen(), count(seq));
}

/// Moves the cursor down by rows (VPR), past the bottom margin.
pub(crate) fn row_relative(ctx: &mut Ctx<'_>, seq: &Sequence<'_>) {
    let origin = origin(ctx);
    let screen = ctx.screen();
    let relative = if origin {
        screen.cursor.row.saturating_sub(screen.margins.top)
    } else {
        screen.cursor.row
    };
    let col = screen.cursor.col;
    go_to(screen, origin, relative.saturating_add(count(seq)), col);
}

/// Places the cursor in `col`, clamped to the last column, and clears the pending wrap.
fn set_col(screen: &mut Screen, col: u16) {
    screen.cursor.col = col.min(screen.grid.size().cols() - 1);
    screen.cursor.pending_wrap = false;
}

/// Moves the cursor right (CUF, HPR).
pub(crate) fn forward(ctx: &mut Ctx<'_>, seq: &Sequence<'_>) {
    let screen = ctx.screen();
    let col = screen.cursor.col.saturating_add(count(seq));
    set_col(screen, col);
}

/// Moves the cursor left (CUB).
pub(crate) fn backward(ctx: &mut Ctx<'_>, seq: &Sequence<'_>) {
    let screen = ctx.screen();
    let col = screen.cursor.col.saturating_sub(count(seq));
    set_col(screen, col);
}

/// Moves down and to column 0 (CNL).
pub(crate) fn next_line(ctx: &mut Ctx<'_>, seq: &Sequence<'_>) {
    let screen = ctx.screen();
    move_down(screen, count(seq));
    screen.cursor.col = 0;
}

/// Moves up and to column 0 (CPL).
pub(crate) fn previous_line(ctx: &mut Ctx<'_>, seq: &Sequence<'_>) {
    let screen = ctx.screen();
    move_up(screen, count(seq));
    screen.cursor.col = 0;
}

/// Moves to a column (CHA, HPA).
pub(crate) fn column(ctx: &mut Ctx<'_>, seq: &Sequence<'_>) {
    let screen = ctx.screen();
    set_col(screen, count(seq) - 1);
}

/// Moves to a row (VPA).
pub(crate) fn row(ctx: &mut Ctx<'_>, seq: &Sequence<'_>) {
    let origin = origin(ctx);
    let screen = ctx.screen();
    let col = screen.cursor.col;
    go_to(screen, origin, count(seq) - 1, col);
}

/// Moves to a row and column (CUP, HVP).
pub(crate) fn position(ctx: &mut Ctx<'_>, seq: &Sequence<'_>) {
    let origin = origin(ctx);
    let row = count(seq) - 1;
    let col = seq.params.value_or(1, 1) - 1;
    go_to(ctx.screen(), origin, row, col);
}

/// Saves the cursor (SCOSC, `CSI s`): the same slot as DECSC. Any parameter makes it do nothing, as in xterm
/// (`CSI Pl;Pr s` is DECSLRM there, which the engine does not support).
pub(crate) fn save_cursor_sco(ctx: &mut Ctx<'_>, seq: &Sequence<'_>) {
    if seq.params.is_empty() {
        save_cursor(ctx);
    }
}

/// Restores the saved cursor (SCORC, `CSI u`): the same slot as DECRC. Any parameter makes it do nothing.
pub(crate) fn restore_cursor_sco(ctx: &mut Ctx<'_>, seq: &Sequence<'_>) {
    if seq.params.is_empty() {
        restore_cursor(ctx);
    }
}

/// Sets or resets origin mode (DECOM) and homes the cursor.
pub(crate) fn origin_mode_changed(ctx: &mut Ctx<'_>, on: bool) {
    ctx.state.modes.set_dec(DecMode::Origin, on);
    go_to(ctx.screen(), on, 0, 0);
}
