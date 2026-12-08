//! Word and line spans through `Terminal::span`.

use jetty_vt::{QueryError, SpanKind, Terminal};

#[path = "support/query.rs"]
mod support;

use support::{feed, p, range, term};

const CHARS: &str = "_-./~:@";

fn fed(cols: u16, rows: u16, scrollback: usize, input: &str) -> Terminal {
    let mut t = term(cols, rows, scrollback);
    feed(&mut t, input.as_bytes());
    t
}

type Span = ((i64, u16), (i64, u16));

/// The word span at (`row`, `col`) with `chars` as the word characters.
fn word(t: &Terminal, at: (i64, u16), chars: &str) -> Result<Span, QueryError> {
    let r = t.span(p(t, at.0, at.1), SpanKind::Word, chars)?;
    Ok(range(t, r))
}

fn line(t: &Terminal, at: (i64, u16)) -> Result<Span, QueryError> {
    let r = t.span(p(t, at.0, at.1), SpanKind::Line, "")?;
    Ok(range(t, r))
}

#[test]
fn word_span_uses_word_chars() {
    let t = fed(30, 1, 0, "echo foo_bar/baz.rs  next");
    assert_eq!(word(&t, (0, 9), CHARS).unwrap(), ((0, 5), (0, 18)));
}

#[test]
fn word_span_without_word_chars_stops_at_punctuation() {
    let t = fed(30, 1, 0, "echo foo_bar/baz.rs  next");
    assert_eq!(word(&t, (0, 9), "").unwrap(), ((0, 9), (0, 11)));
}

#[test]
fn word_span_on_blanks_takes_the_blank_run() {
    let t = fed(10, 1, 0, "a   b");
    assert_eq!(word(&t, (0, 2), "").unwrap(), ((0, 1), (0, 3)));
    assert_eq!(word(&t, (0, 7), "").unwrap(), ((0, 5), (0, 9)));
}

#[test]
fn each_punctuation_char_is_its_own_class() {
    let t = fed(10, 1, 0, "a((b(]c");
    assert_eq!(word(&t, (0, 1), "").unwrap(), ((0, 1), (0, 2)));
    assert_eq!(word(&t, (0, 4), "").unwrap(), ((0, 4), (0, 4)));
}

#[test]
fn word_span_crosses_a_soft_wrap() {
    let t = fed(5, 2, 0, "abcdefg h");
    assert_eq!(word(&t, (1, 0), "").unwrap(), ((0, 0), (1, 1)));
    assert_eq!(word(&t, (0, 2), "").unwrap(), ((0, 0), (1, 1)));
}

#[test]
fn word_span_stops_at_a_hard_break() {
    let t = fed(10, 2, 0, "abc\r\ndef");
    assert_eq!(word(&t, (1, 0), "").unwrap(), ((1, 0), (1, 2)));
}

#[test]
fn word_span_keeps_wide_chars_whole() {
    let t = fed(10, 1, 0, "x世 y");
    assert_eq!(word(&t, (0, 2), "").unwrap(), ((0, 0), (0, 2)));
    assert_eq!(word(&t, (0, 1), "").unwrap(), ((0, 0), (0, 2)));
}

#[test]
fn word_span_skips_a_leading_spacer() {
    let t = fed(5, 2, 0, "abcd中e");
    assert_eq!(word(&t, (1, 0), "").unwrap(), ((0, 0), (1, 2)));
    assert_eq!(word(&t, (0, 1), "").unwrap(), ((0, 0), (1, 2)));
}

#[test]
fn word_span_ignores_combining_marks() {
    let t = fed(10, 1, 0, "e\u{301}t x");
    assert_eq!(word(&t, (0, 1), "").unwrap(), ((0, 0), (0, 1)));
}

#[test]
fn line_span_covers_the_logical_line() {
    let t = fed(5, 3, 0, "abcdefg\r\nhi");
    assert_eq!(line(&t, (0, 3)).unwrap(), ((0, 0), (1, 4)));
    assert_eq!(line(&t, (2, 0)).unwrap(), ((2, 0), (2, 4)));
}

#[test]
fn spans_reach_into_history() {
    let t = fed(10, 2, 10, "foo bar\r\nx\r\ny");
    assert_eq!(word(&t, (-1, 5), "").unwrap(), ((-1, 4), (-1, 6)));
}

#[test]
fn span_errors() {
    let mut t = fed(5, 2, 1, "a");
    let q = p(&t, 0, 0);
    feed(&mut t, b"\r\nb\r\nc\r\nd");
    assert_eq!(t.span(q, SpanKind::Word, ""), Err(QueryError::Stale));
    let r = p(&t, 1, 0);
    feed(&mut t, b"\x1b[?1049h");
    assert_eq!(t.span(r, SpanKind::Line, ""), Err(QueryError::OtherScreen));
}
