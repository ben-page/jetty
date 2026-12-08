//! Titles and window operations.

use crate::ops::Ctx;
use crate::parser::Sequence;

/// Sets the icon name and title (`OSC 0`). Body: plan 03.
pub(crate) fn set_icon_and_title(_ctx: &mut Ctx<'_>, _payload: &[u8]) {}

/// Sets the title (`OSC 2`). Body: plan 03.
pub(crate) fn set_title(_ctx: &mut Ctx<'_>, _payload: &[u8]) {}

/// Sets the icon name (`OSC 1`). Body: plan 03.
pub(crate) fn set_icon_name(_ctx: &mut Ctx<'_>, _payload: &[u8]) {}

/// Handles the title stack and `18 t` (XTWINOPS). Body: plan 03.
pub(crate) fn window_op(_ctx: &mut Ctx<'_>, _seq: &Sequence<'_>) {}
