//! The mode table: `CSI h` and `CSI l` store the flag, then call the mode's hook, if it has one.

use crate::ops::{Ctx, altscreen, cursor, modes, sync};
use crate::parser::Sequence;
use crate::state::{AnsiMode, DecMode, Keypad};

/// Sets or resets every ANSI mode in `seq`; unknown numbers are skipped.
pub(super) fn set_ansi(ctx: &mut Ctx<'_>, seq: &Sequence<'_>, on: bool) {
    for number in numbers(seq) {
        if let Some(mode) = AnsiMode::from_number(number) {
            ctx.state.modes.set_ansi(mode, on);
        }
    }
}

/// Sets or resets every DEC private mode in `seq`; unknown numbers are skipped.
pub(super) fn set_dec(ctx: &mut Ctx<'_>, seq: &Sequence<'_>, on: bool) {
    for number in numbers(seq) {
        let Some(mode) = DecMode::from_number(number) else {
            continue;
        };
        let was = ctx.state.modes.dec(mode);
        ctx.state.modes.set_dec(mode, on);
        side_effect(ctx, mode, on, was);
    }
}

/// Selects the keypad mode (DECKPAM, DECKPNM). It has no side effect.
pub(super) fn set_keypad(ctx: &mut Ctx<'_>, keypad: Keypad) {
    ctx.state.modes.set_keypad(keypad);
}

fn numbers<'a>(seq: &'a Sequence<'_>) -> impl Iterator<Item = u16> + 'a {
    seq.params
        .iter()
        .map(|group| group.first().copied().unwrap_or(0))
}

/// Runs the hook of `mode`, after its flag is stored. Modes that are only flags have none.
fn side_effect(ctx: &mut Ctx<'_>, mode: DecMode, on: bool, was: bool) {
    match mode {
        DecMode::Columns132 => modes::column_mode_changed(ctx, on, was),
        DecMode::Origin => cursor::origin_mode_changed(ctx, on, was),
        DecMode::CursorBlink => modes::blink_mode_changed(ctx, on, was),
        DecMode::AltScreen47 => altscreen::mode_47(ctx, on, was),
        DecMode::AltScreen1047 => altscreen::mode_1047(ctx, on, was),
        DecMode::SaveCursor1048 => altscreen::mode_1048(ctx, on, was),
        DecMode::AltScreen1049 => altscreen::mode_1049(ctx, on, was),
        DecMode::SyncOutput => sync::mode_changed(ctx, on, was),
        DecMode::CursorKeys
        | DecMode::AutoWrap
        | DecMode::MouseX10
        | DecMode::ShowCursor
        | DecMode::MouseClick
        | DecMode::MouseDrag
        | DecMode::MouseMotion
        | DecMode::FocusEvents
        | DecMode::MouseUtf8
        | DecMode::MouseSgr
        | DecMode::AlternateScroll
        | DecMode::UrgencyOnBell
        | DecMode::BracketedPaste => {}
    }
}
