//! modifyOtherKeys and the kitty keyboard flags.

use std::num::NonZeroU16;

use crate::config::ReplyKind;
use crate::ops::Ctx;
use crate::state::{KittyFlags, ModifyOtherKeys};

/// How `CSI = flags ; mode u` combines `flags` with the current set.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum KittySetMode {
    /// The flags replace the set (mode 1).
    Replace,
    /// The flags join the set (mode 2).
    Union,
    /// The flags leave the set (mode 3).
    Remove,
}

impl KittySetMode {
    fn apply(self, current: KittyFlags, flags: KittyFlags) -> KittyFlags {
        match self {
            Self::Replace => flags,
            Self::Union => current.union(flags),
            Self::Remove => current.difference(flags),
        }
    }
}

/// Sets the `modifyOtherKeys` level (XTMODKEYS resource 4) to `level`.
pub(crate) fn set_modify_other_keys(ctx: &mut Ctx<'_>, level: ModifyOtherKeys) {
    ctx.state.modes.set_modify_other_keys(level);
}

/// Answers the kitty flags query (`CSI ? u`) with the current flags.
pub(crate) fn kitty_query(ctx: &mut Ctx<'_>) {
    if !kitty_enabled(ctx) {
        return;
    }
    let flags = ctx.screen().kitty.current().bits();
    let text = format!("\x1b[?{flags}u");
    ctx.reply(ReplyKind::KittyKeyboard, text.as_bytes());
}

/// Combines `flags` with the current kitty flags as `mode` says (`CSI = flags ; mode u`).
pub(crate) fn kitty_set(ctx: &mut Ctx<'_>, flags: KittyFlags, mode: KittySetMode) {
    if !kitty_enabled(ctx) {
        return;
    }
    let kitty = &mut ctx.screen().kitty;
    kitty.set_current(mode.apply(kitty.current(), flags));
}

/// Pushes `flags` onto the kitty flags stack (`CSI > flags u`).
pub(crate) fn kitty_push(ctx: &mut Ctx<'_>, flags: KittyFlags) {
    if !kitty_enabled(ctx) {
        return;
    }
    ctx.screen().kitty.push(flags);
}

/// Pops `n` entries off the kitty flags stack (`CSI < n u`).
pub(crate) fn kitty_pop(ctx: &mut Ctx<'_>, n: NonZeroU16) {
    let n = n.get();
    if !kitty_enabled(ctx) {
        return;
    }
    ctx.screen().kitty.pop(n);
}

/// Whether programs may use the protocol; when off, every kitty sequence is ignored, even the query, so detection
/// reads "unsupported".
fn kitty_enabled(ctx: &Ctx<'_>) -> bool {
    ctx.state.config.features.kitty_keyboard
}
