//! modifyOtherKeys and the kitty keyboard flags.

use crate::ops::Ctx;
use crate::parser::Sequence;

/// Sets the `modifyOtherKeys` level (`CSI > 4 ; Pv m`). Body: plan 03.
pub(crate) fn set_modify_other_keys(_ctx: &mut Ctx<'_>, _seq: &Sequence<'_>) {}

/// Answers the kitty flags query (`CSI ? u`). Body: plan 03.
pub(crate) fn kitty_query(_ctx: &mut Ctx<'_>) {}

/// Sets the kitty flags (`CSI = flags ; mode u`). Body: plan 03.
pub(crate) fn kitty_set(_ctx: &mut Ctx<'_>, _seq: &Sequence<'_>) {}

/// Pushes kitty flags (`CSI > flags u`). Body: plan 03.
pub(crate) fn kitty_push(_ctx: &mut Ctx<'_>, _seq: &Sequence<'_>) {}

/// Pops kitty flags (`CSI < n u`). Body: plan 03.
pub(crate) fn kitty_pop(_ctx: &mut Ctx<'_>, _seq: &Sequence<'_>) {}
