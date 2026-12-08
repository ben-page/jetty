//! Questions about the text a terminal holds, in the wire's positions and in chunks.
//!
//! A query visits a bounded number of rows per call and returns [`Chunk::More`] when the budget ran out, so the
//! caller can drop the terminal's lock between chunks.

use jetty_protocol::{Direction, Pos, PosRange, SearchQuery, SpanKind};
use jetty_vt::{Point, SearchStep, TextProgress, TextShape};

use crate::term::TermState;
use crate::wire::{self, from_wire, span_kind, to_wire};

/// How far a chunked query got.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[must_use]
pub enum Chunk<T> {
    /// The query finished.
    Done(T),
    /// The budget ran out. Call again from this position.
    ///
    /// A text query resumes as `PosRange::new(position, end)` with `end` the later of the original range's
    /// endpoints, and the same `block`; a search resumes with the position as its `from`.
    More(Pos),
}

/// Why a position could not be answered.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum QueryError {
    /// The position names text that is no longer held (or never was).
    #[error("the position names text that is no longer held")]
    Gone,
    /// The position is on the screen that is not active.
    #[error("the position is on the other screen")]
    OtherScreen,
}

impl From<jetty_vt::QueryError> for QueryError {
    fn from(err: jetty_vt::QueryError) -> Self {
        match err {
            jetty_vt::QueryError::OtherScreen => Self::OtherScreen,
            _ => Self::Gone,
        }
    }
}

/// Why a search could not be built.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum SearchError {
    /// The pattern does not compile.
    #[error("invalid pattern: {0}")]
    Pattern(String),
}

/// A compiled search and the direction it runs, ready for [`TermState::search_chunk`].
#[derive(Debug)]
pub struct Search {
    inner: jetty_vt::Search,
    direction: jetty_vt::Direction,
}

impl Search {
    /// Compiles the pattern of `query`.
    ///
    /// # Errors
    ///
    /// [`SearchError::Pattern`] when a regular expression does not compile.
    pub fn new(query: &SearchQuery) -> Result<Self, SearchError> {
        let inner = jetty_vt::Search::new(
            &query.pattern,
            wire::pattern_kind(query.kind),
            wire::case_mode(query.case),
        )
        .map_err(|err| match err {
            jetty_vt::SearchError::Pattern(why) => SearchError::Pattern(why),
            other => SearchError::Pattern(other.to_string()),
        })?;
        Ok(Self {
            inner,
            direction: wire::direction(query.direction),
        })
    }
}

/// A compiled search read forward from a range's start, as [`TermState::matches_chunk`] needs it, with the
/// backward twin that finds a match starting exactly at the range's start.
///
/// The query's `from` and `direction` are ignored.
#[derive(Debug)]
pub struct VisibleSearch {
    forward: Search,
    backward: Search,
}

impl VisibleSearch {
    /// Compiles the pattern of `query` for both directions.
    ///
    /// # Errors
    ///
    /// [`SearchError::Pattern`] when a regular expression does not compile.
    pub fn new(query: &SearchQuery) -> Result<Self, SearchError> {
        let mut query = query.clone();
        query.direction = Direction::Forward;
        let forward = Search::new(&query)?;
        query.direction = Direction::Backward;
        Ok(Self {
            forward,
            backward: Search::new(&query)?,
        })
    }
}

fn range_of(range: jetty_vt::TextRange) -> PosRange {
    PosRange::new(to_wire(range.start), to_wire(range.end))
}

impl TermState {
    /// Fills `out` (cleared first) with the position of every viewport row's first cell, top first: exactly one
    /// per row. A row the engine cannot name takes the previous row's position.
    pub fn row_starts(&self, out: &mut Vec<Pos>) {
        out.clear();
        let offset = i64::try_from(self.term.viewport_offset()).unwrap_or(i64::MAX);
        let rows = self.term.size().rows();
        for r in 0..rows {
            let point = Point {
                row: i64::from(r) - offset,
                col: 0,
            };
            let start = self
                .term
                .position_at(point)
                .map(to_wire)
                .or_else(|| out.last().copied())
                .unwrap_or_else(|| self.oldest());
            out.push(start);
        }
    }

    /// The position of the oldest row held: history's first row, or the top row with no history.
    #[must_use]
    pub fn oldest(&self) -> Pos {
        let history = i64::try_from(self.term.grid().history().len()).unwrap_or(i64::MAX);
        [-history, 0]
            .into_iter()
            .find_map(|row| self.term.position_at(Point { row, col: 0 }))
            .map_or_else(Pos::default, to_wire)
    }

    /// The position of a live-relative `(line, col)` (0 is the top row of the live screen, history is negative),
    /// clamped to the text held. `None` when the engine names no position there.
    #[must_use]
    pub fn position_at_line(&self, line: i32, col: u16) -> Option<Pos> {
        let history = i64::try_from(self.term.grid().history().len()).unwrap_or(i64::MAX);
        let size = self.term.size();
        let row = i64::from(line).clamp(-history, i64::from(size.rows()) - 1);
        let col = col.min(size.cols().saturating_sub(1));
        self.term.position_at(Point { row, col }).map(to_wire)
    }

    /// Appends the text of `range` to `out`, visiting at most `budget` rows. The range may be given in either
    /// order; an end past its logical line reads to the line's end. To continue after [`Chunk::More`], call again
    /// with the range from that position to the later endpoint.
    ///
    /// # Errors
    ///
    /// [`QueryError`] when an endpoint is gone or on the other screen.
    pub fn text_chunk(
        &self,
        range: PosRange,
        block: bool,
        budget: usize,
        out: &mut String,
    ) -> Result<Chunk<()>, QueryError> {
        let shape = if block {
            TextShape::Block
        } else {
            TextShape::Stream
        };
        let progress = self.term.text(
            from_wire(range.start),
            from_wire(range.end),
            shape,
            budget,
            out,
        )?;
        Ok(match progress {
            TextProgress::More { from, .. } => Chunk::More(to_wire(from)),
            TextProgress::Done => Chunk::Done(()),
        })
    }

    /// Looks for the next match of `search` from `from` in its direction, visiting at most `budget` rows.
    ///
    /// # Errors
    ///
    /// [`QueryError`] when `from` is gone or on the other screen.
    pub fn search_chunk(
        &self,
        search: &Search,
        from: Pos,
        budget: usize,
    ) -> Result<Chunk<Option<PosRange>>, QueryError> {
        let step = self
            .term
            .search(&search.inner, from_wire(from), search.direction, budget)?;
        Ok(match step {
            SearchStep::Found(range) => Chunk::Done(Some(range_of(range))),
            SearchStep::More(at) => Chunk::More(to_wire(at)),
            SearchStep::NotFound => Chunk::Done(None),
        })
    }

    /// The match that starts exactly at `at`, if any. Looks at the logical line holding `at` and at most one
    /// neighbour, so it costs a line, never the scrollback.
    ///
    /// The engine finds a match that starts strictly after (forward) or before (backward) a cell, and names a
    /// wide character by its first cell, so the probe needs a cell strictly on the far side of `at`'s character:
    /// - with a cell before `at` in its line, search forward from it (correct for any width, and for a match on the
    ///   line's last cell, which has no cell after it);
    /// - at the first cell of a line, search forward from the end of the previous line, when it is held;
    /// - at the first cell of the oldest line held, search backward from the next cell, or the one after it
    ///   when `at` is a wide character. This cannot see a match when the terminal is so narrow that no cell
    ///   follows the character (one column, or two for a wide character).
    ///
    /// # Errors
    ///
    /// [`QueryError`] when `at` is gone or on the other screen.
    pub fn match_at(
        &self,
        search: &VisibleSearch,
        at: Pos,
    ) -> Result<Option<PosRange>, QueryError> {
        let first_after = |from: Pos| -> Result<Option<PosRange>, QueryError> {
            Ok(match self.search_chunk(&search.forward, from, 1)? {
                Chunk::Done(found) => found,
                Chunk::More(_) => None,
            })
        };
        let starts_at = |found: Option<PosRange>| found.filter(|m| m.start == at);
        if let Some(before) = at.offset.checked_sub(1) {
            return first_after(Pos::new(at.screen, at.line, before)).map(starts_at);
        }
        if let Some(line) = at.line.checked_sub(1)
            && let Ok(found) = first_after(Pos::new(at.screen, line, u32::MAX))
        {
            return Ok(starts_at(found));
        }
        for step in 1..=2 {
            let past = Pos::new(at.screen, at.line, step);
            let found = match self.search_chunk(&search.backward, past, 1)? {
                Chunk::Done(found) => found,
                Chunk::More(_) => None,
            };
            if let Some(found) = starts_at(found) {
                return Ok(Some(found));
            }
        }
        Ok(None)
    }

    /// Appends to `out` the matches of `search` that start after `from` and no later than `end`, visiting at
    /// most `budget` rows, and stops once `out` holds `cap` matches. Matches do not overlap (the engine tiles each line from its start). Done when the matches
    /// are past `end`; otherwise call again from the position in [`Chunk::More`].
    ///
    /// # Errors
    ///
    /// [`QueryError`] when `from` is gone or on the other screen.
    pub fn matches_chunk(
        &self,
        search: &VisibleSearch,
        from: Pos,
        end: Pos,
        cap: usize,
        budget: usize,
        out: &mut Vec<PosRange>,
    ) -> Result<Chunk<()>, QueryError> {
        if out.len() >= cap {
            return Ok(Chunk::Done(()));
        }
        Ok(match self.search_chunk(&search.forward, from, budget)? {
            Chunk::Done(Some(found)) if found.start <= end => {
                out.push(found);
                if out.len() >= cap {
                    Chunk::Done(())
                } else {
                    Chunk::More(found.start)
                }
            }
            Chunk::More(next) if next <= end => Chunk::More(next),
            _ => Chunk::Done(()),
        })
    }

    /// The word or line around `at`; `word_chars` are the punctuation characters that belong to words.
    ///
    /// # Errors
    ///
    /// [`QueryError`] when `at` is gone or on the other screen.
    pub fn span(&self, at: Pos, kind: SpanKind, word_chars: &str) -> Result<PosRange, QueryError> {
        let range = self.term.span(from_wire(at), span_kind(kind), word_chars)?;
        Ok(range_of(range))
    }
}
