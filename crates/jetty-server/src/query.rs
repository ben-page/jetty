//! A window's query of a terminal's text: a selection, the word or line around a position, a
//! search, the matches in a range.
//!
//! The router hands a query to the asking window's session thread (`crate::session`), which runs
//! it in steps: [`Query::prepare`] does what needs no lock (compiling a pattern), then each
//! [`Query::step`] reads at most [`QUERY_BUDGET_ROWS`] rows under one take of the terminal's
//! lock. Between steps the session looks at its other inputs, and the PTY reader is never kept
//! waiting for a whole range.

use std::sync::Arc;

use jetty_core::TerminalId;
use jetty_protocol::{
    MAX_SEARCH_ERROR, MAX_VISIBLE_MATCHES, Pos, PosRange, SearchOutcome, SearchQuery, ServerMsg,
    SpanKind,
};
use jetty_term::{Chunk, Search, SearchError, TermState};
use parking_lot::Mutex;

use crate::copy::selected_text_reply;

/// The rows one query step may visit under one lock.
pub(crate) const QUERY_BUDGET_ROWS: usize = 512;

/// What a window asked of one of its terminals.
pub(crate) enum Ask {
    /// The text between live-relative `(line, column)` ends: 0 is the top row of the live screen
    /// and history is negative. Ends past the text held are clamped.
    TextAt {
        start: (i32, u16),
        end: (i32, u16),
        block: bool,
    },
    /// The text between positions, which name the same text however much has scrolled since.
    Text { range: PosRange, block: bool },
    /// The word or line around a position.
    Span {
        request: u32,
        at: Pos,
        kind: SpanKind,
        word_chars: String,
    },
    /// The next match of a pattern.
    Search { request: u32, query: SearchQuery },
    /// The matches of a pattern that start in a range.
    Visible {
        request: u32,
        query: SearchQuery,
        within: PosRange,
    },
}

/// A query's answer, before it is put in a message ([`Query::reply`]).
#[derive(Debug, PartialEq)]
pub(crate) enum Answer {
    Text(String),
    Span(Option<PosRange>),
    Search(SearchOutcome),
    Matches(Vec<PosRange>),
}

/// What is left of a query: its next step.
enum Work {
    /// Ends not yet resolved (that needs the lock).
    TextAt {
        start: (i32, u16),
        end: (i32, u16),
        block: bool,
    },
    /// Reading the text from `next` to `last`, appended to `out`.
    Text {
        next: Pos,
        last: Pos,
        block: bool,
        out: String,
    },
    Span {
        at: Pos,
        kind: SpanKind,
        word_chars: String,
    },
    /// The pattern is not compiled yet.
    Search { query: SearchQuery },
    /// Searching on from `from`.
    Searching { search: Search, from: Pos },
    /// The pattern is not compiled yet.
    Visible {
        query: SearchQuery,
        within: PosRange,
    },
    /// Collecting the matches from `next` to `end` in `out`.
    Matching {
        search: Search,
        next: Pos,
        end: Pos,
        out: Vec<PosRange>,
    },
}

/// The kinds of query, for superseding and empty answers.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Text,
    Span,
    Search,
    Visible,
}

/// One query of a terminal, as the router hands it to the asking window's session.
pub(crate) struct Query {
    term: TerminalId,
    /// The answer's `request` (0 for a selection, which has none).
    request: u32,
    /// The terminal's state; `None` when the router refused the query (not the window's
    /// terminal, or taking the handle panicked): it is answered empty.
    state: Option<Arc<Mutex<TermState>>>,
    /// Longest selection answered in full.
    limit: usize,
    /// Bytes of text the query held when handed over, for the window's queue budget.
    held: usize,
    work: Work,
}

impl Query {
    /// `ask` of terminal `term`, read from `state` (`None`: refused, answered empty); a selection
    /// longer than `limit` bytes is answered empty with a notice.
    pub(crate) fn new(
        term: TerminalId,
        state: Option<Arc<Mutex<TermState>>>,
        ask: Ask,
        limit: usize,
    ) -> Self {
        let (request, held, work) = match ask {
            Ask::TextAt { start, end, block } => (0, 0, Work::TextAt { start, end, block }),
            Ask::Text { range, block } => (0, 0, text(range, block)),
            Ask::Span {
                request,
                at,
                kind,
                word_chars,
            } => (
                request,
                word_chars.len(),
                Work::Span {
                    at,
                    kind,
                    word_chars,
                },
            ),
            Ask::Search { request, query } => {
                (request, query.pattern.len(), Work::Search { query })
            }
            Ask::Visible {
                request,
                query,
                within,
            } => (
                request,
                query.pattern.len(),
                Work::Visible { query, within },
            ),
        };
        Self {
            term,
            request,
            state,
            limit,
            held,
            work,
        }
    }

    pub(crate) fn term(&self) -> TerminalId {
        self.term
    }

    /// The terminal's state, `None` for a query the router refused.
    pub(crate) fn state(&self) -> Option<&Arc<Mutex<TermState>>> {
        self.state.as_ref()
    }

    /// Bytes of text the query held when handed over.
    pub(crate) fn held(&self) -> usize {
        self.held
    }

    fn kind(&self) -> Kind {
        match self.work {
            Work::TextAt { .. } | Work::Text { .. } => Kind::Text,
            Work::Span { .. } => Kind::Span,
            Work::Search { .. } | Work::Searching { .. } => Kind::Search,
            Work::Visible { .. } | Work::Matching { .. } => Kind::Visible,
        }
    }

    /// Whether this query, handed over after `older`, makes `older`'s answer useless: a search
    /// replaces an unanswered search of the same terminal, and a visible-match search one of its
    /// own kind. Selections and spans are never superseded: each is answered in its turn.
    pub(crate) fn supersedes(&self, older: &Query) -> bool {
        let kind = self.kind();
        self.term == older.term
            && kind == older.kind()
            && matches!(kind, Kind::Search | Kind::Visible)
    }

    /// The empty answer: for a query refused, superseded, whose step panicked,
    /// or never prepared. A search says `Gone`.
    pub(crate) fn empty(&self) -> Answer {
        match self.kind() {
            Kind::Text => Answer::Text(String::new()),
            Kind::Span => Answer::Span(None),
            Kind::Search => Answer::Search(SearchOutcome::Gone),
            Kind::Visible => Answer::Matches(Vec::new()),
        }
    }

    /// The messages that answer this query with `answer`: one, and for a selection over the limit
    /// an empty one followed by a notice.
    pub(crate) fn reply(&self, answer: Answer) -> (ServerMsg, Option<ServerMsg>) {
        let (term, request) = (self.term.into(), self.request);
        let msg = match answer {
            Answer::Text(text) => return selected_text_reply(text, self.limit),
            Answer::Span(range) => ServerMsg::Span {
                term,
                request,
                range,
            },
            Answer::Search(outcome) => ServerMsg::SearchResult {
                term,
                request,
                outcome,
            },
            Answer::Matches(matches) => ServerMsg::SearchMatches {
                term,
                request,
                matches,
            },
        };
        (msg, None)
    }

    /// The work that needs no lock: compiling a pattern. `Some` when that answers the query (a
    /// bad pattern).
    pub(crate) fn prepare(&mut self) -> Option<Answer> {
        let compiled = match &self.work {
            Work::Search { query } => match Search::new(query) {
                Ok(search) => Work::Searching {
                    search,
                    from: query.from,
                },
                Err(SearchError::Pattern(why)) => {
                    return Some(Answer::Search(SearchOutcome::BadPattern(truncated(why))));
                }
                Err(other) => {
                    return Some(Answer::Search(SearchOutcome::BadPattern(truncated(
                        other.to_string(),
                    ))));
                }
            },
            // An empty pattern is a bad pattern; a bad pattern has no matches.
            Work::Visible { query, within } => match Search::new(query) {
                Ok(search) if !query.pattern.is_empty() => Work::Matching {
                    search,
                    next: within.start,
                    end: within.end,
                    out: Vec::new(),
                },
                _ => return Some(Answer::Matches(Vec::new())),
            },
            _ => return None,
        };
        self.work = compiled;
        None
    }

    /// One step under the terminal's lock (`state`): at most [`QUERY_BUDGET_ROWS`] rows. `Some`
    /// when that answers the query. A position the terminal no longer holds answers empty
    /// (`Gone` for a search); a selection stops once it is past its limit.
    pub(crate) fn step(&mut self, state: &TermState) -> Option<Answer> {
        match &mut self.work {
            Work::TextAt { start, end, block } => {
                let ends = state
                    .position_at_line(start.0, start.1)
                    .zip(state.position_at_line(end.0, end.1));
                let Some((a, b)) = ends else {
                    return Some(Answer::Text(String::new()));
                };
                self.work = text(PosRange::new(a, b), *block);
                self.step(state)
            }
            Work::Text {
                next,
                last,
                block,
                out,
            } => {
                match state.text_chunk(PosRange::new(*next, *last), *block, QUERY_BUDGET_ROWS, out)
                {
                    Err(_) => Some(Answer::Text(String::new())),
                    // The caller answers a text over the limit with a notice.
                    Ok(Chunk::More(_)) if out.len() > self.limit => {
                        Some(Answer::Text(std::mem::take(out)))
                    }
                    Ok(Chunk::Done(())) => Some(Answer::Text(std::mem::take(out))),
                    Ok(Chunk::More(at)) => {
                        *next = at;
                        None
                    }
                }
            }
            Work::Span {
                at,
                kind,
                word_chars,
            } => Some(Answer::Span(state.span(*at, *kind, word_chars).ok())),
            Work::Searching { search, from } => {
                match state.search_chunk(search, *from, QUERY_BUDGET_ROWS) {
                    Ok(Chunk::Done(Some(range))) => {
                        Some(Answer::Search(SearchOutcome::Found(range)))
                    }
                    Ok(Chunk::Done(None)) => Some(Answer::Search(SearchOutcome::NotFound)),
                    Ok(Chunk::More(at)) => {
                        *from = at;
                        None
                    }
                    Err(_) => Some(Answer::Search(SearchOutcome::Gone)),
                }
            }
            Work::Matching {
                search,
                next,
                end,
                out,
            } => match state.matches_chunk(
                search,
                *next,
                *end,
                MAX_VISIBLE_MATCHES,
                QUERY_BUDGET_ROWS,
                out,
            ) {
                Ok(Chunk::Done(())) => Some(Answer::Matches(std::mem::take(out))),
                Ok(Chunk::More(at)) => {
                    *next = at;
                    None
                }
                Err(_) => Some(Answer::Matches(Vec::new())),
            },
            // Not prepared (callers always `prepare` first): nothing is compiled under the
            // terminal's lock; the query is answered empty.
            Work::Search { .. } | Work::Visible { .. } => Some(self.empty()),
        }
    }
}

/// Reading `range`, given in either order, from its earlier end.
fn text(range: PosRange, block: bool) -> Work {
    let (next, last) = if range.start <= range.end {
        (range.start, range.end)
    } else {
        (range.end, range.start)
    };
    Work::Text {
        next,
        last,
        block,
        out: String::new(),
    }
}

/// `message` cut to the wire's limit on a character boundary.
fn truncated(mut message: String) -> String {
    message.truncate(message.floor_char_boundary(MAX_SEARCH_ERROR));
    message
}

#[cfg(test)]
pub(crate) mod tests;
