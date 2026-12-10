//! The alternate-screen modes: 47, 1047, 1048 and 1049.

use super::{Ctx, cursor, scrollback};
use crate::grid::ScreenKind;
use crate::state::DecMode;

/// Switches screens without clearing (`?47`). Like `?1047` and `?1049`, its flag reports the screen in use.
pub(crate) fn mode_47(ctx: &mut Ctx<'_>, on: bool) {
    switch(ctx, target(on));
}

/// Switches screens; leaving clears the alternate screen first (`?1047`).
pub(crate) fn mode_1047(ctx: &mut Ctx<'_>, on: bool) {
    if !on && ctx.state.screens.kind() == ScreenKind::Alternate {
        scrollback::clear(ctx.screen());
    }
    switch(ctx, target(on));
}

/// Saves or restores the cursor in the active screen's own slot (`?1048`), and stores the flag.
pub(crate) fn mode_1048(ctx: &mut Ctx<'_>, on: bool) {
    ctx.state.modes.set_dec(DecMode::SaveCursor1048, on);
    if on {
        cursor::save_cursor(ctx);
    } else {
        cursor::restore_cursor(ctx);
    }
    report_active_screen(ctx);
}

/// Saves the cursor and enters a cleared alternate screen; leaving restores the cursor (`?1049`).
pub(crate) fn mode_1049(ctx: &mut Ctx<'_>, on: bool) {
    if on {
        cursor::save_cursor(ctx);
        switch(ctx, ScreenKind::Alternate);
        scrollback::clear(ctx.screen());
    } else {
        switch(ctx, ScreenKind::Primary);
        cursor::restore_cursor(ctx);
    }
}

fn target(on: bool) -> ScreenKind {
    if on {
        ScreenKind::Alternate
    } else {
        ScreenKind::Primary
    }
}

/// Switches to `to`, bringing the viewport back to the live screen, and reports the result in every flag.
fn switch(ctx: &mut Ctx<'_>, to: ScreenKind) {
    if ctx.state.screens.switch_to(to) {
        ctx.state.viewport.scroll_to_bottom();
    }
    report_active_screen(ctx);
}

/// xterm reports all three modes from the buffer in use, whichever mode switched it.
fn report_active_screen(ctx: &mut Ctx<'_>) {
    let alternate = ctx.state.screens.kind() == ScreenKind::Alternate;
    for mode in [
        DecMode::AltScreen47,
        DecMode::AltScreen1047,
        DecMode::AltScreen1049,
    ] {
        ctx.state.modes.set_dec(mode, alternate);
    }
}
