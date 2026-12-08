//! Synchronized updates: `?2026` and the iTerm2 `DCS =1s` and `DCS =2s`.

use crate::ops::Ctx;

/// Begins or ends a synchronized update from `DCS =1s` or `DCS =2s`. Body: plan 03.
pub(crate) fn iterm2_sync(_ctx: &mut Ctx<'_>, _begin: bool) {}

/// Begins or ends a synchronized update from mode `?2026`. Body: plan 03.
pub(crate) fn mode_changed(_ctx: &mut Ctx<'_>, _on: bool, _was: bool) {}
