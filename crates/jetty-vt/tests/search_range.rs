//! Every match in a range, through `Terminal::search_range`.

use jetty_vt::{
    CaseMode, PatternKind, Position, QueryError, RangeStep, Search, Terminal, TextRange,
};

#[path = "support/query.rs"]
mod support;

use support::{at, feed, p, term};

type Span = ((i64, u16), (i64, u16));

fn fed(cols: u16, rows: u16, scrollback: usize, input: &str) -> Terminal {
    let mut t = term(cols, rows, scrollback);
    feed(&mut t, input.as_bytes());
    t
}

#[expect(
    clippy::unwrap_used,
    reason = "a pattern that does not compile fails the test"
)]
fn search(pattern: &str) -> Search {
    Search::new(pattern, PatternKind::Literal, CaseMode::Sensitive).unwrap()
}

fn spans(t: &Terminal, found: &[TextRange]) -> Vec<Span> {
    found.iter().map(|r| support::range(t, *r)).collect()
}

/// Every match of `pattern` starting from `from` to `to`, `budget` rows a call, and the number of calls it took.
#[expect(clippy::unwrap_used, reason = "a gone position fails the test")]
fn collect(
    t: &Terminal,
    pattern: &str,
    from: (i64, u16),
    to: (i64, u16),
    cap: usize,
    budget: usize,
) -> (Vec<Span>, usize) {
    let s = search(pattern);
    let to = p(t, to.0, to.1);
    let mut from = p(t, from.0, from.1);
    let mut out = Vec::new();
    let mut calls = 0;
    loop {
        calls += 1;
        match t.search_range(&s, from, to, cap, budget, &mut out).unwrap() {
            RangeStep::Done => return (spans(t, &out), calls),
            RangeStep::More(next) => from = next,
        }
    }
}

fn all(t: &Terminal, pattern: &str, from: (i64, u16), to: (i64, u16)) -> Vec<Span> {
    collect(t, pattern, from, to, usize::MAX, 64).0
}

#[test]
fn collects_every_match_starting_from_from_to_to_inclusive() {
    let t = fed(20, 3, 0, "ab ab ab\r\nab ab\r\nab");
    assert_eq!(
        all(&t, "ab", (0, 3), (1, 0)),
        [((0, 3), (0, 4)), ((0, 6), (0, 7)), ((1, 0), (1, 1))]
    );
}

#[test]
fn a_match_overlapping_from_is_left_out() {
    let t = fed(20, 2, 0, "abab");
    assert_eq!(all(&t, "ab", (0, 1), (1, 0)), [((0, 2), (0, 3))]);
}

#[test]
fn a_match_starting_after_to_is_left_out_even_when_it_covers_to() {
    let t = fed(20, 2, 0, "xabc");
    assert_eq!(all(&t, "abc", (0, 0), (0, 0)), Vec::<Span>::new());
    assert_eq!(all(&t, "abc", (0, 0), (0, 1)), [((0, 1), (0, 3))]);
}

#[test]
fn matches_are_tiled_from_the_line_start() {
    // "aaa" tiles "aaaa" as one match at 0; a range from 1 finds nothing, as `search` would.
    let t = fed(20, 2, 0, "aaaa");
    assert_eq!(all(&t, "aaa", (0, 0), (1, 0)), [((0, 0), (0, 2))]);
    assert_eq!(all(&t, "aaa", (0, 1), (1, 0)), Vec::<Span>::new());
}

#[test]
fn a_wide_character_at_from_is_found_from_either_of_its_cells() {
    let t = fed(10, 2, 0, "中x");
    assert_eq!(all(&t, "中", (0, 0), (1, 0)), [((0, 0), (0, 1))]);
    assert_eq!(all(&t, "中", (0, 1), (1, 0)), [((0, 0), (0, 1))]);
}

#[test]
fn a_match_on_the_last_cell_of_a_row_is_found_from_that_cell() {
    let t = fed(5, 2, 0, "abcde");
    assert_eq!(all(&t, "e", (0, 4), (1, 0)), [((0, 4), (0, 4))]);
}

#[test]
fn a_one_column_terminal_finds_a_match_at_a_line_start() {
    let t = fed(1, 3, 0, "a\r\nb\r\nc");
    assert_eq!(all(&t, "b", (1, 0), (2, 0)), [((1, 0), (1, 0))]);
}

#[test]
fn matches_cross_a_soft_wrap() {
    let t = fed(5, 3, 0, "abcdefgh\r\nxy");
    assert_eq!(all(&t, "defg", (0, 0), (2, 0)), [((0, 3), (1, 1))]);
}

#[test]
fn a_range_given_backwards_is_empty() {
    let t = fed(20, 2, 0, "ab ab");
    assert_eq!(all(&t, "ab", (0, 3), (0, 0)), Vec::<Span>::new());
}

#[test]
fn the_cap_stops_the_collection() {
    let t = fed(20, 3, 0, "ab ab ab\r\nab");
    let (found, calls) = collect(&t, "ab", (0, 0), (2, 0), 2, 64);
    assert_eq!(found, [((0, 0), (0, 1)), ((0, 3), (0, 4))]);
    assert_eq!(calls, 1);
    // A full `out` is done at once.
    let mut out = vec![TextRange {
        start: p(&t, 0, 0),
        end: p(&t, 0, 0),
    }];
    let step = t.search_range(&search("ab"), p(&t, 0, 0), p(&t, 2, 0), 1, 64, &mut out);
    assert_eq!(step, Ok(RangeStep::Done));
    assert_eq!(out.len(), 1);
}

#[test]
fn the_budget_resumes_at_the_next_line_start() {
    let t = fed(10, 5, 0, "ab\r\nxx\r\nab\r\nab\r\nyy");
    let s = search("ab");
    let mut out = Vec::new();
    let step = t
        .search_range(&s, p(&t, 0, 0), p(&t, 4, 0), usize::MAX, 1, &mut out)
        .unwrap();
    let RangeStep::More(next) = step else {
        panic!("expected More, got {step:?}");
    };
    assert_eq!(at(&t, next), (1, 0));
    assert_eq!(spans(&t, &out), [((0, 0), (0, 1))]);
    let (found, calls) = collect(&t, "ab", (0, 0), (4, 0), usize::MAX, 1);
    assert_eq!(
        found,
        [((0, 0), (0, 1)), ((2, 0), (2, 1)), ((3, 0), (3, 1))]
    );
    // One line a call: the fifth call searches the line holding `to` and is done.
    assert_eq!(calls, 5);
}

#[test]
fn a_range_ending_mid_line_stops_with_that_line() {
    let t = fed(10, 3, 0, "ab\r\nab\r\nab");
    let (found, calls) = collect(&t, "ab", (0, 0), (1, 0), usize::MAX, 1);
    assert_eq!(found, [((0, 0), (0, 1)), ((1, 0), (1, 1))]);
    assert_eq!(calls, 2);
}

#[test]
fn a_long_line_with_many_matches_is_collected_in_one_call() {
    // 1024 matches spread over one logical line of 102,400 cells (1,024 rows of 100). With a budget of one row the
    // line is still tiled once, in one call, from start to end.
    let input = format!("{}\r\nend", format!("x{}", ".".repeat(99)).repeat(1024));
    let t = fed(100, 10, 2_000, &input);
    let top = -i64::try_from(t.grid().history().len()).unwrap_or(i64::MAX);
    let s = search("x");
    let mut out = Vec::new();
    let step = t
        .search_range(&s, p(&t, top, 0), p(&t, 9, 99), usize::MAX, 1, &mut out)
        .expect("held");
    assert_eq!(out.len(), 1024);
    assert_eq!(at(&t, out[1023].start).1, 0);
    // The line holding `end` is the next logical line: one more call reaches it, and it holds no match.
    let RangeStep::More(next) = step else {
        panic!("expected More after the long line, got {step:?}");
    };
    let end = t
        .search_range(&s, next, p(&t, 9, 99), usize::MAX, 1, &mut out)
        .expect("held");
    assert_eq!(end, RangeStep::Done);
    assert_eq!(out.len(), 1024);
}

#[test]
fn a_gone_or_other_screen_end_is_an_error() {
    let mut t = term(10, 2, 2);
    feed(&mut t, b"first");
    let stale = p(&t, 0, 0);
    feed(&mut t, "\r\nb\r\nc\r\nd\r\ne\r\nf".as_bytes());
    let s = search("x");
    let mut out = Vec::new();
    let held = p(&t, 1, 0);
    assert_eq!(
        t.search_range(&s, stale, held, 8, 64, &mut out),
        Err(QueryError::Stale)
    );
    let primary = p(&t, 0, 0);
    feed(&mut t, b"\x1b[?1049h");
    let alternate: Position = p(&t, 1, 0);
    assert_eq!(
        t.search_range(&s, primary, alternate, 8, 64, &mut out),
        Err(QueryError::OtherScreen)
    );
    assert_eq!(
        t.search_range(&s, alternate, primary, 8, 64, &mut out),
        Err(QueryError::OtherScreen)
    );
}
