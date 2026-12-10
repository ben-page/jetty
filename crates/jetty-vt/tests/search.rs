//! Search over scrollback and screen through `Terminal::search`.

use jetty_vt::{CaseMode, Direction, PatternKind, QueryError, Search, SearchStep, Terminal};

#[path = "support/common.rs"]
mod common;
#[path = "support/query.rs"]
mod support;

use common::{fed, feed, terminal_with_scrollback};
use support::{at, p};

use CaseMode::{Insensitive, Sensitive, Smart};
use Direction::{Backward as Bk, Forward as F};
use PatternKind::{Literal as Lit, Regex as Re};

type Span = ((i64, u16), (i64, u16));

/// The first match of a case-sensitive `pattern` from `from`.
fn find(
    t: &Terminal,
    pattern: &str,
    kind: PatternKind,
    from: (i64, u16),
    direction: Direction,
) -> Option<Span> {
    find_case(t, pattern, kind, Sensitive, from, direction)
}

fn find_case(
    t: &Terminal,
    pattern: &str,
    kind: PatternKind,
    case: CaseMode,
    from: (i64, u16),
    direction: Direction,
) -> Option<Span> {
    support::find(t, pattern, kind, case, from, direction)
}

#[expect(
    clippy::unwrap_used,
    reason = "a pattern that does not compile fails the test"
)]
fn search(pattern: &str) -> Search {
    Search::new(pattern, Lit, Sensitive).unwrap()
}

#[test]
fn forward_finds_the_first_match_after_from() {
    let t = fed(20, 3, 0, "foo bar\r\nbar baz");
    assert_eq!(find(&t, "bar", Lit, (0, 0), F), Some(((0, 4), (0, 6))));
}

#[test]
fn from_itself_is_excluded() {
    let t = fed(20, 3, 0, "foo bar\r\nbar baz");
    assert_eq!(find(&t, "bar", Lit, (0, 4), F), Some(((1, 0), (1, 2))));
}

#[test]
fn backward_finds_the_last_match_before_from() {
    let t = fed(20, 3, 0, "foo bar\r\nbar baz");
    assert_eq!(find(&t, "bar", Lit, (1, 0), Bk), Some(((0, 4), (0, 6))));
    assert_eq!(find(&t, "bar", Lit, (2, 0), Bk), Some(((1, 0), (1, 2))));
}

#[test]
fn matches_cross_a_soft_wrap() {
    let t = fed(5, 2, 0, "abcdefgh");
    assert_eq!(find(&t, "def", Lit, (0, 0), F), Some(((0, 3), (1, 0))));
}

#[test]
fn matches_never_cross_a_hard_break() {
    let t = fed(10, 2, 0, "abc\r\ndef");
    assert_eq!(find(&t, "cd", Lit, (0, 0), F), None);
    assert_eq!(find(&t, "de", Lit, (0, 0), F), Some(((1, 0), (1, 1))));
}

#[test]
fn searches_scrollback() {
    let t = fed(10, 2, 10, "needle\r\na\r\nb\r\nc");
    assert_eq!(
        find(&t, "needle", Lit, (1, 0), Bk),
        Some(((-2, 0), (-2, 5)))
    );
}

#[test]
fn smart_case() {
    let t = fed(10, 1, 0, "xFoo foo");
    assert_eq!(
        find_case(&t, "foo", Lit, Smart, (0, 0), F),
        Some(((0, 1), (0, 3)))
    );
    let t = fed(10, 1, 0, "xfoo Foo");
    assert_eq!(
        find_case(&t, "Foo", Lit, Smart, (0, 0), F),
        Some(((0, 5), (0, 7)))
    );
}

#[test]
fn insensitive_folds_unicode() {
    let t = fed(10, 1, 0, "x\u{c9}COLE");
    assert_eq!(
        find_case(&t, "\u{e9}cole", Lit, Insensitive, (0, 0), F),
        Some(((0, 1), (0, 5)))
    );
}

#[test]
fn literal_is_not_a_regex() {
    let t = fed(10, 1, 0, "xabc a.c");
    assert_eq!(find(&t, "a.c", Lit, (0, 0), F), Some(((0, 5), (0, 7))));
    assert_eq!(find(&t, "a.c", Re, (0, 0), F), Some(((0, 1), (0, 3))));
}

#[test]
fn regex_classes() {
    let t = fed(10, 1, 0, "x a1 b22");
    assert_eq!(find(&t, r"[a-z]\d+", Re, (0, 0), F), Some(((0, 2), (0, 3))));
    assert_eq!(find(&t, r"[a-z]\d+", Re, (0, 2), F), Some(((0, 5), (0, 7))));
}

#[test]
fn wide_chars_are_one_char_and_ends_name_the_spacer() {
    let t = fed(10, 1, 0, "x中文y");
    assert_eq!(find(&t, "文y", Lit, (0, 0), F), Some(((0, 3), (0, 5))));
    assert_eq!(find(&t, "中", Lit, (0, 0), F), Some(((0, 1), (0, 2))));
    assert_eq!(find(&t, "x.文", Re, (0, 9), Bk), Some(((0, 0), (0, 4))));
}

#[test]
fn combining_marks_are_part_of_the_text() {
    let t = fed(10, 1, 0, "xe\u{301}");
    assert_eq!(find(&t, "e\u{301}", Lit, (0, 0), F), Some(((0, 1), (0, 1))));
}

#[test]
fn trailing_blanks_are_not_text() {
    let t = fed(10, 2, 0, "ab   \r\ncd");
    assert_eq!(find(&t, "b $", Re, (0, 0), F), None);
    assert_eq!(find(&t, "b$", Re, (0, 0), F), Some(((0, 1), (0, 1))));
    let t = fed(5, 2, 0, "abcd efgh");
    assert_eq!(find(&t, "d e", Lit, (0, 0), F), Some(((0, 3), (1, 0))));
}

#[test]
fn anchors_match_logical_line_ends() {
    let t = fed(5, 2, 0, "abcdefgh");
    assert_eq!(find(&t, "^abc", Re, (1, 4), Bk), Some(((0, 0), (0, 2))));
    assert_eq!(find(&t, "^f", Re, (1, 4), Bk), None);
    assert_eq!(find(&t, "fgh$", Re, (1, 4), Bk), Some(((1, 0), (1, 2))));
}

#[test]
fn empty_matches_are_never_reported() {
    let t = fed(10, 1, 0, "aaxx");
    assert_eq!(find(&t, "x*", Re, (0, 0), F), Some(((0, 2), (0, 3))));
    for pattern in ["^", "$", ""] {
        assert_eq!(find(&t, pattern, Re, (0, 0), F), None, "{pattern:?}");
        assert_eq!(find(&t, pattern, Re, (0, 9), Bk), None, "{pattern:?}");
    }
}

#[test]
fn an_empty_match_inside_a_multibyte_char_does_not_panic() {
    let t = fed(10, 1, 0, "a\u{e9}b");
    assert_eq!(find(&t, r"(?-u:\B)", Re, (0, 0), F), None);
    assert_eq!(find(&t, r"(?-u:\B)", Re, (0, 9), Bk), None);
}

#[test]
fn a_match_at_a_line_start_is_found_after_resuming() {
    let t = fed(10, 5, 0, "aaa\r\nbbb\r\nneedle");
    let s = search("needle");
    let SearchStep::More(q) = t.search(&s, p(&t, 0, 0), F, 1).unwrap() else {
        panic!("expected More");
    };
    assert_eq!(at(&t, q), (1, 9));
    let SearchStep::Found(r) = t.search(&s, q, F, 1).unwrap() else {
        panic!("expected Found");
    };
    assert_eq!(support::range(&t, r), ((2, 0), (2, 5)));

    let t = fed(10, 5, 0, "needle\r\nbbb\r\naaa");
    let SearchStep::More(q) = t.search(&s, p(&t, 2, 0), Bk, 1).unwrap() else {
        panic!("expected More");
    };
    assert_eq!(at(&t, q), (1, 0));
    let SearchStep::Found(r) = t.search(&s, q, Bk, 1).unwrap() else {
        panic!("expected Found");
    };
    assert_eq!(support::range(&t, r), ((0, 0), (0, 5)));
}

#[test]
fn search_resumes_until_found() {
    let input = format!("needle\r\n{}y", "x\r\n".repeat(100));
    let t = fed(10, 5, 200, &input);
    assert_eq!(
        find(&t, "needle", Lit, (4, 0), Bk),
        Some(((-97, 0), (-97, 5)))
    );
    let step = t.search(&search("needle"), p(&t, 4, 0), Bk, 64).unwrap();
    assert!(matches!(step, SearchStep::More(_)), "{step:?}");
}

#[test]
fn not_found_at_the_ends() {
    let t = fed(10, 2, 0, "abc");
    let zzz = search("zzz");
    assert_eq!(t.search(&zzz, p(&t, 1, 9), F, 64), Ok(SearchStep::NotFound));
    assert_eq!(
        t.search(&zzz, p(&t, 0, 0), Bk, 64),
        Ok(SearchStep::NotFound)
    );
    let SearchStep::Found(r) = t.search(&search("abc"), p(&t, 1, 9), Bk, 64).unwrap() else {
        panic!("expected Found");
    };
    assert_eq!(support::range(&t, r), ((0, 0), (0, 2)));
}

#[test]
fn a_stale_from_is_an_error() {
    let mut t = terminal_with_scrollback(10, 2, 2);
    feed(&mut t, b"first");
    let stale = p(&t, 0, 0);
    feed(&mut t, "\r\nb\r\nc\r\nd\r\ne\r\nf".as_bytes());
    assert_eq!(t.search(&search("x"), stale, F, 64), Err(QueryError::Stale));
    let primary = p(&t, 0, 0);
    feed(&mut t, b"\x1b[?1049h");
    assert_eq!(
        t.search(&search("x"), primary, F, 64),
        Err(QueryError::OtherScreen)
    );
}

#[test]
fn a_megabyte_line_is_searched_in_one_call() {
    let input = format!("{}b", "a".repeat(1_000_000));
    let t = fed(100, 10, 20_000, &input);
    let ab = search("ab");
    let expected = ((8, 99), (9, 0));
    let SearchStep::Found(r) = t.search(&ab, p(&t, 9, 99), Bk, 64).unwrap() else {
        panic!("backward: expected Found in one call");
    };
    assert_eq!(support::range(&t, r), expected);
    let SearchStep::Found(r) = t.search(&ab, p(&t, -9991, 0), F, 64).unwrap() else {
        panic!("forward: expected Found in one call");
    };
    assert_eq!(support::range(&t, r), expected);
}

/// The message of the error `Search::new` gives for a regex `pattern`.
#[expect(clippy::unwrap_used, reason = "a pattern that compiles fails the test")]
fn pattern_error(pattern: &str) -> String {
    Search::new(pattern, Re, Sensitive).unwrap_err().to_string()
}

#[test]
fn an_oversized_counted_repetition_is_too_large() {
    // About a million NFA states: bounded even without a limit, so a missing limit fails here, not in a build
    // that would exhaust memory.
    let message = pattern_error("a{1000}{1000}");
    assert!(message.contains("too large"), "{message}");
    let message = pattern_error(r"\pL{9999}{9999}");
    assert!(message.contains("too large"), "{message}");
}

#[test]
fn the_largest_wire_literal_still_compiles() {
    // 4,096 bytes is `MAX_SEARCH_PATTERN`, which this crate cannot name.
    let literal = "ſKÅǅ".repeat(4096 / "ſKÅǅ".len());
    assert!(literal.len() <= 4096 && literal.len() > 4090);
    assert!(Search::new(&literal, Lit, Insensitive).is_ok());
    assert!(Search::new(r"\w+\s+\pL+", Re, Sensitive).is_ok());
}

#[test]
fn a_match_does_not_cross_a_line_a_row_move_ended() {
    // Row 0 wraps into row 1 until a reverse index at the top moves the rows down and ends that line.
    let t = fed(5, 3, 0, "x\r\nabcdefg\x1b[H\x1bM\x1b[3;1H\nZZ");
    assert_eq!(find(&t, "eZ", Lit, (0, 0), F), None);
    assert!(find(&t, "ZZ", Lit, (0, 0), F).is_some());
}
