//! Search requests and their answers.

use crate::positions::{Pos, PosRange};
use serde::{Deserialize, Serialize};

/// How a search pattern is read.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum PatternKind {
    /// The pattern is the text to find.
    #[default]
    Literal,
    /// The pattern is a regular expression.
    Regex,
}

/// Whether letter case matters to a search.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum CaseMode {
    /// Case matters.
    Sensitive,
    /// Case does not matter.
    Insensitive,
    /// Case matters only when the pattern has an upper-case letter.
    #[default]
    Smart,
}

/// Which way a search runs from its starting position.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum Direction {
    /// Toward newer text.
    Forward,
    /// Toward older text.
    #[default]
    Backward,
}

/// A search over a terminal's text.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct SearchQuery {
    /// The pattern (at most `MAX_SEARCH_PATTERN` bytes).
    pub pattern: String,
    /// How `pattern` is read.
    pub kind: PatternKind,
    /// Whether case matters.
    pub case: CaseMode,
    /// Where the search starts; a match begins after it going forward and before it going backward.
    pub from: Pos,
    /// Which way to search.
    pub direction: Direction,
}

impl SearchQuery {
    /// A literal, smart-case, backward search for `pattern` from `from`.
    #[must_use]
    pub fn new(pattern: String, from: Pos) -> Self {
        Self {
            pattern,
            kind: PatternKind::default(),
            case: CaseMode::default(),
            from,
            direction: Direction::default(),
        }
    }
}

/// The answer to a search.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum SearchOutcome {
    /// The next match.
    Found(PosRange),
    /// Nothing matches.
    #[default]
    NotFound,
    /// The query's `from` names text the terminal no longer holds.
    Gone,
    /// The pattern is not valid; the message says why (at most `MAX_SEARCH_ERROR` bytes).
    BadPattern(String),
}
