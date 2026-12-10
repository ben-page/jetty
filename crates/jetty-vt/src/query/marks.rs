//! Navigating the shell marks.

use std::sync::Arc;

use super::lines::Lines;
use super::{Direction, QueryError, TextRange, active_point, to_position};
use crate::grid::{MarkKinds, Point, Position};
use crate::state::Screens;

/// The start of the prompt nearest `from` in `direction`, strictly after or before `from`'s row.
pub(crate) fn prompt(
    screens: &Screens,
    from: Position,
    direction: Direction,
) -> Result<Option<Position>, QueryError> {
    let from = active_point(screens, from)?;
    let lines = Lines::new(&screens.active().grid);
    let found = match direction {
        Direction::Forward => {
            (from.row + 1..=lines.bottom()).find(|&row| has_mark(lines, row, MarkKinds::PROMPT))
        }
        Direction::Backward => (lines.top()..from.row)
            .rev()
            .find(|&row| has_mark(lines, row, MarkKinds::PROMPT)),
    };
    found
        .map(|row| to_position(screens, Point { row, col: 0 }))
        .transpose()
}

/// The output of the command whose prompt is the nearest at or above `at`.
///
/// It runs from the first row with an output mark to the row before the next prompt, or to the cursor's row
/// while the command is still running.
pub(crate) fn command_output(
    screens: &Screens,
    at: Position,
) -> Result<Option<TextRange>, QueryError> {
    let at = active_point(screens, at)?;
    let screen = screens.active();
    let lines = Lines::new(&screen.grid);
    let Some(prompt) = (lines.top()..=at.row)
        .rev()
        .find(|&row| has_mark(lines, row, MarkKinds::PROMPT))
    else {
        return Ok(None);
    };
    let next = (prompt + 1..=lines.bottom()).find(|&row| has_mark(lines, row, MarkKinds::PROMPT));
    let limit = next.unwrap_or(lines.bottom() + 1);
    let Some(start) = (prompt..limit).find(|&row| has_mark(lines, row, MarkKinds::OUTPUT)) else {
        return Ok(None);
    };
    let end = next.map_or(i64::from(screen.cursor.row()), |next| next - 1);
    if end < start {
        return Ok(None);
    }
    Ok(Some(TextRange {
        start: to_position(screens, Point { row: start, col: 0 })?,
        end: to_position(
            screens,
            Point {
                row: end,
                col: lines.cols() - 1,
            },
        )?,
    }))
}

fn has_mark(lines: Lines<'_>, row: i64, kind: MarkKinds) -> bool {
    lines.row(row).is_some_and(|row| row.marks().contains(kind))
}

/// The most rows [`cwd_at`] looks at, `at`'s own included: it runs under the terminal's lock.
const CWD_REACH_ROWS: i64 = 10_000;

/// The working folder (the raw OSC 7 payload) stored on the nearest marked row at or above `at` that has one.
///
/// The nearest row with a shell mark answers, even when it stored no folder (the shell's OSC 7 was empty or too
/// long): then the answer is `None`, never an older mark's folder. The walk looks at most [`CWD_REACH_ROWS`] rows
/// up (no mark there answers `None`) and allocates nothing.
pub(crate) fn cwd_at(screens: &Screens, at: Position) -> Result<Option<Arc<[u8]>>, QueryError> {
    let at = active_point(screens, at)?;
    let lines = Lines::new(&screens.active().grid);
    let first = lines.top().max(at.row.saturating_sub(CWD_REACH_ROWS - 1));
    let marked = (first..=at.row)
        .rev()
        .find_map(|row| lines.row(row).filter(|row| !row.marks().is_empty()));
    Ok(marked.and_then(|row| row.cwd().cloned()))
}
