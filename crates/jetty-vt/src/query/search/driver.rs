//! Walking logical lines in one direction to find the next match, a bounded number of rows at a time.

use std::ops::{ControlFlow, RangeInclusive};

use super::matcher::{CellMatch, Matcher};
use super::{Search, SearchStep};
use crate::grid::{Point, Position};
use crate::query::lines::{Lines, head};
use crate::query::{Direction, QueryError, TextRange, active_point, to_position};
use crate::state::Screens;

/// Looks for `search` from `from`, visiting at most `budget` rows (0 behaves as 1).
///
/// The match must start after `from` going forward and before it going backward. The logical line holding `from`
/// is always searched; then whole logical lines until `budget` rows of them were searched.
pub(crate) fn search(
    screens: &Screens,
    search: &Search,
    from: Position,
    direction: Direction,
    budget: usize,
) -> Result<SearchStep, QueryError> {
    let from = active_point(screens, from)?;
    let lines = Lines::new(&screens.active().grid);
    let col = lines.row(from.row).map_or(from.col, |row| {
        u16::try_from(head(row, usize::from(from.col))).unwrap_or(from.col)
    });
    let driver = Driver {
        lines,
        direction,
        from: Point { col, ..from },
    };
    let mut matcher = Matcher::new(search);
    match driver.run(&mut matcher, budget.max(1)) {
        Step::Found(m) => Ok(SearchStep::Found(TextRange {
            start: to_position(screens, m.start)?,
            end: to_position(screens, m.end)?,
        })),
        Step::NotFound => Ok(SearchStep::NotFound),
        Step::More(point) => Ok(SearchStep::More(to_position(screens, point)?)),
    }
}

/// How a search over cells ended, before positions are named.
enum Step {
    Found(CellMatch),
    NotFound,
    More(Point),
}

pub(super) fn rows_in(line: &RangeInclusive<i64>) -> usize {
    usize::try_from(line.end() - line.start() + 1).unwrap_or(usize::MAX)
}

/// Walks logical lines away from `from` until one has a match or the budget is spent.
struct Driver<'a> {
    lines: Lines<'a>,
    direction: Direction,
    /// `from`, moved to the cell holding its character.
    from: Point,
}

impl Driver<'_> {
    fn run(&self, matcher: &mut Matcher<'_>, budget: usize) -> Step {
        let mut line = self.lines.logical(self.from.row);
        if !self.nothing_beyond()
            && let Some(m) = self.find_in(matcher, line.clone())
        {
            return Step::Found(m);
        }
        let mut searched = 0;
        while let Some(next) = self.next_line(&line) {
            if let Some(m) = self.find_in(matcher, next.clone()) {
                return Step::Found(m);
            }
            searched += rows_in(&next);
            line = next;
            if searched >= budget {
                return match self.next_line(&line) {
                    Some(_) => Step::More(self.resume_point(&line)),
                    None => Step::NotFound,
                };
            }
        }
        Step::NotFound
    }

    /// Whether `from` is where its line ends in the direction searched.
    fn nothing_beyond(&self) -> bool {
        let line = self.lines.logical(self.from.row);
        match self.direction {
            Direction::Forward => {
                self.from.row == *line.end() && self.from.col == self.lines.cols().saturating_sub(1)
            }
            Direction::Backward => self.from.row == *line.start() && self.from.col == 0,
        }
    }

    /// The logical line after `line` in the direction searched.
    fn next_line(&self, line: &RangeInclusive<i64>) -> Option<RangeInclusive<i64>> {
        match self.direction {
            Direction::Forward => {
                let row = line.end() + 1;
                (row <= self.lines.bottom()).then(|| self.lines.logical(row))
            }
            Direction::Backward => {
                let row = line.start() - 1;
                (row >= self.lines.top()).then(|| self.lines.logical(row))
            }
        }
    }

    /// Where the next call starts after `line` was the last one searched.
    fn resume_point(&self, line: &RangeInclusive<i64>) -> Point {
        match self.direction {
            Direction::Forward => Point {
                row: *line.end(),
                col: self.lines.cols().saturating_sub(1),
            },
            Direction::Backward => Point {
                row: *line.start(),
                col: 0,
            },
        }
    }

    /// The first match of `line` after `from` going forward, the last before it going backward.
    fn find_in(&self, matcher: &mut Matcher<'_>, line: RangeInclusive<i64>) -> Option<CellMatch> {
        let from = (self.from.row, self.from.col);
        let mut found = None;
        matcher.for_each(self.lines, line, |m| {
            let start = (m.start.row, m.start.col);
            match self.direction {
                Direction::Forward if start > from => {
                    found = Some(m);
                    ControlFlow::Break(())
                }
                Direction::Backward if start < from => {
                    found = Some(m);
                    ControlFlow::Continue(())
                }
                Direction::Backward => ControlFlow::Break(()),
                Direction::Forward => ControlFlow::Continue(()),
            }
        });
        found
    }
}
