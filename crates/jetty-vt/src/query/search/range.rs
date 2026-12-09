//! Collecting every match that starts in a range, one pass per logical line, a bounded number of rows at a time.

use std::ops::ControlFlow;

use super::Search;
use super::driver::rows_in;
use super::matcher::Matcher;
use crate::grid::{Point, Position};
use crate::query::lines::{Lines, head};
use crate::query::{QueryError, TextRange, active_point, to_position};
use crate::state::Screens;

/// How far a range search got.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RangeStep {
    /// Every match starting in the range was collected, or the cap was reached.
    Done,
    /// The row budget ran out; call again from this position with the same end, cap and `out`.
    ///
    /// The position is the first cell of the next logical line, so a match starting there is collected by the next
    /// call.
    More(Position),
}

/// Appends to `out` every match of `search` that starts from `from` to `to`, both included, in text order, and
/// stops once `out` holds `cap` matches. A `from` on a wide character's spacer starts at the character.
///
/// Matches are leftmost-first and non-overlapping, tiled from the start of each logical line as `search` tiles
/// them, so a match that starts before `from` and covers it is left out. Each logical line is tiled once: the line
/// holding `from` always, then whole lines until `budget` rows (0 behaves as 1) were visited.
pub(crate) fn search_range(
    screens: &Screens,
    search: &Search,
    from: Position,
    to: Position,
    cap: usize,
    budget: usize,
    out: &mut Vec<TextRange>,
) -> Result<RangeStep, QueryError> {
    let from = active_point(screens, from)?;
    let to = active_point(screens, to)?;
    if out.len() >= cap {
        return Ok(RangeStep::Done);
    }
    let lines = Lines::new(&screens.active().grid);
    let col = lines.row(from.row).map_or(from.col, |row| {
        u16::try_from(head(row, usize::from(from.col))).unwrap_or(from.col)
    });
    let (first, last) = ((from.row, col), (to.row, to.col));
    if first > last {
        return Ok(RangeStep::Done);
    }
    let mut matcher = Matcher::new(search);
    let mut line = lines.logical(from.row);
    let mut visited = 0;
    loop {
        let mut stop = false;
        let mut failed = None;
        matcher.for_each(lines, line.clone(), |m| {
            let start = (m.start.row, m.start.col);
            if start < first {
                return ControlFlow::Continue(());
            }
            if start > last {
                stop = true;
                return ControlFlow::Break(());
            }
            match (to_position(screens, m.start), to_position(screens, m.end)) {
                (Ok(start), Ok(end)) => out.push(TextRange { start, end }),
                (Err(err), _) | (_, Err(err)) => {
                    failed = Some(err);
                    return ControlFlow::Break(());
                }
            }
            stop = out.len() >= cap;
            if stop {
                ControlFlow::Break(())
            } else {
                ControlFlow::Continue(())
            }
        });
        if let Some(err) = failed {
            return Err(err);
        }
        let next = line.end() + 1;
        if stop || next > to.row || next > lines.bottom() {
            return Ok(RangeStep::Done);
        }
        visited += rows_in(&line);
        if visited >= budget.max(1) {
            return to_position(screens, Point { row: next, col: 0 }).map(RangeStep::More);
        }
        line = lines.logical(next);
    }
}
