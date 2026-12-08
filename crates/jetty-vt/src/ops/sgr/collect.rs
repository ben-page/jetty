//! Style garbage collection: which interned styles are still referenced.

use crate::grid::{Row, ScreenKind};
use crate::state::State;

/// Frees the styles that no cell, pen, erase style or saved cursor of either screen refers to.
pub(super) fn collect_styles(state: &mut State) {
    let kinds = [ScreenKind::Primary, ScreenKind::Alternate];
    let live = kinds.into_iter().flat_map(|kind| {
        let screen = state.screens.get(kind);
        let history = screen.grid.history().iter();
        let cells = screen
            .grid
            .rows()
            .iter()
            .chain(history)
            .flat_map(Row::cells);
        let cursors = [Some(screen.cursor), screen.saved.map(|saved| saved.cursor)];
        let pens = cursors.into_iter().flatten().flat_map(|c| [c.pen, c.erase]);
        cells.map(|cell| cell.style()).chain(pens)
    });
    state.styles.collect(live);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Config, Size};
    use crate::grid::{Color, Style, StyleId};
    use crate::state::SavedCursor;

    fn fg(color: Color) -> Style {
        Style {
            fg: color,
            ..Style::default()
        }
    }

    #[test]
    fn a_saved_cursors_pens_survive_a_collection() {
        let mut state = State::new(Config::new(Size::new(4, 2)));
        let pen = state.styles.intern(&fg(Color::Rgb(1, 2, 3)));
        let erase = state.styles.intern(&fg(Color::Rgb(4, 5, 6)));
        let screen = state.screens.active_mut();
        screen.cursor.pen = pen;
        screen.cursor.erase = erase;
        screen.saved = Some(SavedCursor {
            cursor: screen.cursor,
            charsets: screen.charsets,
            origin: false,
        });
        screen.cursor.pen = StyleId::DEFAULT;
        screen.cursor.erase = StyleId::DEFAULT;
        collect_styles(&mut state);
        assert_eq!(*state.styles.get(pen), fg(Color::Rgb(1, 2, 3)));
        assert_eq!(*state.styles.get(erase), fg(Color::Rgb(4, 5, 6)));
    }
}
