//! Side effects of modes and cursor style.

use crate::ops::Ctx;
use crate::parser::Sequence;

/// Sets the cursor shape and blink (DECSCUSR). Body: plan 03.
pub(crate) fn set_cursor_style(_ctx: &mut Ctx<'_>, _seq: &Sequence<'_>) {}

/// Reacts to the 80/132 column mode (DECCOLM). Body: plan 03.
pub(crate) fn column_mode_changed(_ctx: &mut Ctx<'_>, _on: bool, _was: bool) {}

/// Reacts to cursor blink (`?12`). Body: plan 03.
pub(crate) fn blink_mode_changed(_ctx: &mut Ctx<'_>, _on: bool, _was: bool) {}
