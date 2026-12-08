//! Full and soft reset.

use std::mem;

use crate::grid::StyleId;
use crate::ops::Ctx;
use crate::state::{
    AnsiMode, Charsets, Cursor, CursorStyle, DecMode, Keypad, Margins, ModifyOtherKeys,
    SavedCursor, State,
};

/// The modes xterm keeps through a full reset because their defaults come from resources, not from the terminal.
const KEPT_BY_RIS: [DecMode; 2] = [DecMode::AlternateScroll, DecMode::UrgencyOnBell];

/// Resets the terminal to its power-on state (RIS): both screens blank, the scrollback cleared, the primary screen
/// active, every mode at its default and a pending synchronized update ended. The size, the titles and their stack,
/// and the resource-backed modes stay. Everything is damaged; nothing is reported.
pub(crate) fn full_reset(ctx: &mut Ctx<'_>) {
    let mut config = ctx.state.config.clone();
    config.size = ctx.state.screens.active().grid.size();
    let mut old = mem::replace(ctx.state, State::new(config.clone()));
    old.screens.reset(&config);
    let state = &mut *ctx.state;
    state.screens = old.screens;
    state.title = old.title;
    for mode in KEPT_BY_RIS {
        state.modes.set_dec(mode, old.modes.dec(mode));
    }
}

/// Soft-resets the terminal (DECSTR): the modes a program changes while running, the cursor style, the margins, the
/// character sets and the pen go back to their defaults; the text, the cursor position and the other modes stay.
pub(crate) fn soft_reset(ctx: &mut Ctx<'_>) {
    soft_reset_state(ctx.state);
}

fn soft_reset_state(state: &mut State) {
    let modes = &mut state.modes;
    modes.set_dec(DecMode::ShowCursor, true);
    modes.set_dec(DecMode::Origin, false);
    // xterm keeps its initial autowrap; VT510 resets it (design 6.1 principle 2).
    modes.set_dec(DecMode::AutoWrap, true);
    modes.set_dec(DecMode::CursorKeys, false);
    modes.set_dec(DecMode::CursorBlink, false);
    modes.set_ansi(AnsiMode::Insert, false);
    modes.set_keypad(Keypad::Numeric);
    modes.set_modify_other_keys(ModifyOtherKeys::Off);
    state.cursor_style = CursorStyle::default();

    let screen = state.screens.active_mut();
    screen.margins = Margins {
        top: 0,
        bottom: screen.grid.size().rows() - 1,
    };
    screen.charsets = Charsets::default();
    screen.cursor.pen = StyleId::DEFAULT;
    screen.cursor.erase = StyleId::DEFAULT;
    screen.saved = Some(SavedCursor {
        cursor: Cursor::default(),
        charsets: Charsets::default(),
        origin: false,
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Config, Size};
    use crate::grid::{Color, Style};
    use crate::state::{Charset, State};

    #[test]
    fn soft_reset_resets_margins_charsets_pens_and_saved_cursor() {
        let mut state = State::new(Config::new(Size::new(10, 5)));
        let style = Style {
            fg: Color::Indexed(1),
            ..Style::default()
        };
        let pen = state.styles.intern(&style);
        assert_ne!(pen, StyleId::DEFAULT);
        let screen = state.screens.active_mut();
        screen.margins = Margins { top: 1, bottom: 3 };
        screen.cursor = Cursor {
            row: 2,
            col: 4,
            pen,
            erase: pen,
            ..Cursor::default()
        };
        screen.charsets.gl = 1;
        screen.charsets.g[1] = Charset::DecSpecialGraphics;
        soft_reset_state(&mut state);
        let screen = state.screens.active();
        assert_eq!(screen.margins, Margins { top: 0, bottom: 4 });
        assert_eq!(
            screen.cursor,
            Cursor {
                row: 2,
                col: 4,
                ..Cursor::default()
            }
        );
        assert_eq!(screen.charsets, Charsets::default());
        assert_eq!(
            screen.saved,
            Some(SavedCursor {
                cursor: Cursor::default(),
                charsets: Charsets::default(),
                origin: false,
            })
        );
    }
}
