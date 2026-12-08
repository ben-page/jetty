//! Resizing the terminal.

use crate::config::Size;
use crate::state::State;

/// Gives both screens `size`: the cursor is clamped onto the new grid, the margins cover all of it and tab stops
/// follow the width. Text does not reflow and history is not pulled back. Body: plan 04.
pub(crate) fn resize(state: &mut State, size: Size) {
    for screen in state.screens.each_mut() {
        screen.grid.resize(size);
        screen.cursor.row = screen.cursor.row.min(size.rows() - 1);
        screen.cursor.col = screen.cursor.col.min(size.cols() - 1);
        screen.cursor.pending_wrap = false;
        screen.margins.top = 0;
        screen.margins.bottom = size.rows() - 1;
        screen.tabs.resize(size.cols());
    }
    state.config.size = size;
}
