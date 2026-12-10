use std::cell::Cell;
use std::ops::Deref;
use std::time::Instant;

use jetty_protocol::{Pos, PosRange};
use jetty_term::{Chunk, EventBatch, QueryError, TermState};

use super::run_chunked;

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

fn whole_range(state: &TermState) -> PosRange {
    let mut starts = Vec::new();
    state.row_starts(&mut starts);
    let last = starts.last().expect("a row");
    PosRange::new(state.oldest(), Pos::new(last.screen, last.line, u32::MAX))
}

#[test]
fn run_chunked_resumes_until_done() {
    let state = with_history(50);
    let range = whole_range(&state);
    let mut out = String::new();
    let mut steps = 0;
    run_chunked(
        || &state,
        range.start,
        |st, from| {
            steps += 1;
            st.text_chunk(PosRange::new(from, range.end), false, 10, &mut out)
        },
    )
    .expect("the range is held");
    assert!(steps >= 5, "steps: {steps}");
    assert!(out.starts_with("line 0\n"), "{out:?}");
    assert!(out.contains("line 49"), "{out:?}");
}

#[test]
fn each_chunk_takes_the_lock_afresh() {
    let state = with_history(1);
    let live = Cell::new(0);
    let mut locks = 0;
    let mut calls = 0;
    let done = run_chunked(
        || {
            locks += 1;
            Guard::take(&state, &live)
        },
        Pos::default(),
        |_, from| -> Result<Chunk<u32>, QueryError> {
            calls += 1;
            Ok(if calls <= 5 {
                Chunk::More(from)
            } else {
                Chunk::Done(7)
            })
        },
    );
    assert_eq!(done, Ok(7));
    assert_eq!(locks, 6);
}

#[test]
fn an_error_stops_the_run() {
    let state = with_history(1);
    let mut calls = 0;
    let done = run_chunked(
        || &state,
        Pos::default(),
        |_, from| -> Result<Chunk<()>, QueryError> {
            calls += 1;
            if calls == 2 {
                Err(QueryError::Gone)
            } else {
                Ok(Chunk::More(from))
            }
        },
    );
    assert_eq!(done, Err(QueryError::Gone));
    assert_eq!(calls, 2);
}
