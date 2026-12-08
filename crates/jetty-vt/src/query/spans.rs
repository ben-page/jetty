//! Words and lines around a position.

use super::{QueryError, TextRange};
use crate::grid::Position;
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

/// The span of `kind` around `at`; `word_chars` are the punctuation characters that belong to words. Body: plan 06.
pub(crate) fn span(
    _screens: &Screens,
    _at: Position,
    _kind: SpanKind,
    _word_chars: &str,
) -> Result<TextRange, QueryError> {
    Err(QueryError::Stale)
}
