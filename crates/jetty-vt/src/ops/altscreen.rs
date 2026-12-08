//! The alternate-screen modes.

use crate::ops::Ctx;

/// Switches screens (`?47`). Body: plan 04.
pub(crate) fn mode_47(_ctx: &mut Ctx<'_>, _on: bool, _was: bool) {}

/// Switches screens, clearing the alternate on leaving (`?1047`). Body: plan 04.
pub(crate) fn mode_1047(_ctx: &mut Ctx<'_>, _on: bool, _was: bool) {}

/// Saves or restores the cursor (`?1048`). Body: plan 04.
pub(crate) fn mode_1048(_ctx: &mut Ctx<'_>, _on: bool, _was: bool) {}

/// Saves the cursor and switches screens (`?1049`). Body: plan 04.
pub(crate) fn mode_1049(_ctx: &mut Ctx<'_>, _on: bool, _was: bool) {}
