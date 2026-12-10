//! Synchronized updates: `?2026` and the iTerm2 `DCS =1s` and `DCS =2s`.

use crate::ops::Ctx;
use crate::state::DecMode;

/// Begins or ends a synchronized update from `DCS =1s` or `DCS =2s`. Both forms share the state of mode `?2026`.
pub(crate) fn iterm2_sync(ctx: &mut Ctx<'_>, begin: bool) {
    ctx.state.modes.set_dec(DecMode::SyncOutput, begin);
    set_hold(ctx, begin);
}

/// Begins or ends a synchronized update from mode `?2026`. A begin while one is pending re-arms the deadline.
pub(crate) fn set_sync_mode(ctx: &mut Ctx<'_>, on: bool) {
    ctx.state.modes.set_dec(DecMode::SyncOutput, on);
    set_hold(ctx, on);
}

fn set_hold(ctx: &mut Ctx<'_>, on: bool) {
    if on {
        ctx.state.sync.begin(ctx.now);
    } else {
        ctx.state.sync.end();
    }
}
