//! Cursor motion, save and restore.

use std::num::NonZeroU16;

use crate::ops::Ctx;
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
    let row = top.saturating_add(row).min(bottom);
    let col = col.min(screen.grid.size().cols() - 1);
    screen.cursor.move_to(row, col);
}

fn origin(ctx: &Ctx<'_>) -> bool {
    ctx.state.modes.dec(DecMode::Origin)
}

/// Moves up `n` rows, stopping at the top margin when the cursor is at or below it.
fn move_up(screen: &mut Screen, n: u16) {
    let row = screen.cursor.row();
    let limit = if row >= screen.margins.top {
        screen.margins.top
    } else {
        0
    };
    screen.cursor.move_to_row(row.saturating_sub(n).max(limit));
}

/// Moves down `n` rows, stopping at the bottom margin when the cursor is at or above it.
fn move_down(screen: &mut Screen, n: u16) {
    let row = screen.cursor.row();
    let limit = if row <= screen.margins.bottom {
        screen.margins.bottom
    } else {
        screen.grid.size().rows() - 1
    };
    screen.cursor.move_to_row(row.saturating_add(n).min(limit));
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
        saved.cursor.row().saturating_sub(screen.margins.top)
    } else {
        saved.cursor.row()
    };
    go_to(screen, saved.origin, row, saved.cursor.col());
    screen.cursor.restore_wrap_and_pens(&saved.cursor);
}

/// Moves the cursor up `n` rows (CUU), stopping at the top margin when the cursor is at or below it.
pub(crate) fn up(ctx: &mut Ctx<'_>, n: NonZeroU16) {
    let n = n.get();
    move_up(ctx.screen(), n);
}

/// Moves the cursor down `n` rows (CUD), stopping at the bottom margin when the cursor is at or above it.
pub(crate) fn down(ctx: &mut Ctx<'_>, n: NonZeroU16) {
    let n = n.get();
    move_down(ctx.screen(), n);
}

/// Moves the cursor down `n` rows (VPR), past the bottom margin, keeping the column.
pub(crate) fn row_relative(ctx: &mut Ctx<'_>, n: NonZeroU16) {
    let n = n.get();
    let origin = origin(ctx);
    let screen = ctx.screen();
    let relative = if origin {
        screen.cursor.row().saturating_sub(screen.margins.top)
    } else {
        screen.cursor.row()
    };
    let col = screen.cursor.col();
    go_to(screen, origin, relative.saturating_add(n), col);
}

/// Places the cursor in `col`, clamped to the last column, and clears the pending wrap.
fn set_col(screen: &mut Screen, col: u16) {
    let col = col.min(screen.grid.size().cols() - 1);
    screen.cursor.move_to_col(col);
}

/// Moves the cursor right `n` columns (CUF, HPR), stopping at the last column.
pub(crate) fn forward(ctx: &mut Ctx<'_>, n: NonZeroU16) {
    let n = n.get();
    let screen = ctx.screen();
    let col = screen.cursor.col().saturating_add(n);
    set_col(screen, col);
}

/// Moves the cursor left `n` columns (CUB), stopping at column 0.
pub(crate) fn backward(ctx: &mut Ctx<'_>, n: NonZeroU16) {
    let n = n.get();
    let screen = ctx.screen();
    let col = screen.cursor.col().saturating_sub(n);
    set_col(screen, col);
}

/// Moves down `n` rows as [`down`] does, then to column 0 (CNL).
pub(crate) fn next_line(ctx: &mut Ctx<'_>, n: NonZeroU16) {
    let n = n.get();
    let screen = ctx.screen();
    move_down(screen, n);
    screen.cursor.move_to_col(0);
}

/// Moves up `n` rows as [`up`] does, then to column 0 (CPL).
pub(crate) fn previous_line(ctx: &mut Ctx<'_>, n: NonZeroU16) {
    let n = n.get();
    let screen = ctx.screen();
    move_up(screen, n);
    screen.cursor.move_to_col(0);
}

/// Moves to column `col` (0-based), clamped to the last column (CHA, HPA).
pub(crate) fn column(ctx: &mut Ctx<'_>, col: u16) {
    set_col(ctx.screen(), col);
}

/// Moves to row `row` (0-based, from the top margin in origin mode), keeping the column (VPA). The row is clamped
/// as [`go_to`] does.
pub(crate) fn row(ctx: &mut Ctx<'_>, row: u16) {
    let origin = origin(ctx);
    let screen = ctx.screen();
    let col = screen.cursor.col();
    go_to(screen, origin, row, col);
}

/// Moves to `row` and `col` (0-based, the row from the top margin in origin mode), clamped as [`go_to`] does
/// (CUP, HVP).
pub(crate) fn position(ctx: &mut Ctx<'_>, row: u16, col: u16) {
    let origin = origin(ctx);
    go_to(ctx.screen(), origin, row, col);
}

/// Sets or resets origin mode (DECOM) and homes the cursor.
pub(crate) fn set_origin_mode(ctx: &mut Ctx<'_>, on: bool) {
    ctx.state.modes.set_dec(DecMode::Origin, on);
    go_to(ctx.screen(), on, 0, 0);
}
