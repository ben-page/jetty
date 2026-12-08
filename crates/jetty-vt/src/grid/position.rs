//! `Position`: a stable name for a place in a screen's text.

use super::ScreenKind;

/// A place in a screen's text, named so that it survives scrolling until the text itself is gone.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Position {
    screen: ScreenKind,
    line: u64,
    offset: u32,
}

impl Position {
    /// The screen the position is on.
    #[must_use]
    pub fn screen(self) -> ScreenKind {
        self.screen
    }
}
