//! Clearing the display into history, and clearing history.

use crate::ops::Ctx;

/// Clears the display, pushing it into history (`ED 2`). Body: plan 04.
pub(crate) fn erase_display(_ctx: &mut Ctx<'_>) {}

/// Clears history (`ED 3`). Body: plan 04.
pub(crate) fn erase_scrollback(_ctx: &mut Ctx<'_>) {}
