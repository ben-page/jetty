//! Read-only questions about the text a terminal holds: extraction, search, spans and shell marks.

mod marks;
mod search;
mod spans;
mod text;

pub use search::{CaseMode, PatternKind, Search, SearchError, SearchStep};
pub use spans::SpanKind;
pub use text::{TextProgress, TextShape};

pub(crate) use marks::{command_output, prompt};
pub(crate) use search::search;
pub(crate) use spans::span;
pub(crate) use text::text;

use crate::grid::Position;

/// Which way a search or a prompt lookup goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    /// Toward newer text.
    Forward,
    /// Toward older text.
    Backward,
}

/// A stretch of text, both ends included.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TextRange {
    /// The first position.
    pub start: Position,
    /// The last position.
    pub end: Position,
}

/// Why a query could not be answered.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum QueryError {
    /// The position's text has scrolled out of the scrollback.
    #[error("the position names text that is no longer held")]
    Stale,
    /// The position belongs to the screen that is not active.
    #[error("the position is on the other screen")]
    OtherScreen,
}
