//! Resizing the terminal.

use crate::config::Size;
use crate::grid::{ColumnResize, GridCursor, ScreenKind};
use crate::state::{DecMode, Screen, State};

/// Gives both screens `size`. Each screen's cursor follows its text, its saved cursor is shifted by the rows that
/// moved and clamped, margins cover the whole screen and tab stops follow the width. The primary screen reflows
/// and the alternate one truncates. Origin mode is reset, as xterm does.
pub(crate) fn resize(state: &mut State, size: Size) {
    if size == state.config.size {
        return;
    }
    for (kind, how) in [
        (ScreenKind::Primary, ColumnResize::Reflow),
        (ScreenKind::Alternate, ColumnResize::Truncate),
    ] {
        resize_screen(state.screens.get_mut(kind), size, how);
    }
    state.modes.set_dec(DecMode::Origin, false);
    state.config.size = size;
    // A view whose top text now sits on the live screen follows the live screen again.
    if state.viewport.offset(&state.screens.active().grid) == 0 {
        state.viewport.scroll_to_bottom();
    }
}

fn resize_screen(screen: &mut Screen, size: Size, how: ColumnResize) {
    let mut cursor = GridCursor {
        row: screen.cursor.row,
        col: screen.cursor.col,
        pending_wrap: screen.cursor.pending_wrap,
    };
    let mut moved = 0;
    let cols_changed = size.cols() != screen.grid.size().cols();
    if cols_changed {
        cursor = screen.grid.resize_cols(size.cols(), how, cursor);
    }
    if size.rows() != screen.grid.size().rows() {
        let resized = screen.grid.resize_rows(size.rows(), cursor);
        cursor = resized.cursor;
        moved = resized.moved;
    }
    screen.cursor.row = cursor.row;
    screen.cursor.col = cursor.col;
    screen.cursor.pending_wrap = cursor.pending_wrap;
    if let Some(saved) = screen.saved.as_mut() {
        let row = (i32::from(saved.cursor.row) + moved).clamp(0, i32::from(size.rows() - 1));
        saved.cursor.row = u16::try_from(row).unwrap_or(0);
        if cols_changed {
            saved.cursor.follow_column_resize(size.cols());
        }
    }
    screen.margins.top = 0;
    screen.margins.bottom = size.rows() - 1;
    screen.tabs.resize(size.cols());
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use crate::state::{Cursor, SavedCursor};

    fn state() -> State {
        State::new(Config::new(Size::new(10, 4)))
    }

    #[test]
    fn resize_resets_margins_on_both_screens() {
        let mut state = state();
        for kind in [ScreenKind::Primary, ScreenKind::Alternate] {
            let margins = &mut state.screens.get_mut(kind).margins;
            margins.top = 1;
            margins.bottom = 2;
        }
        resize(&mut state, Size::new(10, 5));
        for kind in [ScreenKind::Primary, ScreenKind::Alternate] {
            let margins = state.screens.get(kind).margins;
            assert_eq!((margins.top, margins.bottom), (0, 4));
        }
    }

    #[test]
    fn resize_to_the_same_size_keeps_margins_and_origin_mode() {
        let mut state = state();
        let margins = &mut state.screens.get_mut(ScreenKind::Primary).margins;
        margins.top = 1;
        margins.bottom = 2;
        state.modes.set_dec(DecMode::Origin, true);
        resize(&mut state, Size::new(10, 4));
        let margins = state.screens.get(ScreenKind::Primary).margins;
        assert_eq!((margins.top, margins.bottom), (1, 2));
        assert!(state.modes.dec(DecMode::Origin));
    }

    #[test]
    fn resize_extends_tab_stops() {
        let mut state = state();
        resize(&mut state, Size::new(20, 4));
        for kind in [ScreenKind::Primary, ScreenKind::Alternate] {
            assert!(state.screens.get(kind).tabs.is_stop(16));
        }
    }

    #[test]
    fn resize_moves_and_clamps_the_saved_cursor() {
        let mut state = state();
        let screen = state.screens.get_mut(ScreenKind::Primary);
        screen.cursor.row = 3;
        screen.saved = Some(SavedCursor {
            cursor: Cursor {
                row: 3,
                col: 9,
                ..Cursor::default()
            },
            charsets: screen.charsets,
            origin: false,
        });
        resize(&mut state, Size::new(5, 2));
        let saved = state.screens.get(ScreenKind::Primary).saved.unwrap();
        assert_eq!((saved.cursor.row, saved.cursor.col), (1, 4));
    }
}
