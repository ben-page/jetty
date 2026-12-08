//! Case-format queries answered through jetty-vt's public query API.

use jetty_vt::{
    Direction, PatternKind, Point, Position, QueryError, Search, SearchStep, TextProgress,
    TextRange, TextShape,
};

use super::{JettyVt, QUERY_BUDGET};
use crate::spec::{At, Query, QueryResult};

/// The answer to `query`, or `None` when a position cannot be resolved or the engine reports an error.
pub(super) fn answer(engine: &JettyVt, query: &Query) -> Option<QueryResult> {
    let term = &engine.term;
    let position = |at: &At| -> Option<Position> {
        match at {
            At::Cell(row, col) => term.position_at(Point {
                row: *row,
                col: u16::try_from(*col).unwrap_or(u16::MAX),
            }),
            At::Mark(name) => engine.marks.get(name).copied(),
        }
    };
    let point = |position: Position| {
        term.locate(position)
            .map(|at| (at.row, usize::from(at.col)))
    };
    let range = |range: TextRange| Some(QueryResult::Range(point(range.start)?, point(range.end)?));
    let result: Result<Option<QueryResult>, QueryError> = match query {
        Query::Text { from, to, block } => {
            let shape = if *block {
                TextShape::Block
            } else {
                TextShape::Stream
            };
            let (mut from, mut to) = (position(from)?, position(to)?);
            let mut text = String::new();
            loop {
                match term.text(from, to, shape, QUERY_BUDGET, &mut text) {
                    Ok(TextProgress::More {
                        from: next,
                        to: end,
                    }) => (from, to) = (next, end),
                    Ok(_) => break Ok(Some(QueryResult::Text(text))),
                    Err(error) => break Err(error),
                }
            }
        }
        Query::Search {
            pattern,
            from,
            backward,
            regex,
            case,
        } => {
            let kind = if *regex {
                PatternKind::Regex
            } else {
                PatternKind::Literal
            };
            let search = Search::new(pattern, kind, *case).ok()?;
            let direction = if *backward {
                Direction::Backward
            } else {
                Direction::Forward
            };
            let mut from = position(from)?;
            loop {
                match term.search(&search, from, direction, QUERY_BUDGET) {
                    Ok(SearchStep::More(next)) => from = next,
                    Ok(SearchStep::Found(found)) => break Ok(range(found)),
                    Ok(_) => break Ok(Some(QueryResult::None)),
                    Err(error) => break Err(error),
                }
            }
        }
        Query::Span {
            kind,
            at,
            word_chars,
        } => term.span(position(at)?, *kind, word_chars).map(range),
        Query::Prompt { from, backward } => {
            let direction = if *backward {
                Direction::Backward
            } else {
                Direction::Forward
            };
            term.prompt(position(from)?, direction).map(|found| {
                Some(
                    found
                        .and_then(point)
                        .map_or(QueryResult::None, QueryResult::Point),
                )
            })
        }
        Query::CommandOutput { at } => term
            .command_output(position(at)?)
            .map(|found| Some(found.and_then(range).unwrap_or(QueryResult::None))),
    };
    result.ok().flatten()
}
