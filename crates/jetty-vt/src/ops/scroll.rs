//! Index, reverse index, scrolling and margins.

use crate::ops::Ctx;
use crate::parser::Sequence;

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

/// Sets the top and bottom margins (DECSTBM). Body: plan 02.
pub(crate) fn set_margins(_ctx: &mut Ctx<'_>, _seq: &Sequence<'_>) {}
