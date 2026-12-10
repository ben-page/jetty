//! `Screens`: the primary and alternate screens and which one is active.

use super::Screen;
use crate::config::Config;
use crate::grid::{Point, Position, ScreenKind};

/// Both screens. The alternate screen keeps no scrollback.
#[derive(Debug)]
pub(crate) struct Screens {
    primary: Screen,
    alternate: Screen,
    active: ScreenKind,
}

impl Screens {
    pub(crate) fn new(config: &Config) -> Self {
        Self {
            primary: Screen::new(config.size, config.scrollback),
            alternate: Screen::new(config.size, 0),
            active: ScreenKind::Primary,
        }
    }

    pub(crate) fn kind(&self) -> ScreenKind {
        self.active
    }

    pub(crate) fn active(&self) -> &Screen {
        self.get(self.active)
    }

    pub(crate) fn active_mut(&mut self) -> &mut Screen {
        self.get_mut(self.active)
    }

    pub(crate) fn get_mut(&mut self, kind: ScreenKind) -> &mut Screen {
        match kind {
            ScreenKind::Primary => &mut self.primary,
            ScreenKind::Alternate => &mut self.alternate,
        }
    }

    pub(crate) fn get(&self, kind: ScreenKind) -> &Screen {
        match kind {
            ScreenKind::Primary => &self.primary,
            ScreenKind::Alternate => &self.alternate,
        }
    }

    /// Makes `to` the active screen; returns `false` when it already was.
    ///
    /// The target takes the cursor, margins, tab stops and charsets of the screen being left, as xterm's single
    /// cursor does; its saved cursor and kitty stack stay its own. Every row of the target is damaged.
    pub(crate) fn switch_to(&mut self, to: ScreenKind) -> bool {
        if to == self.active {
            return false;
        }
        let (from, target) = match to {
            ScreenKind::Alternate => (&self.primary, &mut self.alternate),
            ScreenKind::Primary => (&self.alternate, &mut self.primary),
        };
        target.cursor = from.cursor;
        target.margins = from.margins;
        target.tabs.clone_from(&from.tabs);
        target.charsets = from.charsets;
        target.grid.mark_all();
        self.active = to;
        true
    }

    /// The stable position of `point` on the active screen.
    pub(crate) fn position_at(&self, point: Point) -> Option<Position> {
        let at = self.active().grid.position_at(point)?;
        Some(Position::new(self.active, at.line, at.offset))
    }

    /// The point `position` is at now; `None` when its text is gone or it is on the inactive screen.
    pub(crate) fn locate(&self, position: Position) -> Option<Point> {
        if position.screen() != self.active {
            return None;
        }
        self.active().grid.locate(position.at())
    }

    /// Back to two blank screens with the primary active (RIS), in place and at the same size. Line numbers keep
    /// rising, so a position taken before the reset names nothing after it.
    pub(crate) fn reset(&mut self) {
        let Self {
            primary,
            alternate,
            active,
        } = self;
        primary.reset();
        alternate.reset();
        *active = ScreenKind::Primary;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Size;
    use crate::grid::{Cell, StyleId};
    use crate::state::Charset;
    use crate::state::screen::Margins;
    use crate::state::tabs::TabStops;

    fn screens() -> Screens {
        Screens::new(&Config::new(Size::new(5, 2)))
    }

    #[test]
    fn positions_carry_the_active_screen() {
        let position = screens().position_at(Point { row: 0, col: 0 }).unwrap();
        assert_eq!(position.screen(), ScreenKind::Primary);
        assert_eq!((position.line(), position.offset()), (0, 0));
    }

    #[test]
    fn locate_on_the_other_screen_is_none() {
        let screens = screens();
        let other = Position::new(ScreenKind::Alternate, 0, 0);
        assert_eq!(screens.locate(other), None);
        let own = Position::new(ScreenKind::Primary, 0, 0);
        assert_eq!(screens.locate(own), Some(Point { row: 0, col: 0 }));
    }

    #[test]
    fn the_alternate_grid_holds_no_history() {
        let mut config = Config::new(Size::new(5, 2));
        config.scrollback = 100;
        let screens = Screens::new(&config);
        assert_eq!(screens.get(ScreenKind::Primary).grid.history().cap(), 100);
        assert_eq!(screens.get(ScreenKind::Alternate).grid.history().cap(), 0);
    }

    #[test]
    fn switch_to_carries_cursor_margins_tabs_and_charsets() {
        let mut screens = screens();
        let primary = screens.get_mut(ScreenKind::Primary);
        primary.cursor.row = 1;
        primary.cursor.col = 2;
        primary.cursor.pending_wrap = true;
        primary.margins = Margins { top: 0, bottom: 1 };
        primary.tabs = TabStops::new(10);
        primary.charsets.g[0] = Charset::DecSpecialGraphics;
        let expected = (
            primary.cursor,
            primary.margins,
            primary.tabs.clone(),
            primary.charsets,
        );

        assert!(screens.switch_to(ScreenKind::Alternate));
        assert_eq!(screens.kind(), ScreenKind::Alternate);
        let alternate = screens.get(ScreenKind::Alternate);
        assert_eq!(
            (
                alternate.cursor,
                alternate.margins,
                alternate.tabs.clone(),
                alternate.charsets
            ),
            expected
        );
        assert_eq!(alternate.saved, None);
        assert!(!screens.switch_to(ScreenKind::Alternate));
    }

    #[test]
    fn switching_marks_every_row_of_the_new_screen() {
        let mut screens = screens();
        screens
            .get_mut(ScreenKind::Alternate)
            .grid
            .take_damage(&mut Vec::new());
        screens.switch_to(ScreenKind::Alternate);
        let mut rows = Vec::new();
        let full = screens.active_mut().grid.take_damage(&mut rows);
        assert_eq!((full, rows), (true, vec![0, 1]));
    }

    fn write(screens: &mut Screens, kind: ScreenKind, row: u16, text: &str) {
        let grid = &mut screens.get_mut(kind).grid;
        for (col, ch) in text.chars().enumerate() {
            grid.row_mut(row).cells_mut()[col] = Cell::new(ch, StyleId::DEFAULT);
        }
    }

    #[test]
    fn reset_blanks_both_screens_and_activates_the_primary() {
        let config = Config::new(Size::new(5, 2));
        let mut screens = Screens::new(&config);
        write(&mut screens, ScreenKind::Primary, 0, "ab");
        write(&mut screens, ScreenKind::Alternate, 1, "cd");
        screens
            .get_mut(ScreenKind::Primary)
            .grid
            .scroll_up(0..=1, 1, Cell::BLANK);
        screens.switch_to(ScreenKind::Alternate);
        screens.active_mut().cursor.row = 1;
        screens.active_mut().cursor.col = 3;

        screens.reset();

        assert_eq!(screens.kind(), ScreenKind::Primary);
        for kind in [ScreenKind::Primary, ScreenKind::Alternate] {
            let screen = screens.get(kind);
            assert_eq!(
                (screen.grid.text(0), screen.grid.text(1)),
                (String::new(), String::new())
            );
            assert!(screen.grid.history().is_empty());
            assert_eq!((screen.cursor.row, screen.cursor.col), (0, 0));
        }
    }

    #[test]
    fn reset_never_reuses_line_numbers() {
        let config = Config::new(Size::new(5, 2));
        let mut screens = Screens::new(&config);
        write(&mut screens, ScreenKind::Primary, 0, "ab");
        write(&mut screens, ScreenKind::Primary, 1, "cd");
        screens
            .get_mut(ScreenKind::Primary)
            .grid
            .scroll_up(0..=1, 1, Cell::BLANK);
        let before = screens.position_at(Point { row: 0, col: 0 }).unwrap();

        screens.reset();
        write(&mut screens, ScreenKind::Primary, 0, "xy");

        assert_eq!(screens.locate(before), None);
        let after = screens.position_at(Point { row: 0, col: 0 }).unwrap();
        assert!(after.line() > before.line());
    }

    #[test]
    fn reset_retires_the_alternate_screens_numbers_too() {
        let config = Config::new(Size::new(5, 2));
        let mut screens = Screens::new(&config);
        screens.switch_to(ScreenKind::Alternate);
        let before = screens.position_at(Point { row: 1, col: 0 }).unwrap();
        screens.switch_to(ScreenKind::Primary);
        screens.reset();
        screens.switch_to(ScreenKind::Alternate);
        let after = screens.position_at(Point { row: 0, col: 0 }).unwrap();
        assert!(after.line() > before.line());
    }
}
