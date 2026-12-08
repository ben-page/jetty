//! Searching the text.

use super::{Direction, QueryError, TextRange};
use crate::grid::Position;
use crate::state::Screens;

/// How a pattern is read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PatternKind {
    /// The pattern is the text to find.
    Literal,
    /// The pattern is a regular expression.
    Regex,
}

/// Whether letter case matters.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CaseMode {
    /// Case matters.
    Sensitive,
    /// Case never matters.
    Insensitive,
    /// Case matters only when the pattern has an uppercase letter.
    Smart,
}

/// Why a pattern was rejected.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum SearchError {
    /// The pattern does not compile.
    #[error("invalid pattern: {0}")]
    Pattern(String),
}

/// A compiled search. Cheap to keep and reuse across calls to `Terminal::search`.
#[derive(Debug)]
pub struct Search {
    #[expect(dead_code, reason = "body: plan 06")]
    pattern: String,
    #[expect(dead_code, reason = "body: plan 06")]
    kind: PatternKind,
    #[expect(dead_code, reason = "body: plan 06")]
    case: CaseMode,
}

impl Search {
    /// Prepares a search for `pattern`.
    ///
    /// # Errors
    ///
    /// [`SearchError::Pattern`] when a regular expression does not compile.
    pub fn new(pattern: &str, kind: PatternKind, case: CaseMode) -> Result<Search, SearchError> {
        Ok(Search {
            pattern: pattern.to_owned(),
            kind,
            case,
        })
    }
}

/// How far a search got.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SearchStep {
    /// The first match.
    Found(TextRange),
    /// There is no match in the direction searched.
    NotFound,
    /// The row budget ran out; call again from this position.
    More(Position),
}

/// Looks for `search` from `from`, visiting at most `budget` rows. Body: plan 06.
#[expect(clippy::unnecessary_wraps, reason = "body: plan 06")]
pub(crate) fn search(
    _screens: &Screens,
    _search: &Search,
    _from: Position,
    _direction: Direction,
    _budget: usize,
) -> Result<SearchStep, QueryError> {
    Ok(SearchStep::NotFound)
}
