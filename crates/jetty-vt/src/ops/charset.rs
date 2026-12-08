//! Designating and invoking character sets.

use crate::ops::Ctx;
use crate::state::Charset;

/// Invokes G1 into GL (SO). Body: plan 02.
pub(crate) fn shift_out(_ctx: &mut Ctx<'_>) {}

/// Invokes G0 into GL (SI). Body: plan 02.
pub(crate) fn shift_in(_ctx: &mut Ctx<'_>) {}

/// Designates `set` as G`slot`, a slot in 0..=3. Body: plan 02.
pub(crate) fn designate(_ctx: &mut Ctx<'_>, _slot: usize, _set: Charset) {}
