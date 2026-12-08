//! The C0 table.

use crate::ops::{Ctx, charset, control, tabs};

/// Routes the control `byte`. `NUL`, `ENQ`, `CAN` (the parser already cancelled the sequence) and the other C0
/// controls do nothing.
pub(super) fn dispatch(ctx: &mut Ctx<'_>, byte: u8) {
    match byte {
        0x07 => control::bell(ctx),
        0x08 => control::backspace(ctx),
        0x09 => tabs::horizontal_tab(ctx),
        // LF, VT and FF
        0x0A..=0x0C => control::linefeed(ctx),
        0x0D => control::carriage_return(ctx),
        0x0E => charset::shift_out(ctx),
        0x0F => charset::shift_in(ctx),
        0x1A => control::substitute(ctx),
        _ => {}
    }
}
