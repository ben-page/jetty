//! Index, reverse index, scrolling and margins.

use crate::ops::{Ctx, cursor};
use crate::parser::Sequence;
use crate::state::DecMode;

/// Moves down, scrolling at the bottom margin (IND).
pub(crate) fn index(ctx: &mut Ctx<'_>) {
    ctx.screen().linefeed();
}

/// Moves to the start of the next line (NEL).
pub(crate) fn newline(ctx: &mut Ctx<'_>) {
    let screen = ctx.screen();
    screen.linefeed();
    screen.carriage_return();
}

/// Moves up, scrolling the region down at the top margin (RI).
pub(crate) fn reverse_index(ctx: &mut Ctx<'_>) {
    let screen = ctx.screen();
    screen.cursor.pending_wrap = false;
    if screen.cursor.row == screen.margins.top {
        let blank = screen.blank();
        screen.grid.scroll_down(screen.margins.region(), 1, blank);
    } else {
        screen.cursor.row = screen.cursor.row.saturating_sub(1);
    }
}

/// Scrolls the region up (SU). The cursor and the pending wrap stay.
pub(crate) fn up(ctx: &mut Ctx<'_>, seq: &Sequence<'_>) {
    let screen = ctx.screen();
    let blank = screen.blank();
    screen
        .grid
        .scroll_up(screen.margins.region(), seq.params.value_or(0, 1), blank);
}

/// Scrolls the region down (SD). The cursor and the pending wrap stay.
pub(crate) fn down(ctx: &mut Ctx<'_>, seq: &Sequence<'_>) {
    let screen = ctx.screen();
    let blank = screen.blank();
    screen
        .grid
        .scroll_down(screen.margins.region(), seq.params.value_or(0, 1), blank);
}

/// Sets the top and bottom margins (DECSTBM) and homes the cursor.
///
/// A missing or out-of-range bottom means the last row; a region of fewer than two rows is ignored.
pub(crate) fn set_margins(ctx: &mut Ctx<'_>, seq: &Sequence<'_>) {
    let origin = ctx.state.modes.dec(DecMode::Origin);
    let screen = ctx.screen();
    let rows = screen.grid.size().rows();
    let top = seq.params.value_or(0, 1);
    let bottom = match seq.params.value(1) {
        bottom if seq.params.len() >= 2 && (1..=rows).contains(&bottom) => bottom,
        _ => rows,
    };
    if bottom > top {
        screen.margins.top = top - 1;
        screen.margins.bottom = bottom - 1;
        cursor::go_to(screen, origin, 0, 0);
    }
}
