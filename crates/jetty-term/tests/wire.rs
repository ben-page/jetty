//! The adapter's wire-facing surface: positions, resumable queries and the engine's encoders.

#![allow(clippy::expect_used)]

use std::fmt::Write as _;

use jetty_protocol::{
    CaseMode, Direction, KeyCode, KeyEvent, KeyKind, KeyName, MouseEvent, MouseKind, PatternKind,
    Pos, PosRange, ScreenView, SearchQuery, SpanKind,
};
use jetty_term::{Chunk, QueryError, Search, SearchError, TermState};

fn term(cols: u16, rows: u16, scrollback: usize, input: &str) -> TermState {
    let mut t = TermState::new(cols, rows, scrollback);
    feed(&mut t, input);
    t
}

fn feed(t: &mut TermState, input: &str) {
    t.feed(
        input.as_bytes(),
        std::time::Instant::now(),
        &mut jetty_term::EventBatch::new(),
    );
}

fn row_starts(t: &TermState) -> Vec<Pos> {
    let mut out = Vec::new();
    t.row_starts(&mut out);
    out
}

fn at(p: Pos, offset: u32) -> Pos {
    Pos::new(p.screen, p.line, offset)
}

/// The whole text of `range`, read in chunks of `budget` rows; also how many calls it took.
fn read(t: &TermState, range: PosRange, block: bool, budget: usize) -> (String, usize) {
    let mut out = String::new();
    let mut current = range;
    let mut calls = 0;
    loop {
        calls += 1;
        match t.text_chunk(current, block, budget, &mut out) {
            Ok(Chunk::Done(())) => return (out, calls),
            Ok(Chunk::More(p)) => current = PosRange::new(p, range.start.max(range.end)),
            Err(err) => panic!("text_chunk failed: {err}"),
        }
    }
}

fn text(t: &TermState, range: PosRange) -> String {
    read(t, range, false, 512).0
}

#[test]
fn row_starts_name_each_viewport_row() {
    let t = term(5, 3, 0, "abcdefgh\r\nxy");
    let s = row_starts(&t);
    assert_eq!(s.len(), 3);
    assert_eq!(s[1].line, s[0].line);
    assert_eq!(s[1].offset, s[0].offset + 5);
    assert!(s[2].line > s[0].line);
    assert_eq!(s[2].offset, 0);
    assert!(s.iter().all(|p| p.screen == ScreenView::Primary));
}

#[test]
fn row_starts_follow_the_viewport_into_history() {
    let mut t = term(5, 2, 10, "a\r\nb\r\nc\r\nd");
    let before = row_starts(&t);
    t.scroll(1);
    let after = row_starts(&t);
    assert_eq!(after.len(), 2);
    assert_eq!(after[1], before[0]);
}

#[test]
fn row_starts_replace_the_buffer_and_always_hold_one_per_row() {
    let t = term(5, 3, 0, "x");
    let mut out = vec![Pos::default(); 9];
    t.row_starts(&mut out);
    assert_eq!(out.len(), 3);
}

#[test]
fn oldest_is_the_first_history_row() {
    let t = term(5, 2, 10, "a\r\nb\r\nc");
    let oldest = t.oldest();
    assert_eq!(text(&t, PosRange::new(oldest, oldest)), "a");
}

#[test]
fn oldest_without_history_is_the_top_row() {
    let t = term(5, 2, 10, "");
    assert_eq!(t.oldest(), row_starts(&t)[0]);
}

#[test]
fn positions_survive_a_column_resize() {
    let mut t = term(10, 3, 10, "hello world");
    let p = row_starts(&t)[0];
    t.resize(20, 3);
    let end = at(p, p.offset + 10);
    assert_eq!(text(&t, PosRange::new(p, end)), "hello world");
}

#[test]
fn an_end_past_the_line_reads_to_the_line_end() {
    let t = term(10, 2, 0, "abc\r\ndef");
    let start = row_starts(&t)[0];
    assert_eq!(text(&t, PosRange::new(start, at(start, u32::MAX))), "abc");
}

#[test]
fn a_gone_position_is_an_error() {
    let mut t = term(5, 2, 1, "a\r\n");
    let p = row_starts(&t)[0];
    feed(&mut t, "b\r\nc\r\nd\r\ne");
    let mut out = String::new();
    assert_eq!(
        t.text_chunk(PosRange::new(p, p), false, 512, &mut out),
        Err(QueryError::Gone)
    );
}

#[test]
fn a_position_on_the_other_screen_is_an_error() {
    let t = term(5, 2, 0, "a");
    let p = row_starts(&t)[0];
    let other = Pos::new(ScreenView::Alternate, p.line, p.offset);
    let mut out = String::new();
    assert_eq!(
        t.text_chunk(PosRange::new(other, other), false, 512, &mut out),
        Err(QueryError::OtherScreen)
    );
}

/// "L0", "L1" .. "L49", each followed by `end`.
fn fifty_lines(end: &str) -> String {
    let mut out = String::new();
    for i in 0..50 {
        write!(out, "L{i}{end}").expect("a String takes writes");
    }
    out
}

#[test]
fn text_chunk_stops_at_the_budget_and_resumes() {
    let t = term(5, 3, 100, &fifty_lines("\r\n"));
    let range = PosRange::new(t.oldest(), *row_starts(&t).last().expect("rows"));
    let expected = fifty_lines("\n");
    let (got, calls) = read(&t, range, false, 10);
    assert!(calls >= 5, "calls: {calls}");
    assert_eq!(got, expected);
}

#[test]
fn a_reversed_range_resumes_where_it_stopped() {
    let t = term(5, 3, 100, &fifty_lines("\r\n"));
    let forward = PosRange::new(t.oldest(), *row_starts(&t).last().expect("rows"));
    let reversed = PosRange::new(forward.end, forward.start);
    assert_eq!(read(&t, reversed, false, 10), read(&t, forward, false, 10));
}

#[test]
fn a_block_reads_its_rectangle() {
    let t = term(6, 3, 0, "abcdef\r\nghijkl\r\nmnopqr");
    let s = row_starts(&t);
    let range = PosRange::new(at(s[0], 1), at(s[2], 3));
    assert_eq!(read(&t, range, true, 512).0, "bcd\nhij\nnop");
}

#[test]
fn position_at_line_clamps_like_the_old_selection() {
    let t = term(5, 3, 10, "a\r\nb\r\nc\r\nd\r\ne");
    let s = row_starts(&t);
    assert_eq!(t.position_at_line(0, 0), Some(s[0]));
    assert_eq!(t.position_at_line(2, 4), Some(at(s[2], 4)));
    assert_eq!(t.position_at_line(99, 99), Some(at(s[2], 4)));
    assert_eq!(t.position_at_line(i32::MIN, 0), Some(t.oldest()));
}

#[test]
fn span_finds_the_word() {
    let t = term(20, 1, 0, "foo bar-baz qux");
    let s = row_starts(&t)[0];
    let range = t.span(at(s, 6), SpanKind::Word, "-").expect("a span");
    assert_eq!(range, PosRange::new(at(s, 4), at(s, 10)));
}

#[test]
fn span_of_a_line_covers_the_logical_line() {
    let t = term(5, 3, 0, "abcdefgh\r\nxy");
    let s = row_starts(&t);
    let range = t.span(at(s[1], 1), SpanKind::Line, "").expect("a span");
    assert_eq!(range.start, s[0]);
    assert_eq!(range.start.line, range.end.line);
}

fn query(pattern: &str, from: Pos, direction: Direction) -> SearchQuery {
    let mut q = SearchQuery::new(pattern.to_owned(), from);
    q.direction = direction;
    q
}

fn search(t: &TermState, q: &SearchQuery) -> Option<PosRange> {
    let compiled = Search::new(q).expect("a valid pattern");
    let mut from = q.from;
    loop {
        match t.search_chunk(&compiled, from, 512).expect("from is held") {
            Chunk::Done(found) => return found,
            Chunk::More(p) => from = p,
        }
    }
}

#[test]
fn search_finds_backward_and_forward() {
    let t = term(20, 3, 0, "abc\r\nxabc\r\nzz");
    let s = row_starts(&t);
    let expected = PosRange::new(at(s[1], 1), at(s[1], 3));
    let back = query("abc", at(s[2], 0), Direction::Backward);
    assert_eq!(search(&t, &back), Some(expected));
    let forward = query("abc", at(s[0], 1), Direction::Forward);
    assert_eq!(search(&t, &forward), Some(expected));
}

#[test]
fn search_resumes_across_a_small_budget() {
    let t = term(5, 3, 200, &fifty_lines("\r\n"));
    let from = *row_starts(&t).last().expect("rows");
    let q = query("L7", from, Direction::Backward);
    let compiled = Search::new(&q).expect("valid");
    let (mut chunks, mut at) = (0, from);
    let found = loop {
        chunks += 1;
        match t.search_chunk(&compiled, at, 4).expect("held") {
            Chunk::Done(found) => break found,
            Chunk::More(p) => at = p,
        }
    };
    assert!(chunks > 1, "chunks: {chunks}");
    assert_eq!(found.map(|r| r.start.offset), Some(0));
}

#[test]
fn search_without_a_match_is_done_none() {
    let t = term(20, 3, 0, "abc");
    let from = row_starts(&t)[2];
    assert_eq!(search(&t, &query("zzzz", from, Direction::Backward)), None);
}

#[test]
fn a_bad_regex_is_a_search_error() {
    let mut q = query("(", Pos::default(), Direction::Backward);
    q.kind = PatternKind::Regex;
    assert!(matches!(Search::new(&q), Err(SearchError::Pattern(_))));
}

#[test]
fn case_mode_reaches_the_engine() {
    let t = term(20, 2, 0, "Abc");
    let s = row_starts(&t);
    let mut q = query("abc", at(s[1], 0), Direction::Backward);
    q.case = CaseMode::Sensitive;
    assert_eq!(search(&t, &q), None);
    q.case = CaseMode::Insensitive;
    assert!(search(&t, &q).is_some());
}

fn engine_term(input: &str) -> jetty_vt::Terminal {
    let mut config = jetty_vt::Config::new(jetty_vt::Size::new(20, 5));
    config.features.kitty_keyboard = false;
    let mut t = jetty_vt::Terminal::new(config);
    t.feed(
        input.as_bytes(),
        std::time::Instant::now(),
        &mut jetty_vt::Discard,
    );
    t
}

#[test]
fn encoders_match_the_engine() {
    const MODES: &str = "\x1b[?1h\x1b[?2004h\x1b[?1004h\x1b[?1000h\x1b[?1006h";
    let mut ours = TermState::new(20, 5, 0);
    feed(&mut ours, MODES);
    let engine = engine_term(MODES);

    let key = KeyEvent::new(KeyCode::Named(KeyName::Up), KeyKind::Press);
    let engine_key = jetty_vt::KeyEvent {
        key: jetty_vt::Key::Named(jetty_vt::NamedKey::Up),
        mods: jetty_vt::Modifiers::empty(),
        kind: jetty_vt::KeyKind::Press,
        text: String::new(),
        shifted: None,
        base_layout: None,
    };
    let mut mouse = MouseEvent::default();
    mouse.kind = MouseKind::Press;
    mouse.row = 0;
    mouse.col = 4;
    let engine_mouse = jetty_vt::MouseEvent {
        kind: jetty_vt::MouseKind::Press,
        button: jetty_vt::MouseButton::Left,
        row: 0,
        col: 4,
        mods: jetty_vt::Modifiers::empty(),
    };

    let (mut a, mut b) = (Vec::new(), Vec::new());
    ours.encode_key(&key, &mut a);
    engine.encode_key(&engine_key, &mut b);
    assert_eq!(a, b"\x1bOA");
    assert_eq!(a, b);

    let mut pairs: Vec<(Vec<u8>, Vec<u8>, &[u8])> = Vec::new();
    let mut pair =
        |ours_fn: &dyn Fn(&mut Vec<u8>), engine_fn: &dyn Fn(&mut Vec<u8>), want: &'static [u8]| {
            let (mut a, mut b) = (Vec::new(), Vec::new());
            ours_fn(&mut a);
            engine_fn(&mut b);
            pairs.push((a, b, want));
        };
    pair(
        &|o| ours.encode_text("é", o),
        &|o| engine.encode_text("é", o),
        "é".as_bytes(),
    );
    pair(
        &|o| ours.encode_paste("a\nb", o),
        &|o| engine.encode_paste("a\nb", o),
        b"\x1b[200~a\rb\x1b[201~",
    );
    pair(
        &|o| ours.encode_focus(true, o),
        &|o| engine.encode_focus(true, o),
        b"\x1b[I",
    );
    pair(
        &|o| ours.encode_mouse(&mouse, o),
        &|o| engine.encode_mouse(&engine_mouse, o),
        b"\x1b[<0;5;1M",
    );
    for (a, b, want) in pairs {
        assert_eq!(a, b);
        assert_eq!(a, want);
    }
}

#[test]
fn a_key_the_engine_does_not_report_sends_nothing() {
    let t = term(20, 5, 0, "");
    let mut out = Vec::new();
    t.encode_key(
        &KeyEvent::new(KeyCode::Named(KeyName::F(99)), KeyKind::Press),
        &mut out,
    );
    t.encode_focus(true, &mut out);
    t.encode_mouse(&MouseEvent::default(), &mut out);
    assert_eq!(out, Vec::<u8>::new());
}

/// Every match that starts in `within`, read the way the server reads it, and how many calls it took.
fn visible_calls(
    t: &TermState,
    q: &SearchQuery,
    within: PosRange,
    cap: usize,
    budget: usize,
) -> (Vec<PosRange>, usize) {
    let search = Search::new(q).expect("a valid pattern");
    let mut out = Vec::new();
    let mut from = within.start;
    let mut calls = 0;
    loop {
        calls += 1;
        match t
            .matches_chunk(&search, from, within.end, cap, budget, &mut out)
            .expect("held")
        {
            Chunk::Done(()) => return (out, calls),
            Chunk::More(p) => from = p,
        }
    }
}

/// Every match that starts in `within`, read the way the server reads it.
fn visible(
    t: &TermState,
    q: &SearchQuery,
    within: PosRange,
    cap: usize,
    budget: usize,
) -> Vec<PosRange> {
    visible_calls(t, q, within, cap, budget).0
}

#[test]
fn visible_matches_are_bounded_to_within() {
    let t = term(20, 6, 0, "ab\r\nab\r\nab\r\nab\r\nab\r\nab");
    let s = row_starts(&t);
    let q = SearchQuery::new("ab".to_owned(), s[0]);
    // The first row starts exactly at `within.start`; rows 0 and 4 and 5 lie outside.
    let within = PosRange::new(s[1], at(s[3], 1));
    let found = visible(&t, &q, within, 100, 512);
    let want: Vec<_> = (1..=3).map(|i| PosRange::new(s[i], at(s[i], 1))).collect();
    assert_eq!(found, want);
}

#[test]
fn visible_matches_cap() {
    let t = term(20, 6, 0, "ab\r\nab\r\nab\r\nab\r\nab\r\nab");
    let s = row_starts(&t);
    let q = SearchQuery::new("ab".to_owned(), s[0]);
    let found = visible(&t, &q, PosRange::new(s[0], s[5]), 2, 512);
    assert_eq!(found.len(), 2);
    assert_eq!(found[0].start, s[0]);
}

#[test]
fn visible_matches_stop_at_the_end_of_within_with_a_small_budget() {
    let t = term(5, 3, 200, &fifty_lines("\r\n"));
    let s = row_starts(&t);
    let q = SearchQuery::new("L".to_owned(), s[0]);
    let found = visible(&t, &q, PosRange::new(s[0], s[2]), 1024, 1);
    // The last row is empty: "L48" and "L49" are the matches, and nothing past `within` is looked for.
    assert_eq!(
        found,
        [PosRange::new(s[0], s[0]), PosRange::new(s[1], s[1])]
    );
}

#[test]
fn visible_matches_on_one_long_line_take_one_call() {
    // 1024 matches on one logical line of 1,024 rows: one call with a one-row budget collects them all.
    let line = "x.........".repeat(1024);
    let t = term(10, 4, 2_000, &format!("{line}\r\nend"));
    let q = SearchQuery::new("x".to_owned(), t.oldest());
    let end = row_starts(&t)[3];
    let (found, calls) = visible_calls(&t, &q, PosRange::new(t.oldest(), end), 1024, 1);
    assert_eq!(found.len(), 1024);
    assert_eq!(found[0].start, t.oldest());
    assert_eq!(
        calls, 1,
        "the cap ends the collection without probing past it"
    );
}

#[test]
fn visible_matches_cross_a_soft_wrap() {
    let t = term(5, 3, 0, "abcdefgh\r\nxy");
    let s = row_starts(&t);
    let q = SearchQuery::new("defg".to_owned(), s[0]);
    let found = visible(&t, &q, PosRange::new(s[0], s[2]), 1024, 512);
    assert_eq!(found, [PosRange::new(at(s[0], 3), at(s[0], 6))]);
}

#[test]
fn scroll_to_reveals_a_history_position() {
    let mut t = term(5, 3, 200, &fifty_lines("\r\n"));
    let old = t.position_at_line(-30, 0).expect("held");
    assert_eq!(t.display_offset(), 0);
    assert!(t.scroll_to(old));
    assert_eq!(row_starts(&t)[1], old, "the middle row");
    // Already visible: unchanged.
    let offset = t.display_offset();
    let shown = row_starts(&t)[2];
    assert!(t.scroll_to(shown));
    assert_eq!(t.display_offset(), offset);
    // The oldest row clamps to the scrollback.
    assert!(t.scroll_to(t.oldest()));
    assert_eq!(t.display_offset(), t.history());
    // The newest row cannot go to the middle: the viewport stops at the live screen.
    let last = t.position_at_line(2, 0).expect("held");
    assert!(t.scroll_to(last));
    assert_eq!(t.display_offset(), 0);
    // Gone, and on the other screen.
    let before = t.display_offset();
    assert!(!t.scroll_to(Pos::new(ScreenView::Primary, u64::MAX / 2, 0)));
    assert!(!t.scroll_to(Pos::new(ScreenView::Alternate, 0, 0)));
    assert_eq!(t.display_offset(), before);
}

/// The matches that start in `within`, for a literal `pattern`.
fn matches_in(t: &TermState, pattern: &str, within: PosRange) -> Vec<PosRange> {
    let q = SearchQuery::new(pattern.to_owned(), within.start);
    visible(t, &q, within, 1024, 512)
}

#[test]
fn a_wide_character_at_the_start_of_the_oldest_line_is_found() {
    let t = term(10, 2, 0, "中x");
    let s = row_starts(&t);
    let found = matches_in(&t, "中", PosRange::new(s[0], s[1]));
    assert_eq!(found, [PosRange::new(at(s[0], 0), at(s[0], 1))]);
}

#[test]
fn a_wide_character_at_the_start_of_a_later_line_is_found() {
    let t = term(10, 3, 0, "a\r\n中x");
    let s = row_starts(&t);
    let found = matches_in(&t, "中", PosRange::new(s[1], s[2]));
    assert_eq!(found, [PosRange::new(at(s[1], 0), at(s[1], 1))]);
}

#[test]
fn a_wide_character_in_the_middle_of_a_line_is_found_from_its_start() {
    let t = term(10, 2, 0, "ab中x");
    let s = row_starts(&t);
    let found = matches_in(&t, "中", PosRange::new(at(s[0], 2), s[1]));
    assert_eq!(found, [PosRange::new(at(s[0], 2), at(s[0], 3))]);
}

#[test]
fn a_match_on_the_last_cell_of_a_row_is_found_from_that_cell() {
    let t = term(5, 2, 0, "abcde");
    let s = row_starts(&t);
    let found = matches_in(&t, "e", PosRange::new(at(s[0], 4), s[1]));
    assert_eq!(found, [PosRange::new(at(s[0], 4), at(s[0], 4))]);
}

#[test]
fn a_match_in_a_one_column_terminal_is_found_at_a_line_start() {
    let t = term(1, 3, 0, "a\r\nb\r\nc");
    let s = row_starts(&t);
    let found = matches_in(&t, "b", PosRange::new(s[1], s[2]));
    assert_eq!(found, [PosRange::new(s[1], s[1])]);
}

#[test]
fn a_gone_start_is_an_error_not_no_match() {
    let t = term(5, 3, 0, "abc");
    let q = SearchQuery::new("a".to_owned(), Pos::default());
    let search = Search::new(&q).expect("valid");
    let gone = Pos::new(ScreenView::Primary, u64::MAX / 2, 3);
    let held = row_starts(&t)[2];
    let mut out = Vec::new();
    assert!(
        t.matches_chunk(&search, gone, held, 8, 64, &mut out)
            .is_err()
    );
    assert!(
        t.matches_chunk(&search, held, gone, 8, 64, &mut out)
            .is_err()
    );
}

#[test]
fn scroll_to_offset_sets_the_viewport_and_clamps_to_history() {
    let mut t = term(5, 3, 200, &fifty_lines("\r\n"));
    let history = t.history();
    assert!(history > 20, "the lines reached history: {history}");
    t.scroll_to_offset(20);
    assert_eq!(t.display_offset(), 20);
    // Absolute, not relative: the same offset again stays put, and a smaller one moves forward.
    t.scroll_to_offset(20);
    assert_eq!(t.display_offset(), 20);
    t.scroll_to_offset(7);
    assert_eq!(t.display_offset(), 7);
    // Past the history clamps to the oldest row.
    t.scroll_to_offset(u32::MAX);
    assert_eq!(t.display_offset(), history);
    // Zero is the live screen, as `scroll_to_bottom` leaves it.
    t.scroll_to_offset(0);
    assert_eq!(t.display_offset(), 0);
    let mut bottom = term(5, 3, 200, &fifty_lines("\r\n"));
    bottom.scroll(9);
    bottom.scroll_to_bottom();
    assert_eq!(row_starts(&t), row_starts(&bottom));
}
