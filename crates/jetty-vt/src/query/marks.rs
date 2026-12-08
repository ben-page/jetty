//! Navigating the shell marks.

use super::{Direction, QueryError, TextRange};
use crate::grid::Position;
use crate::state::Screens;

/// The start of the prompt nearest `from` in `direction`. Body: plan 06.
#[expect(clippy::unnecessary_wraps, reason = "body: plan 06")]
pub(crate) fn prompt(
    _screens: &Screens,
    _from: Position,
    _direction: Direction,
) -> Result<Option<Position>, QueryError> {
    Ok(None)
}

/// The output of the command that holds `at`. Body: plan 06.
#[expect(clippy::unnecessary_wraps, reason = "body: plan 06")]
pub(crate) fn command_output(
    _screens: &Screens,
    _at: Position,
) -> Result<Option<TextRange>, QueryError> {
    Ok(None)
}
