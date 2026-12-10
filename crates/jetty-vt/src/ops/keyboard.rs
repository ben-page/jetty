//! modifyOtherKeys and the kitty keyboard flags.

use crate::config::ReplyKind;
use crate::ops::Ctx;
use crate::parser::Sequence;
use crate::state::{KittyFlags, ModifyOtherKeys};

/// How `CSI = flags ; mode u` combines `flags` with the current set.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum KittySetMode {
    Replace,
    Union,
    Remove,
}

impl KittySetMode {
    fn from_param(mode: u16) -> Option<Self> {
        match mode {
            1 => Some(Self::Replace),
            2 => Some(Self::Union),
            3 => Some(Self::Remove),
            _ => None,
        }
    }

    fn apply(self, current: KittyFlags, flags: KittyFlags) -> KittyFlags {
        match self {
            Self::Replace => flags,
            Self::Union => current.union(flags),
            Self::Remove => current.difference(flags),
        }
    }
}

/// Sets the `modifyOtherKeys` level (`CSI > 4 ; Pv m`); other resources and level 3 change nothing.
pub(crate) fn set_modify_other_keys(ctx: &mut Ctx<'_>, seq: &Sequence<'_>) {
    let params = &seq.params;
    let level = if params.is_empty() {
        ModifyOtherKeys::Off
    } else if params.value(0) != 4 {
        return;
    } else if params.len() < 2 {
        ModifyOtherKeys::Off
    } else {
        match params.value(1) {
            0 => ModifyOtherKeys::Off,
            1 => ModifyOtherKeys::Level1,
            2 => ModifyOtherKeys::Level2,
            _ => return,
        }
    };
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

/// Sets the kitty flags (`CSI = flags ; mode u`); an unknown mode changes nothing.
pub(crate) fn kitty_set(ctx: &mut Ctx<'_>, seq: &Sequence<'_>) {
    if !kitty_enabled(ctx) {
        return;
    }
    let Some(mode) = KittySetMode::from_param(seq.params.value_or(1, 1)) else {
        return;
    };
    let flags = flags_param(seq);
    let kitty = &mut ctx.screen().kitty;
    kitty.set_current(mode.apply(kitty.current(), flags));
}

/// Pushes kitty flags (`CSI > flags u`).
pub(crate) fn kitty_push(ctx: &mut Ctx<'_>, seq: &Sequence<'_>) {
    if !kitty_enabled(ctx) {
        return;
    }
    ctx.screen().kitty.push(flags_param(seq));
}

/// Pops kitty flags (`CSI < n u`).
pub(crate) fn kitty_pop(ctx: &mut Ctx<'_>, seq: &Sequence<'_>) {
    if !kitty_enabled(ctx) {
        return;
    }
    ctx.screen().kitty.pop(seq.params.value_or(0, 1));
}

/// Whether programs may use the protocol; when off, every kitty sequence is ignored, even the query, so detection
/// reads "unsupported".
fn kitty_enabled(ctx: &Ctx<'_>) -> bool {
    ctx.state.config.features.kitty_keyboard
}

fn flags_param(seq: &Sequence<'_>) -> KittyFlags {
    KittyFlags::from_bits_truncate(u8::try_from(seq.params.value(0)).unwrap_or(u8::MAX))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn set_modes_come_from_the_parameter() {
        assert_eq!(KittySetMode::from_param(1), Some(KittySetMode::Replace));
        assert_eq!(KittySetMode::from_param(2), Some(KittySetMode::Union));
        assert_eq!(KittySetMode::from_param(3), Some(KittySetMode::Remove));
        assert_eq!(KittySetMode::from_param(4), None);
    }
}
