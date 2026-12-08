//! Erasing parts of the display and the line.

use crate::ops::Ctx;
use crate::parser::Sequence;

/// Erases from the cursor to the end of the display (`ED 0`). Body: plan 02.
pub(crate) fn erase_below(_ctx: &mut Ctx<'_>) {}

/// Erases from the start of the display to the cursor (`ED 1`). Body: plan 02.
pub(crate) fn erase_above(_ctx: &mut Ctx<'_>) {}

/// Erases part or all of the line (EL). Body: plan 02.
pub(crate) fn erase_line(_ctx: &mut Ctx<'_>, _seq: &Sequence<'_>) {}

/// Erases characters at the cursor (ECH). Body: plan 02.
pub(crate) fn erase_chars(_ctx: &mut Ctx<'_>, _seq: &Sequence<'_>) {}
