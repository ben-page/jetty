//! `Position`: a stable name for a place in a screen's text.

use super::{CellKind, Row, ScreenKind};

#[cfg(test)]
pub(in crate::grid) mod testing;

/// A place in a screen's text, named so that it survives scrolling until the text itself is gone.
///
/// A position is a logical line number plus a cell offset in that line. Line numbers rise as text is written and
/// are never reused on a screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Position {
    screen: ScreenKind,
    line: u64,
    offset: u32,
}

impl Position {
    /// Rebuilds a position from its parts, as [`screen`](Self::screen), [`line`](Self::line) and
    /// [`offset`](Self::offset) return them.
    #[must_use]
    pub fn new(screen: ScreenKind, line: u64, offset: u32) -> Self {
        Self {
            screen,
            line,
            offset,
        }
    }

    /// The screen the position is on.
    #[must_use]
    pub fn screen(self) -> ScreenKind {
        self.screen
    }

    /// The number of the position's logical line on its screen.
    #[must_use]
    pub fn line(self) -> u64 {
        self.line
    }

    /// The cells from the start of the line: a wide character counts 2 and a leading spacer 0.
    #[must_use]
    pub fn offset(self) -> u32 {
        self.offset
    }

    #[cfg_attr(not(test), expect(dead_code, reason = "used by plan 04 task 2"))]
    /// The position without its screen.
    pub(crate) fn at(self) -> LineOffset {
        LineOffset {
            line: self.line,
            offset: self.offset,
        }
    }
}

/// A place in one grid's text: a logical line and a cell offset in it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct LineOffset {
    pub(crate) line: u64,
    pub(crate) offset: u32,
}

impl LineOffset {
    /// Where the row after `row` starts when `row` starts here: further along the line if `row` wraps, else at the
    /// start of the next line.
    pub(in crate::grid) fn after(self, row: &Row) -> Self {
        if row.wraps() {
            Self {
                line: self.line,
                offset: self.offset.saturating_add(content_len(row)),
            }
        } else {
            Self {
                line: self.line.saturating_add(1),
                offset: 0,
            }
        }
    }
}

/// The cells `row` adds to its line: all of them, less a trailing leading spacer on a wrapping row.
pub(in crate::grid) fn content_len(row: &Row) -> u32 {
    let spacer = row.wraps()
        && row
            .cells()
            .last()
            .is_some_and(|cell| cell.kind() == CellKind::LeadingSpacer);
    let cells = row.len() - usize::from(spacer);
    u32::try_from(cells).unwrap_or(u32::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn position_parts_round_trip() {
        let position = Position::new(ScreenKind::Alternate, 7, 3);
        assert_eq!(position.screen(), ScreenKind::Alternate);
        assert_eq!(position.line(), 7);
        assert_eq!(position.offset(), 3);
        assert_eq!(position.at(), LineOffset { line: 7, offset: 3 });
        let low = Position::new(ScreenKind::Primary, 1, 9);
        let high = Position::new(ScreenKind::Primary, 2, 0);
        let other = Position::new(ScreenKind::Alternate, 0, 0);
        assert!(low < high && high < other);
        assert!(size_of::<Position>() <= 16);
    }
}
