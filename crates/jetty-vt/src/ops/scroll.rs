//! Index, reverse index, scrolling and margins.

use crate::ops::{Ctx, cursor};
use crate::parser::Sequence;
use crate::state::DecMode;

/// Moves down, scrolling at the bottom margin (IND). Body: plan 02.
pub(crate) fn index(_ctx: &mut Ctx<'_>) {}

/// Moves to the start of the next line (NEL). Body: plan 02.
pub(crate) fn newline(_ctx: &mut Ctx<'_>) {}

/// Moves up, scrolling at the top margin (RI). Body: plan 02.
pub(crate) fn reverse_index(_ctx: &mut Ctx<'_>) {}

/// Scrolls the region up (SU). Body: plan 02.
pub(crate) fn up(_ctx: &mut Ctx<'_>, _seq: &Sequence<'_>) {}

/// Scrolls the region down (SD). Body: plan 02.
pub(crate) fn down(_ctx: &mut Ctx<'_>, _seq: &Sequence<'_>) {}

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
