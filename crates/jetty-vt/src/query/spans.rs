//! Words and lines around a position.

use super::lines::Lines;
use super::{QueryError, TextRange, active_point, to_position};
use crate::grid::{CellKind, Point, Position};
use crate::state::Screens;

/// What kind of span to select.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum SpanKind {
    /// The word at the position.
    Word,
    /// The whole logical line at the position.
    Line,
}

/// The span of `kind` around `at`; `word_chars` are the punctuation characters that belong to words.
///
/// A word is the run of characters of one class (blanks, word characters, or one other character) that holds
/// `at`, read across soft wraps. A line is the whole logical line.
pub(crate) fn span(
    screens: &Screens,
    at: Position,
    kind: SpanKind,
    word_chars: &str,
) -> Result<TextRange, QueryError> {
    let point = active_point(screens, at)?;
    let lines = Lines::new(&screens.active().grid);
    let (start, end) = match kind {
        SpanKind::Word => word(lines, point, word_chars),
        SpanKind::Line => line(lines, point),
    };
    Ok(TextRange {
        start: to_position(screens, start)?,
        end: to_position(screens, end)?,
    })
}

/// What a character is for word selection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Class {
    Blank,
    Word,
    /// Punctuation: each character is a class of its own.
    Other(char),
}

/// The class of `c`: a word character is alphanumeric or listed in `word_chars`.
#[must_use]
fn class(c: char, word_chars: &str) -> Class {
    if c == ' ' {
        Class::Blank
    } else if c.is_alphanumeric() || word_chars.contains(c) {
        Class::Word
    } else {
        Class::Other(c)
    }
}

/// A character of text: the cells it covers and its class.
#[derive(Clone, Copy)]
struct Glyph {
    first: Point,
    last: Point,
    class: Class,
}

/// Moves between glyphs across soft wraps, never across a hard break.
struct Walker<'a> {
    lines: Lines<'a>,
    word_chars: &'a str,
}

impl Walker<'_> {
    /// The glyph covering `at`; `None` on a leading spacer, which is not text.
    fn glyph(&self, at: Point) -> Option<Glyph> {
        let row = self.lines.row(at.row)?;
        let cell = row.cells().get(usize::from(at.col))?;
        let (first, last) = match cell.kind() {
            CellKind::Narrow => (at.col, at.col),
            CellKind::Wide => (at.col, at.col + 1),
            CellKind::Spacer => (at.col.saturating_sub(1), at.col),
            CellKind::LeadingSpacer => return None,
        };
        let ch = row.cells().get(usize::from(first))?.ch();
        Some(Glyph {
            first: Point {
                row: at.row,
                col: first,
            },
            last: Point {
                row: at.row,
                col: last,
            },
            class: class(ch, self.word_chars),
        })
    }

    /// The glyph before `glyph`, skipping leading spacers.
    fn before(&self, glyph: &Glyph) -> Option<Glyph> {
        let mut at = glyph.first;
        loop {
            at = if at.col > 0 {
                Point {
                    col: at.col - 1,
                    ..at
                }
            } else if at.row > self.lines.top() && self.lines.row(at.row - 1)?.wraps() {
                Point {
                    row: at.row - 1,
                    col: self.lines.cols().checked_sub(1)?,
                }
            } else {
                return None;
            };
            if let Some(found) = self.glyph(at) {
                return Some(found);
            }
        }
    }

    /// The glyph after `glyph`, skipping leading spacers.
    fn after(&self, glyph: &Glyph) -> Option<Glyph> {
        let mut at = glyph.last;
        loop {
            at = if at.col + 1 < self.lines.cols() {
                Point {
                    col: at.col + 1,
                    ..at
                }
            } else if at.row < self.lines.bottom() && self.lines.row(at.row)?.wraps() {
                Point {
                    row: at.row + 1,
                    col: 0,
                }
            } else {
                return None;
            };
            if let Some(found) = self.glyph(at) {
                return Some(found);
            }
        }
    }
}

/// The first and last cell of the run of glyphs sharing `at`'s class. An `at` on a leading spacer stands for the
/// glyph that follows it.
fn word(lines: Lines<'_>, at: Point, word_chars: &str) -> (Point, Point) {
    let walker = Walker { lines, word_chars };
    let Some(glyph) = walker.glyph(at).or_else(|| {
        let next = Glyph {
            first: at,
            last: at,
            class: Class::Blank,
        };
        walker.after(&next)
    }) else {
        return (at, at);
    };
    let mut first = glyph;
    while let Some(previous) = walker.before(&first).filter(|g| g.class == glyph.class) {
        first = previous;
    }
    let mut last = glyph;
    while let Some(next) = walker.after(&last).filter(|g| g.class == glyph.class) {
        last = next;
    }
    (first.first, last.last)
}

/// The whole logical line holding `at`.
fn line(lines: Lines<'_>, at: Point) -> (Point, Point) {
    let rows = lines.logical(at.row);
    (
        Point {
            row: *rows.start(),
            col: 0,
        },
        Point {
            row: *rows.end(),
            col: lines.cols().saturating_sub(1),
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classes() {
        assert_eq!(class(' ', ""), Class::Blank);
        for c in ['a', '9', 'é', '世'] {
            assert_eq!(class(c, ""), Class::Word, "{c}");
        }
        assert_eq!(class('_', ""), Class::Other('_'));
        assert_eq!(class('_', "_-"), Class::Word);
        assert_eq!(class('(', ""), Class::Other('('));
    }
}
