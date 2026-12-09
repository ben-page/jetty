//! The OSC 8 link at a position and the ranges it covers.

use super::lines::{Lines, head};
use super::{QueryError, TextRange, active_point, to_position};
use crate::grid::{Cell, CellKind, LinkId, Point, Position, Styles};
use crate::state::State;

/// The OSC 8 link at a position: its URI and the text it covers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinkAt<'a> {
    /// The URI the program gave.
    pub uri: &'a str,
    /// The text to highlight, in text order: the run holding the position and, for a link with an `id`, the other
    /// runs of the same link in the viewport.
    pub ranges: Vec<TextRange>,
}

/// A run of cells carrying one link: its first and last cell.
type Run = (Point, Point);

/// The most rows the run holding the position is followed before and after the queried row: the plan's detection
/// bound. The query runs under the terminal lock, so a link wrapped through the whole scrollback must not make every
/// hover walk it; the highlight is cut there.
const MAX_RUN_ROWS: i64 = 16;

/// The link at `at`, if its cell carries one.
///
/// The run holding `at` is followed through soft wraps, at most [`MAX_RUN_ROWS`] rows each way. Other runs are
/// looked for only when the link has an `id`, and only in the viewport's rows, so that scan is bounded by the screen
/// size.
pub(crate) fn link_at(state: &State, at: Position) -> Result<Option<LinkAt<'_>>, QueryError> {
    let screens = &state.screens;
    let point = active_point(screens, at)?;
    let grid = &screens.active().grid;
    let carrier = Carrier {
        lines: Lines::new(grid),
        styles: &state.styles,
    };
    let Some(row) = carrier.lines.row(point.row) else {
        return Ok(None);
    };
    // A spacer answers for its wide character.
    let point = Point {
        col: u16::try_from(head(row, usize::from(point.col))).unwrap_or(point.col),
        ..point
    };
    let Some(id) = carrier.cell(point).and_then(|cell| carrier.link_of(cell)) else {
        return Ok(None);
    };
    let Some(link) = state.links.get(id) else {
        return Ok(None);
    };
    let run = carrier.run_around(point, id);
    let mut runs = Vec::new();
    if link.has_id() {
        let offset = i64::try_from(state.viewport.offset(grid)).unwrap_or(i64::MAX);
        let top = offset.saturating_neg();
        let bottom = top.saturating_add(i64::from(grid.size().rows()) - 1);
        carrier.runs_in(top, bottom, id, &mut runs);
        runs.retain(|&(start, end)| end < run.0 || run.1 < start);
    }
    runs.push(run);
    runs.sort_unstable();
    let ranges = runs
        .into_iter()
        .map(|(start, end)| {
            Ok(TextRange {
                start: to_position(screens, start)?,
                end: to_position(screens, end)?,
            })
        })
        .collect::<Result<_, QueryError>>()?;
    Ok(Some(LinkAt {
        uri: link.uri(),
        ranges,
    }))
}

/// Whether a cell belongs to a link's run.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Belongs {
    Yes,
    No,
    /// The blank left at a row's end when a wide character wrapped: it neither extends nor ends a run.
    Skip,
}

/// Reads which cells carry which link.
struct Carrier<'a> {
    lines: Lines<'a>,
    styles: &'a Styles,
}

impl Carrier<'_> {
    fn cell(&self, at: Point) -> Option<Cell> {
        self.lines
            .row(at.row)?
            .cells()
            .get(usize::from(at.col))
            .copied()
    }

    /// The link `cell` carries; a leading spacer carries none.
    fn link_of(&self, cell: Cell) -> Option<LinkId> {
        if cell.kind() == CellKind::LeadingSpacer {
            return None;
        }
        self.styles.get(cell.style()).link
    }

    fn belongs(&self, cell: Cell, id: LinkId) -> Belongs {
        if cell.kind() == CellKind::LeadingSpacer {
            Belongs::Skip
        } else if self.styles.get(cell.style()).link == Some(id) {
            Belongs::Yes
        } else {
            Belongs::No
        }
    }

    /// The first and last cell of the run of `id` holding `at`, followed through soft wraps no further than
    /// [`MAX_RUN_ROWS`] rows from `at`.
    fn run_around(&self, at: Point, id: LinkId) -> Run {
        let rows = at.row.saturating_sub(MAX_RUN_ROWS)..=at.row.saturating_add(MAX_RUN_ROWS);
        let walk = |step: &dyn Fn(Point) -> Option<Point>| {
            let (mut edge, mut cursor) = (at, at);
            while let Some(next) = step(cursor).filter(|next| rows.contains(&next.row)) {
                match self.cell(next).map(|cell| self.belongs(cell, id)) {
                    Some(Belongs::Yes) => edge = next,
                    Some(Belongs::Skip) => {}
                    Some(Belongs::No) | None => break,
                }
                cursor = next;
            }
            edge
        };
        (walk(&|p| self.before(p)), walk(&|p| self.after(p)))
    }

    /// The cell before `at` in its logical line: across a soft wrap, never across a hard break.
    fn before(&self, at: Point) -> Option<Point> {
        if at.col > 0 {
            return Some(Point {
                col: at.col - 1,
                ..at
            });
        }
        let above = at.row - 1;
        (above >= self.lines.top() && self.lines.row(above)?.wraps()).then(|| Point {
            row: above,
            col: self.lines.cols().saturating_sub(1),
        })
    }

    /// The cell after `at` in its logical line: across a soft wrap, never across a hard break.
    fn after(&self, at: Point) -> Option<Point> {
        if at.col + 1 < self.lines.cols() {
            return Some(Point {
                col: at.col + 1,
                ..at
            });
        }
        (at.row < self.lines.bottom() && self.lines.row(at.row)?.wraps()).then_some(Point {
            row: at.row + 1,
            col: 0,
        })
    }

    /// Appends to `out` every run of `id` within rows `top..=bottom`, in text order. A run reaching past those rows
    /// is cut at them.
    fn runs_in(&self, top: i64, bottom: i64, id: LinkId, out: &mut Vec<Run>) {
        let mut current: Option<Run> = None;
        for row_index in top.max(self.lines.top())..=bottom.min(self.lines.bottom()) {
            let Some(row) = self.lines.row(row_index) else {
                continue;
            };
            for (col, cell) in (0u16..).zip(row.cells()) {
                let at = Point {
                    row: row_index,
                    col,
                };
                match self.belongs(*cell, id) {
                    Belongs::Yes => {
                        current = Some(current.map_or((at, at), |(start, _)| (start, at)));
                    }
                    Belongs::Skip => {}
                    Belongs::No => out.extend(current.take()),
                }
            }
            if !row.wraps() {
                out.extend(current.take());
            }
        }
        out.extend(current.take());
    }
}
