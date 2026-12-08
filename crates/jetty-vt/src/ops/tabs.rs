//! Tab stops and tabbing.

use crate::ops::Ctx;
use crate::parser::Sequence;

/// Moves to the next tab stop (HT). Body: plan 02.
pub(crate) fn horizontal_tab(_ctx: &mut Ctx<'_>) {}

/// Sets a tab stop at the cursor (HTS). Body: plan 02.
pub(crate) fn set_tab_stop(_ctx: &mut Ctx<'_>) {}

/// Moves forward by tab stops (CHT). Body: plan 02.
pub(crate) fn forward_tab(_ctx: &mut Ctx<'_>, _seq: &Sequence<'_>) {}

/// Moves back by tab stops (CBT). Body: plan 02.
pub(crate) fn backward_tab(_ctx: &mut Ctx<'_>, _seq: &Sequence<'_>) {}

/// Clears one or every tab stop (TBC). Body: plan 02.
pub(crate) fn clear_tab_stops(_ctx: &mut Ctx<'_>, _seq: &Sequence<'_>) {}
