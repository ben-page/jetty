//! Read-only questions about the text a terminal holds: extraction, search, spans and shell marks.

mod line_text;
mod lines;
mod links;
mod marks;
mod search;
mod spans;
mod text;

pub use line_text::LineText;
pub use links::LinkAt;
pub use search::{CaseMode, PatternKind, RangeStep, Search, SearchError, SearchStep};
pub use spans::SpanKind;
pub use text::{TextProgress, TextShape};

pub(crate) use line_text::line_text;
pub(crate) use links::link_at;
pub(crate) use marks::{command_output, cwd_at, prompt};
pub(crate) use search::search;
pub(crate) use search::search_range;
pub(crate) use spans::span;
pub(crate) use text::text;

use crate::grid::{Point, Position};
use crate::state::Screens;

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

/// Where `position` is on the active screen now.
fn active_point(screens: &Screens, position: Position) -> Result<Point, QueryError> {
    if position.screen() != screens.kind() {
        return Err(QueryError::OtherScreen);
    }
    screens.locate(position).ok_or(QueryError::Stale)
}

/// The position of `point` on the active screen.
fn to_position(screens: &Screens, point: Point) -> Result<Position, QueryError> {
    screens.position_at(point).ok_or(QueryError::Stale)
}
