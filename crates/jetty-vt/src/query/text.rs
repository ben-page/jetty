//! Extracting text between two positions.

use super::QueryError;
use crate::grid::Position;
use crate::state::Screens;

/// How extracted text is laid out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextShape {
    /// Everything from the start to the end, as a stream of lines.
    Stream,
    /// The rectangle with the two positions as corners.
    Block,
}

/// How far an extraction got.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextProgress {
    /// The whole range was extracted.
    Done,
    /// The row budget ran out; call again from this position.
    More(Position),
}

/// Appends the text from `from` to `to` to `out`, visiting at most `budget` rows. Body: plan 06.
#[expect(clippy::unnecessary_wraps, reason = "body: plan 06")]
pub(crate) fn text(
    _screens: &Screens,
    _from: Position,
    _to: Position,
    _shape: TextShape,
    _budget: usize,
    _out: &mut String,
) -> Result<TextProgress, QueryError> {
    Ok(TextProgress::Done)
}
