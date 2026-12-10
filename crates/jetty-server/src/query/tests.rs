use std::cell::Cell;
use std::ops::Deref;
use std::sync::Arc;
use std::time::Instant;

use jetty_core::TerminalId;
use jetty_protocol::{PatternKind, Pos, PosRange, SearchOutcome, SearchQuery, ServerMsg, SpanKind};
use jetty_term::{EventBatch, TermState};
use parking_lot::Mutex;

use super::{Answer, Ask, QUERY_BUDGET_ROWS, Query, Work};

/// A guard that counts how many are alive and refuses a second.
struct Guard<'a> {
    state: &'a TermState,
    live: &'a Cell<usize>,
}

impl<'a> Guard<'a> {
    fn take(state: &'a TermState, live: &'a Cell<usize>) -> Self {
        assert_eq!(
            live.get(),
            0,
            "a chunk took the lock before the last was dropped"
        );
        live.set(1);
        Self { state, live }
    }
}

impl Deref for Guard<'_> {
    type Target = TermState;
    fn deref(&self) -> &TermState {
        self.state
    }
}

impl Drop for Guard<'_> {
    fn drop(&mut self) {
        self.live.set(0);
    }
}

fn with_history(lines: usize) -> TermState {
    let mut state = TermState::new(20, 5, 1000);
    let mut events = EventBatch::new();
    for n in 0..lines {
        state.feed(
            format!("line {n}\r\n").as_bytes(),
            Instant::now(),
            &mut events,
        );
    }
    state
}

/// The range from the oldest position to the end of the last row.
pub(crate) fn whole_range(state: &TermState) -> PosRange {
    let mut starts = Vec::new();
    state.row_starts(&mut starts);
    let last = starts.last().expect("a row");
    PosRange::new(state.oldest(), Pos::new(last.screen, last.line, u32::MAX))
}

/// The start of the last row of the screen.
fn last_row(state: &TermState) -> Pos {
    let mut starts = Vec::new();
    state.row_starts(&mut starts);
    *starts.last().expect("a row")
}

fn query(ask: Ask) -> Query {
    query_limited(ask, usize::MAX)
}

fn query_limited(ask: Ask, limit: usize) -> Query {
    let state = Arc::new(Mutex::new(TermState::new(1, 1, 0)));
    Query::new(TerminalId::from(1), Some(state), ask, limit)
}

/// Steps `q` on `state`, each step under a lock of its own, until it is answered; the answer and
/// the steps taken.
fn run(q: &mut Query, state: &TermState) -> (Answer, usize) {
    if let Some(done) = q.prepare() {
        return (done, 0);
    }
    let live = Cell::new(0);
    let mut steps = 0;
    loop {
        steps += 1;
        if let Some(done) = q.step(&Guard::take(state, &live)) {
            return (done, steps);
        }
    }
}

#[test]
fn a_query_step_visits_one_chunk() {
    let state = with_history(2000);
    let rows: usize = 1000 + 5;
    let live = Cell::new(0);

    // A selection: one step reads at most a chunk's rows, then stops.
    let mut q = query(Ask::Text {
        range: whole_range(&state),
        block: false,
    });
    assert_eq!(q.prepare(), None);
    assert_eq!(q.step(&Guard::take(&state, &live)), None, "not done");
    let Work::Text { out, .. } = &q.work else {
        panic!("reading");
    };
    let read = out.lines().count();
    assert!(read > 0 && read <= QUERY_BUDGET_ROWS, "read {read} rows");
    let (done, steps) = run(&mut q, &state);
    assert_eq!(steps, rows.div_ceil(QUERY_BUDGET_ROWS) - 1, "the rest");
    let Answer::Text(text) = done else {
        panic!("a text");
    };
    assert_numbered_to(&text, 1999);

    // A search that finds nothing: one step moves back at most a chunk.
    let from = last_row(&state);
    let mut q = query(Ask::Search {
        request: 1,
        query: SearchQuery::new("zz".to_owned(), from),
    });
    assert_eq!(q.prepare(), None);
    assert_eq!(q.step(&Guard::take(&state, &live)), None, "not done");
    let Work::Searching { from: next, .. } = &q.work else {
        panic!("searching");
    };
    let moved = from.line - next.line;
    assert!(moved > 0, "it moved on");
    assert!(
        usize::try_from(moved).is_ok_and(|m| m <= QUERY_BUDGET_ROWS),
        "{moved} rows"
    );
    assert_eq!(
        run(&mut q, &state).0,
        Answer::Search(SearchOutcome::NotFound)
    );

    // Matches in a range: the same.
    let mut q = query(Ask::Visible {
        request: 2,
        query: SearchQuery::new("line".to_owned(), from),
        within: whole_range(&state),
    });
    assert_eq!(q.prepare(), None);
    assert_eq!(q.step(&Guard::take(&state, &live)), None, "not done");
    let Work::Matching { out, .. } = &q.work else {
        panic!("matching");
    };
    assert!(
        !out.is_empty() && out.len() <= QUERY_BUDGET_ROWS,
        "{}",
        out.len()
    );
}

#[test]
fn steps_resume_until_done() {
    let state = with_history(50);
    let mut q = query(Ask::Text {
        range: whole_range(&state),
        block: false,
    });
    let Answer::Text(text) = run(&mut q, &state).0 else {
        panic!("a text");
    };
    assert!(text.starts_with("line 0\n"), "{text:?}");
    assert!(text.contains("line 49"), "{text:?}");
}

#[test]
fn a_reversed_range_reads_in_order() {
    let state = with_history(700);
    let range = whole_range(&state);
    let mut q = query(Ask::Text {
        range: PosRange::new(range.end, range.start),
        block: false,
    });
    let Answer::Text(text) = run(&mut q, &state).0 else {
        panic!("a text");
    };
    assert!(text.starts_with("line 0\n"));
    assert_numbered_to(&text, 699);
}

/// Asserts that `text` holds consecutive `line N` lines up to `last`, then only blank ones.
fn assert_numbered_to(text: &str, last: u32) {
    let numbered: Vec<u32> = text
        .lines()
        .filter_map(|l| l.strip_prefix("line ")?.parse().ok())
        .collect();
    assert_eq!(numbered.last(), Some(&last));
    assert!(
        numbered.windows(2).all(|w| w[1] == w[0] + 1),
        "every line once, in order"
    );
    assert!(text.trim_end().ends_with(&format!("line {last}")));
}

#[test]
fn live_relative_ends_are_resolved_under_the_lock() {
    let state = with_history(10);
    // Row 0 of the live screen and the one above it.
    let mut q = query(Ask::TextAt {
        start: (-1, 0),
        end: (0, 19),
        block: false,
    });
    let Answer::Text(text) = run(&mut q, &state).0 else {
        panic!("a text");
    };
    assert_eq!(text, "line 5\nline 6");
}

#[test]
fn a_gone_position_answers_empty() {
    let state = with_history(2000);
    let oldest = state.oldest();
    assert!(oldest.line > 0, "history was trimmed");
    let gone = Pos::new(oldest.screen, 0, 0);
    let mut q = query(Ask::Text {
        range: PosRange::new(gone, oldest),
        block: false,
    });
    assert_eq!(run(&mut q, &state).0, Answer::Text(String::new()));
    let mut q = query(Ask::Search {
        request: 1,
        query: SearchQuery::new("line".to_owned(), gone),
    });
    assert_eq!(run(&mut q, &state).0, Answer::Search(SearchOutcome::Gone));
    let mut q = query(Ask::Span {
        request: 2,
        at: gone,
        kind: SpanKind::Word,
        word_chars: String::new(),
    });
    assert_eq!(run(&mut q, &state).0, Answer::Span(None));
}

#[test]
fn a_selection_over_the_limit_stops_reading_and_answers_with_a_notice() {
    let state = with_history(2000);
    let mut q = query_limited(
        Ask::Text {
            range: whole_range(&state),
            block: false,
        },
        10,
    );
    let (done, steps) = run(&mut q, &state);
    assert_eq!(steps, 1, "stops once over the limit");
    let (reply, notice) = q.reply(done);
    assert_eq!(
        reply,
        ServerMsg::SelectedText {
            text: String::new()
        }
    );
    assert!(
        matches!(notice, Some(ServerMsg::Notice { ref text }) if text.contains("not copied")),
        "{notice:?}"
    );
}

#[test]
fn a_bad_pattern_is_answered_before_the_lock() {
    let mut regex = SearchQuery::new("(".to_owned(), Pos::default());
    regex.kind = PatternKind::Regex;
    let mut q = query(Ask::Search {
        request: 1,
        query: regex.clone(),
    });
    assert!(
        matches!(q.prepare(), Some(Answer::Search(SearchOutcome::BadPattern(m))) if !m.is_empty())
    );
    let within = PosRange::default();
    for pattern in [regex, SearchQuery::new(String::new(), Pos::default())] {
        let mut q = query(Ask::Visible {
            request: 2,
            query: pattern,
            within,
        });
        assert_eq!(q.prepare(), Some(Answer::Matches(Vec::new())));
    }
}

#[test]
fn only_a_newer_search_of_the_same_kind_and_terminal_supersedes() {
    let on = |t: u64, ask: Ask| Query::new(TerminalId::from(t), None, ask, usize::MAX);
    let search = |t, request| {
        on(
            t,
            Ask::Search {
                request,
                query: SearchQuery::new("x".to_owned(), Pos::default()),
            },
        )
    };
    let visible = |t, request| {
        on(
            t,
            Ask::Visible {
                request,
                query: SearchQuery::new("x".to_owned(), Pos::default()),
                within: PosRange::default(),
            },
        )
    };
    let text = |t| {
        on(
            t,
            Ask::Text {
                range: PosRange::default(),
                block: false,
            },
        )
    };
    let span = |t| {
        on(
            t,
            Ask::Span {
                request: 9,
                at: Pos::default(),
                kind: SpanKind::Word,
                word_chars: String::new(),
            },
        )
    };
    assert!(search(1, 2).supersedes(&search(1, 1)));
    assert!(visible(1, 2).supersedes(&visible(1, 1)));
    assert!(!search(2, 2).supersedes(&search(1, 1)), "another terminal");
    assert!(!visible(1, 2).supersedes(&search(1, 1)));
    assert!(!search(1, 2).supersedes(&visible(1, 1)));
    assert!(
        !text(1).supersedes(&text(1)),
        "selections are never superseded"
    );
    assert!(!span(1).supersedes(&span(1)), "nor spans");
}

#[test]
fn a_refused_query_is_answered_empty() {
    let refused = |ask| Query::new(TerminalId::from(3), None, ask, usize::MAX);
    let q = refused(Ask::Search {
        request: 4,
        query: SearchQuery::new("x".to_owned(), Pos::default()),
    });
    assert!(q.state().is_none());
    assert_eq!(
        q.reply(q.empty()),
        (
            ServerMsg::SearchResult {
                term: TerminalId::from(3).into(),
                request: 4,
                outcome: SearchOutcome::Gone,
            },
            None
        )
    );
    let q = refused(Ask::Visible {
        request: 5,
        query: SearchQuery::new("x".to_owned(), Pos::default()),
        within: PosRange::default(),
    });
    assert_eq!(
        q.reply(q.empty()).0,
        ServerMsg::SearchMatches {
            term: TerminalId::from(3).into(),
            request: 5,
            matches: Vec::new(),
        }
    );
    let q = refused(Ask::Span {
        request: 6,
        at: Pos::default(),
        kind: SpanKind::Word,
        word_chars: String::new(),
    });
    assert_eq!(
        q.reply(q.empty()).0,
        ServerMsg::Span {
            term: TerminalId::from(3).into(),
            request: 6,
            range: None,
        }
    );
    let q = refused(Ask::TextAt {
        start: (0, 0),
        end: (0, 0),
        block: false,
    });
    assert_eq!(
        q.reply(q.empty()).0,
        ServerMsg::SelectedText {
            text: String::new()
        }
    );
}

#[test]
fn an_unprepared_search_is_answered_empty_without_compiling() {
    let state = TermState::new(1, 1, 0);
    let mut q = query(Ask::Search {
        request: 1,
        query: SearchQuery::new("x".to_owned(), Pos::default()),
    });
    let live = Cell::new(0);
    assert_eq!(
        q.step(&Guard::take(&state, &live)),
        Some(Answer::Search(SearchOutcome::Gone))
    );
    let mut q = query(Ask::Visible {
        request: 2,
        query: SearchQuery::new("x".to_owned(), Pos::default()),
        within: PosRange::default(),
    });
    live.set(0);
    assert_eq!(
        q.step(&Guard::take(&state, &live)),
        Some(Answer::Matches(Vec::new()))
    );
}
