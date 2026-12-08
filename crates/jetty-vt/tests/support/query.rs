//! Helpers for the query tests: build a terminal, feed it, name positions and loop over resumable queries.
//! Included with `#[path = "support/query.rs"] mod support;`.
#![allow(
    dead_code,
    clippy::expect_used,
    reason = "each query test file uses some of the helpers; the helpers fail the test on a bad fixture"
)]

use std::time::Instant;

use jetty_vt::{
    CaseMode, Config, Direction, PatternKind, Point, Position, QueryError, Search, SearchStep,
    Size, Terminal, TextProgress, TextRange, TextShape,
};

/// A terminal of `cols` by `rows` keeping `scrollback` rows of history.
pub fn term(cols: u16, rows: u16, scrollback: usize) -> Terminal {
    let mut config = Config::new(Size::new(cols, rows));
    config.scrollback = scrollback;
    Terminal::new(config)
}

/// Feeds `bytes`, discarding the events.
pub fn feed(t: &mut Terminal, bytes: &[u8]) {
    t.feed(bytes, Instant::now(), &mut Vec::new());
}

/// The position of the cell at (`row`, `col`).
pub fn p(t: &Terminal, row: i64, col: u16) -> Position {
    t.position_at(Point { row, col })
        .expect("the point is on the grid")
}

/// Where `position` is now, as (row, column).
pub fn at(t: &Terminal, position: Position) -> (i64, u16) {
    let point = t.locate(position).expect("the position is still held");
    (point.row, point.col)
}

/// Both ends of `r` as (row, column).
pub fn range(t: &Terminal, r: TextRange) -> ((i64, u16), (i64, u16)) {
    (at(t, r.start), at(t, r.end))
}

/// All the text from `from` to `to`, extracted 64 rows at a time.
pub fn text_all(
    t: &Terminal,
    from: Position,
    to: Position,
    shape: TextShape,
) -> Result<String, QueryError> {
    let mut out = String::new();
    let (mut from, mut to) = (from, to);
    while let TextProgress::More { from: f, to: u } = t.text(from, to, shape, 64, &mut out)? {
        (from, to) = (f, u);
    }
    Ok(out)
}

/// The first match of `pattern` from `from` in `direction`, searched 64 rows at a time.
pub fn find(
    t: &Terminal,
    pattern: &str,
    kind: PatternKind,
    case: CaseMode,
    from: (i64, u16),
    direction: Direction,
) -> Option<((i64, u16), (i64, u16))> {
    let search = Search::new(pattern, kind, case).expect("the pattern compiles");
    let mut from = p(t, from.0, from.1);
    loop {
        match t
            .search(&search, from, direction, 64)
            .expect("from is held")
        {
            SearchStep::Found(r) => return Some(range(t, r)),
            SearchStep::NotFound => return None,
            SearchStep::More(next) => from = next,
        }
    }
}
