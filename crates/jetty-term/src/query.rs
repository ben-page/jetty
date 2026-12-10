//! Questions about the text a terminal holds, in the wire's positions and in chunks.
//!
//! A query visits a bounded number of rows per call and returns [`Chunk::More`] when the budget ran out, so the
//! caller can drop the terminal's lock between chunks.

use jetty_core::links::{self, RawLink};
use jetty_protocol::{Pos, PosRange, SearchQuery, SpanKind};
use jetty_vt::{
    CellKind, LineText, Point, Position, RangeStep, SearchStep, TextProgress, TextShape,
};

use crate::events::cwd;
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

/// A compiled search and the direction it runs, ready for [`TermState::search_chunk`] and
/// [`TermState::matches_chunk`] (which ignores the direction).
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

fn range_of(range: jetty_vt::TextRange) -> PosRange {
    PosRange::new(to_wire(range.start), to_wire(range.end))
}

/// The most rows of a logical line the plain-text detector reads around the pointer.
const DETECT_ROWS: usize = 16;
/// The most bytes of a logical line the plain-text detector reads around the pointer.
const DETECT_BYTES: usize = 4096;

/// A link found at a position, before it is resolved to something that can be opened.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RawHit {
    /// The text to highlight, in text order. An OSC 8 link with an `id` may give several; a detected link gives
    /// one range, which runs across rows when the link wraps.
    pub ranges: Vec<PosRange>,
    /// What the text names.
    pub raw: RawLink,
}

impl TermState {
    /// The link at `at`: the OSC 8 link when the cell carries one, else the URL or path the detector finds in
    /// the logical line around `at` (at most 16 rows or 4 KiB). A detected token that touches an end where that
    /// window cut the line is not a link. `scratch` is reused between calls.
    ///
    /// # Errors
    ///
    /// [`QueryError`] when `at` is gone or on the other screen.
    pub fn link_at(&self, at: Pos, scratch: &mut LineText) -> Result<Option<RawHit>, QueryError> {
        let at = from_wire(at);
        if let Some(link) = self.term.link_at(at)? {
            return Ok(Some(RawHit {
                ranges: link.ranges.into_iter().map(range_of).collect(),
                raw: RawLink::Uri(link.uri.to_owned()),
            }));
        }
        let offset = self
            .term
            .line_text(at, DETECT_ROWS, DETECT_BYTES, scratch)?;
        let Some(found) = links::detect(&scratch.text, offset) else {
            return Ok(None);
        };
        // A token that runs to a cut end of the window may go on past it: its prefix or suffix could name
        // something else (a relative path, a parent folder), so it is not a link. The token is tested, not the
        // trimmed range: a cut just after a `.` inside a long URL would otherwise link the URL's prefix.
        if (found.token.start == 0 && scratch.cut_start)
            || (found.token.end == scratch.text.len() && scratch.cut_end)
        {
            return Ok(None);
        }
        // The first cell is the entry at the range's start; the last is the last entry before its end. A wide
        // character has one entry, at its head, so a range ending on one is extended to its spacer column, as
        // `span` ends a wide glyph. An unmapped start or end answers `Ok(None)`.
        let starts = &scratch.starts;
        let first = starts.partition_point(|&(o, _)| o < found.range.start);
        let last = starts.partition_point(|&(o, _)| o < found.range.end);
        let (Some(&(_, start)), Some(&(_, end))) = (
            starts.get(first),
            last.checked_sub(1).and_then(|i| starts.get(i)),
        ) else {
            return Ok(None);
        };
        let end = if self.is_wide_head(end) {
            Position::new(end.screen(), end.line(), end.offset() + 1)
        } else {
            end
        };
        Ok(Some(RawHit {
            ranges: vec![range_of(jetty_vt::TextRange { start, end })],
            raw: RawLink::Text(found.kind),
        }))
    }

    /// Whether the cell at `at` is the first cell of a wide character.
    fn is_wide_head(&self, at: Position) -> bool {
        let Some(point) = self.term.locate(at) else {
            return false;
        };
        let grid = self.term.grid();
        let row = if point.row < 0 {
            let back = usize::try_from(point.row.unsigned_abs()).unwrap_or(usize::MAX);
            grid.history()
                .len()
                .checked_sub(back)
                .and_then(|i| grid.history().get(i))
        } else {
            usize::try_from(point.row)
                .ok()
                .and_then(|r| grid.rows().get(r))
        };
        row.and_then(|r| r.cells().get(usize::from(point.col)))
            .is_some_and(|c| c.kind() == CellKind::Wide)
    }

    /// The folder (host, path) that was current at the nearest shell mark at or above `at`; `None` when no
    /// mark there knew one. The host is empty for a URL without one, as in [`TermEvent::Cwd`](crate::TermEvent::Cwd).
    ///
    /// # Errors
    ///
    /// [`QueryError`] when `at` is gone or on the other screen.
    pub fn cwd_at(&self, at: Pos) -> Result<Option<(String, String)>, QueryError> {
        Ok(self.term.cwd_at(from_wire(at))?.and_then(|url| cwd(&url)))
    }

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

    /// The text of the viewport's rows, joined by `\n`, as `text_chunk` reads it. It is for tests and diagnostics:
    /// it allocates and visits every row, so the render path must not call it.
    #[must_use]
    pub fn viewport_text(&self) -> String {
        let mut starts = Vec::new();
        self.row_starts(&mut starts);
        let (Some(first), Some(last)) = (starts.first(), starts.last()) else {
            return String::new();
        };
        let range = PosRange::new(*first, Pos::new(last.screen, last.line, u32::MAX));
        let mut out = String::new();
        // The rows were just read from this state and the budget is unbounded, so one call finishes.
        let result = self.text_chunk(range, false, usize::MAX, &mut out);
        debug_assert!(matches!(result, Ok(Chunk::Done(()))), "{result:?}");
        out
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

    /// Appends to `out` the matches of `search` that start from `from` to `end`, both included, in text order,
    /// visiting at most `budget` rows, and stops once `out` holds `cap` matches. The search's direction is ignored.
    ///
    /// Matches do not overlap: each logical line is tiled once from its start, so a match that starts before
    /// `from` and covers it is left out, and a line with many matches costs one pass. Done when every match up to
    /// `end` was collected or `out` is full; otherwise call again from the position in [`Chunk::More`].
    ///
    /// # Errors
    ///
    /// [`QueryError`] when `from` or `end` is gone or on the other screen.
    pub fn matches_chunk(
        &self,
        search: &Search,
        from: Pos,
        end: Pos,
        cap: usize,
        budget: usize,
        out: &mut Vec<PosRange>,
    ) -> Result<Chunk<()>, QueryError> {
        let mut found = Vec::new();
        let step = self.term.search_range(
            &search.inner,
            from_wire(from),
            from_wire(end),
            cap.saturating_sub(out.len()),
            budget,
            &mut found,
        )?;
        out.extend(found.into_iter().map(range_of));
        Ok(match step {
            RangeStep::Done => Chunk::Done(()),
            RangeStep::More(next) => Chunk::More(to_wire(next)),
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
