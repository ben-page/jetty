//! Designating and invoking character sets.

use crate::ops::Ctx;
use crate::state::Charset;

/// Invokes G1 into GL (SO).
pub(crate) fn shift_out(ctx: &mut Ctx<'_>) {
    ctx.screen().charsets.invoke_into_gl(1);
}

/// Invokes G0 into GL (SI).
pub(crate) fn shift_in(ctx: &mut Ctx<'_>) {
    ctx.screen().charsets.invoke_into_gl(0);
}

/// Designates `set` as G`slot`, a slot in 0..=3.
pub(crate) fn designate(ctx: &mut Ctx<'_>, slot: usize, set: Charset) {
    ctx.screen().charsets.designate(slot, set);
}
