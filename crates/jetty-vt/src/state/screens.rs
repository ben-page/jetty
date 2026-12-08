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
        match self.active {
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

    /// Both screens, for operations that treat them alike (resize).
    pub(crate) fn each_mut(&mut self) -> impl Iterator<Item = &mut Screen> {
        [&mut self.primary, &mut self.alternate].into_iter()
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

    /// Back to two blank screens (RIS).
    pub(crate) fn reset(&mut self, config: &Config) {
        *self = Self::new(config);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Size;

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
}
