//! Requests for text the terminal holds: a selection, the word or line around a position, a search, the matches in
//! a range.
//!
//! Every request is answered exactly once, empty when the terminal is not the client's, its call panicked, or the
//! position names nothing. A range is read in chunks of at most [`QUERY_BUDGET_ROWS`] rows, the terminal's lock
//! taken afresh for each, so a long copy or search never stalls the PTY reader.

use jetty_core::WindowId;
use jetty_protocol::{
    MAX_SEARCH_ERROR, MAX_VISIBLE_MATCHES, Pos, PosRange, SearchOutcome, SearchQuery, ServerMsg,
    SpanKind, TerminalId,
};
use jetty_pty::TerminalIo;
use jetty_term::{Chunk, QueryError, Search, SearchError, VisibleSearch};

use super::Router;
use crate::query::{QUERY_BUDGET_ROWS, run_chunked};

impl Router {
    /// Answers a selection given as live-relative `(line, column)` ends: 0 is the top row of the live screen and
    /// history is negative. Ends past the text held are clamped.
    pub(super) fn select_text(
        &mut self,
        w: WindowId,
        term: TerminalId,
        start: (i32, u16),
        end: (i32, u16),
        block: bool,
    ) {
        let limit = self.selection_limit;
        let text = self
            .guarded(w, term.into(), "select text", |h| {
                let ends = {
                    let state = h.state().lock();
                    state
                        .position_at_line(start.0, start.1)
                        .zip(state.position_at_line(end.0, end.1))
                };
                ends.map(|(a, b)| read_range(h, PosRange::new(a, b), block, limit))
            })
            .flatten()
            .unwrap_or_default();
        self.send_selection(w, text);
    }

    /// Answers a selection given as positions, which name the same text however much has scrolled since.
    pub(super) fn select_range(
        &mut self,
        w: WindowId,
        term: TerminalId,
        range: PosRange,
        block: bool,
    ) {
        let limit = self.selection_limit;
        let text = self
            .guarded(w, term.into(), "select range", |h| {
                read_range(h, range, block, limit)
            })
            .unwrap_or_default();
        self.send_selection(w, text);
    }

    pub(super) fn span(
        &mut self,
        w: WindowId,
        term: TerminalId,
        request: u32,
        at: Pos,
        kind: SpanKind,
        word_chars: &str,
    ) {
        let range = self
            .guarded(w, term.into(), "span", |h| {
                h.state().lock().span(at, kind, word_chars).ok()
            })
            .flatten();
        self.send(
            w,
            ServerMsg::Span {
                term,
                request,
                range,
            },
        );
    }

    pub(super) fn search(
        &mut self,
        w: WindowId,
        term: TerminalId,
        request: u32,
        query: &SearchQuery,
    ) {
        let outcome = self
            .guarded(w, term.into(), "search", |h| search_outcome(h, query))
            .unwrap_or(SearchOutcome::Gone);
        self.send(
            w,
            ServerMsg::SearchResult {
                term,
                request,
                outcome,
            },
        );
    }

    /// Answers with the matches that start in `within`, empty for a terminal that is not the client's.
    pub(super) fn search_visible(
        &mut self,
        w: WindowId,
        term: TerminalId,
        request: u32,
        query: &SearchQuery,
        within: PosRange,
    ) {
        let matches = self
            .guarded(w, term.into(), "search visible", |h| {
                visible_matches(h, query, within)
            })
            .unwrap_or_default();
        self.send(
            w,
            ServerMsg::SearchMatches {
                term,
                request,
                matches,
            },
        );
    }
}

/// The text of `range`, or empty when a position is gone. Reading stops once the text is past `limit` bytes; the
/// caller answers a text over the limit with a notice instead.
fn read_range(h: &dyn TerminalIo, range: PosRange, block: bool, limit: usize) -> String {
    let (first, last) = if range.start <= range.end {
        (range.start, range.end)
    } else {
        (range.end, range.start)
    };
    let mut out = String::new();
    let read = run_chunked(
        || h.state().lock(),
        first,
        |state, from| {
            let chunk = state.text_chunk(
                PosRange::new(from, last),
                block,
                QUERY_BUDGET_ROWS,
                &mut out,
            )?;
            Ok::<_, QueryError>(if out.len() > limit {
                Chunk::Done(())
            } else {
                chunk
            })
        },
    );
    if read.is_ok() { out } else { String::new() }
}

fn search_outcome(h: &dyn TerminalIo, query: &SearchQuery) -> SearchOutcome {
    let search = match Search::new(query) {
        Ok(search) => search,
        Err(SearchError::Pattern(why)) => return SearchOutcome::BadPattern(truncated(why)),
        Err(other) => return SearchOutcome::BadPattern(truncated(other.to_string())),
    };
    let found = run_chunked(
        || h.state().lock(),
        query.from,
        |state, from| state.search_chunk(&search, from, QUERY_BUDGET_ROWS),
    );
    match found {
        Ok(Some(range)) => SearchOutcome::Found(range),
        Ok(None) => SearchOutcome::NotFound,
        Err(_) => SearchOutcome::Gone,
    }
}

/// The matches of `query` that start in `within`, in text order and at most `MAX_VISIBLE_MATCHES`; empty for a bad
/// pattern or a position that is gone. Scans forward from `within.start` and stops past `within.end`.
fn visible_matches(h: &dyn TerminalIo, query: &SearchQuery, within: PosRange) -> Vec<PosRange> {
    if query.pattern.is_empty() {
        return Vec::new();
    }
    let Ok(search) = VisibleSearch::new(query) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    // The scan finds matches that start after its `from`, so the one at `within.start` is looked for apart.
    match h.state().lock().match_at(&search, within.start) {
        Ok(Some(first)) if first.start <= within.end => out.push(first),
        Ok(_) => {}
        Err(_) => return Vec::new(),
    }
    let scanned = run_chunked(
        || h.state().lock(),
        within.start,
        |state, from| {
            state.matches_chunk(
                &search,
                from,
                within.end,
                MAX_VISIBLE_MATCHES,
                QUERY_BUDGET_ROWS,
                &mut out,
            )
        },
    );
    if scanned.is_ok() { out } else { Vec::new() }
}

/// `message` cut to the wire's limit on a character boundary.
fn truncated(mut message: String) -> String {
    message.truncate(message.floor_char_boundary(MAX_SEARCH_ERROR));
    message
}
