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

    /// The stable position of `point` on the active screen. Body: plan 04.
    #[expect(clippy::unused_self, reason = "body: plan 04")]
    pub(crate) fn position_at(&self, _point: Point) -> Option<Position> {
        None
    }

    /// The point `position` is at now. Body: plan 04.
    #[expect(clippy::unused_self, reason = "body: plan 04")]
    pub(crate) fn locate(&self, _position: Position) -> Option<Point> {
        None
    }

    #[expect(dead_code, reason = "used by plan 03")]
    /// Back to two blank screens (RIS).
    pub(crate) fn reset(&mut self, config: &Config) {
        *self = Self::new(config);
    }
}
