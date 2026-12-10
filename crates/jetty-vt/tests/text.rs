//! Stream and block text extraction through `Terminal::text`.

use jetty_vt::{Position, QueryError, Size, Terminal, TextProgress, TextShape};

#[path = "support/common.rs"]
mod common;
#[path = "support/query.rs"]
mod support;

use common::{fed, feed, terminal_with_scrollback};
use support::{at, p, text_all};

const S: TextShape = TextShape::Stream;
const B: TextShape = TextShape::Block;

/// The text from `a` to `b` (row, column), extracted as `shape`.
fn extract(
    t: &Terminal,
    a: (i64, u16),
    b: (i64, u16),
    shape: TextShape,
) -> Result<String, QueryError> {
    text_all(t, p(t, a.0, a.1), p(t, b.0, b.1), shape)
}

#[test]
fn stream_joins_soft_wraps() {
    let t = fed(5, 3, 0, "abcdefgh");
    assert_eq!(extract(&t, (0, 0), (1, 4), S).unwrap(), "abcdefgh");
}

/// Issue #252: RI drops the continuation of the row that lands on the region's last line, so that row must stop
/// wrapping; otherwise the row written below it later joins it as one line.
#[test]
fn reverse_index_does_not_join_unrelated_rows() {
    let mut t = fed(5, 3, 0, "x\r\nabcdefg\x1b[H\x1bM\x1b[3;1H\nZZ");
    assert_eq!(extract(&t, (0, 0), (2, 4), S).unwrap(), "x\nabcde\nZZ");
    t.resize(Size::new(10, 3));
    assert_eq!(extract(&t, (0, 0), (2, 9), S).unwrap(), "x\nabcde\nZZ");
}

/// Issue #252: RI at the top of the screen replaces live row 0, which the newest history row wrapped onto; that row
/// must stop wrapping, and the positions of the text before it stay where they were.
#[test]
fn reverse_index_at_the_top_does_not_join_a_history_row() {
    let mut t = fed(5, 3, 10, "1\r\n2\r\n3\r\nabcdefg\r\nq\r\nr");
    let (three, c) = (p(&t, -2, 0), p(&t, -1, 2));
    feed(&mut t, b"\x1b[H\x1bMZZ");
    assert_eq!(extract(&t, (-1, 0), (1, 4), S).unwrap(), "abcde\nZZ\nfg");
    assert_eq!((at(&t, three), at(&t, c)), ((-2, 0), (-1, 2)));
    assert_eq!(text_all(&t, three, c, S).unwrap(), "3\nabc");
    let zz = p(&t, 0, 0);
    assert!(zz != three && zz != c, "a new line takes a new number");
    t.resize(Size::new(10, 3));
    assert_eq!(text_all(&t, three, zz, S).unwrap(), "3\nabcde\nZ");
}

/// Issue #252: a linefeed on the bottom margin of a region at the top drops live row 0 instead of sending it to
/// history, so the newest history row must stop wrapping.
#[test]
fn a_linefeed_in_a_region_at_the_top_does_not_join_a_history_row() {
    let t = fed(
        5,
        3,
        10,
        "1\r\n2\r\n3\r\nabcdefg\r\nq\r\nr\x1b[1;2r\x1b[2;1H\nZZ",
    );
    assert_eq!(extract(&t, (-1, 0), (1, 4), S).unwrap(), "abcde\nq\nZZ");
}

/// A row that soft-wraps on the bottom margin scrolls up and still continues on the row that opens below it.
#[test]
fn autowrap_at_the_bottom_margin_still_wraps() {
    let t = fed(5, 3, 0, "\r\n\r\nabcdefgh");
    assert_eq!(extract(&t, (1, 0), (2, 4), S).unwrap(), "abcdefgh");
    let t = fed(5, 3, 0, "\r\n\r\nabcd中");
    assert_eq!(extract(&t, (1, 0), (2, 4), S).unwrap(), "abcd中");
    let t = fed(5, 3, 0, "\x1b[1;2r\r\nabcdefgh");
    assert_eq!(extract(&t, (0, 0), (1, 4), S).unwrap(), "abcdefgh");
    let t = fed(5, 3, 0, "\x1b[1;2r\r\nabcd中");
    assert_eq!(extract(&t, (0, 0), (1, 4), S).unwrap(), "abcd中");
    let t = fed(5, 1, 0, "abcdefgh");
    assert_eq!(extract(&t, (0, 0), (0, 4), S).unwrap(), "fgh");
    let t = fed(5, 1, 10, "abcdefgh");
    assert_eq!(extract(&t, (-1, 0), (0, 4), S).unwrap(), "abcdefgh");
}

#[test]
fn stream_turns_hard_breaks_into_newlines() {
    let t = fed(10, 3, 0, "ab\r\ncd");
    assert_eq!(extract(&t, (0, 0), (1, 9), S).unwrap(), "ab\ncd");
}

#[test]
fn stream_drops_trailing_blanks_but_keeps_inner_ones() {
    let t = fed(10, 2, 0, "ab   c   \r\nd");
    assert_eq!(extract(&t, (0, 0), (1, 9), S).unwrap(), "ab   c\nd");
}

/// Issue #252: a stream selection that ends inside a line's text keeps every cell it covers, blanks included.
#[test]
fn a_stream_selection_keeps_its_last_space() {
    let t = fed(30, 2, 0, "git commit -m \"x\"");
    assert_eq!(extract(&t, (0, 0), (0, 13), S).unwrap(), "git commit -m ");
}

#[test]
fn a_stream_selection_into_the_blank_tail_drops_the_tail() {
    let t = fed(30, 2, 0, "git commit -m \"x\"");
    assert_eq!(
        extract(&t, (0, 0), (0, 29), S).unwrap(),
        "git commit -m \"x\""
    );
}

#[test]
fn a_stream_selection_of_one_blank_between_words_keeps_it() {
    let t = fed(30, 2, 0, "git commit -m \"x\"");
    assert_eq!(extract(&t, (0, 3), (0, 3), S).unwrap(), " ");
}

#[test]
fn a_stream_selection_of_blanks_only_keeps_them() {
    let t = fed(30, 1, 0, "a    b");
    assert_eq!(extract(&t, (0, 1), (0, 3), S).unwrap(), "   ");
}

#[test]
fn a_stream_selection_ending_at_a_soft_wrap_keeps_the_blank() {
    let wrapped = fed(5, 2, 0, "abcd efgh");
    assert_eq!(extract(&wrapped, (0, 0), (0, 4), S).unwrap(), "abcd ");
}

#[test]
fn a_stream_selection_ending_inside_a_tab_drops_the_tab_and_keeps_the_blank_before_it() {
    let tab = fed(20, 1, 0, "a \tb");
    assert_eq!(extract(&tab, (0, 0), (0, 3), S).unwrap(), "a ");
}

#[test]
fn a_block_selection_still_drops_trailing_blanks() {
    // A resumed extraction whose chunk ends on a row's kept blank is covered by its own test below.
    let t = fed(30, 2, 0, "git commit -m \"x\"");
    assert_eq!(extract(&t, (0, 0), (0, 13), B).unwrap(), "git commit -m");
}

/// Issue #252: a chunk that ends on a row's kept blank (a soft-wrapped row) loses nothing across the resume.
#[test]
fn a_resumed_copy_keeps_a_space_at_a_chunk_boundary() {
    // The resumed chunk is row 1, which the selection ends inside, on a blank.
    let t = fed(5, 3, 0, "abcdefg h");
    let (from, to) = (p(&t, 0, 0), p(&t, 1, 2));
    let (text, calls) = chunked(&t, from, to, S).unwrap();
    assert_eq!(text, "abcdefg ");
    assert!(calls >= 2, "the extraction never resumed: {calls} call");
    // A soft-wrapped row ending in a blank at the boundary.
    let t = fed(5, 3, 0, "abcd efgh");
    let (text, calls) = chunked(&t, p(&t, 0, 0), p(&t, 1, 2), S).unwrap();
    assert_eq!(text, "abcd efg");
    assert!(calls >= 2);
    // A hard-wrapped row selected through its inner blank, then a second row.
    let t = fed(10, 3, 0, "ab c  \r\nd");
    let (text, calls) = chunked(&t, p(&t, 0, 0), p(&t, 1, 0), S).unwrap();
    assert_eq!(text, "ab c\nd");
    assert!(calls >= 2);
}

#[test]
fn stream_keeps_blanks_at_a_soft_wrap() {
    let t = fed(5, 2, 0, "abcd efgh");
    assert_eq!(extract(&t, (0, 0), (1, 4), S).unwrap(), "abcd efgh");
}

#[test]
fn stream_starts_and_ends_mid_row() {
    let t = fed(10, 2, 0, "abcdef\r\nghijkl");
    assert_eq!(extract(&t, (0, 2), (1, 3), S).unwrap(), "cdef\nghij");
}

#[test]
fn empty_rows_are_empty_lines() {
    let t = fed(5, 3, 0, "a\r\n\r\nb");
    assert_eq!(extract(&t, (0, 0), (2, 4), S).unwrap(), "a\n\nb");
}

#[test]
fn reversed_endpoints_are_ordered() {
    let t = fed(10, 2, 0, "abcdef\r\nghijkl");
    assert_eq!(extract(&t, (1, 3), (0, 2), S).unwrap(), "cdef\nghij");
}

#[test]
fn block_takes_a_rectangle() {
    let t = fed(10, 3, 0, "abcdef\r\nghijkl\r\nmnopqr");
    for (a, b) in [((0, 1), (2, 3)), ((2, 3), (0, 1)), ((0, 3), (2, 1))] {
        assert_eq!(extract(&t, a, b, B).unwrap(), "bcd\nhij\nnop");
    }
}

#[test]
fn block_does_not_join_soft_wraps() {
    let t = fed(5, 2, 0, "abcdefgh");
    assert_eq!(extract(&t, (0, 0), (1, 4), B).unwrap(), "abcde\nfgh");
}

#[test]
fn block_drops_trailing_blanks_on_a_soft_wrapped_row() {
    let t = fed(5, 2, 0, "ab   cd");
    assert_eq!(extract(&t, (0, 0), (1, 4), B).unwrap(), "ab\ncd");
    assert_eq!(extract(&t, (0, 1), (1, 4), B).unwrap(), "b\nd");
}

#[test]
fn block_drops_a_tab_that_crosses_its_right_edge() {
    let t = fed(10, 2, 0, "a\tbcdefghij");
    assert_eq!(extract(&t, (0, 0), (1, 4), B).unwrap(), "a\ndefgh");
    let t = fed(20, 2, 0, "a\tb\r\nxyz\tw");
    assert_eq!(extract(&t, (0, 0), (1, 4), B).unwrap(), "a\nxyz");
    assert_eq!(extract(&t, (0, 0), (1, 8), B).unwrap(), "a\tb\nxyz\tw");
}

#[test]
fn block_edges_keep_wide_chars_whole() {
    let t = fed(10, 2, 0, "a中b\r\nxyzw");
    assert_eq!(extract(&t, (0, 2), (1, 2), B).unwrap(), "中\nz");
}

#[test]
fn a_spacer_endpoint_maps_to_its_wide_char() {
    let t = fed(10, 1, 0, "a中b");
    assert_eq!(extract(&t, (0, 2), (0, 2), S).unwrap(), "中");
    assert_eq!(extract(&t, (0, 0), (0, 1), S).unwrap(), "a中");
    assert_eq!(extract(&t, (0, 2), (0, 3), S).unwrap(), "中b");
}

#[test]
fn zero_width_marks_are_kept() {
    let t = fed(5, 1, 0, "e\u{301}x");
    assert_eq!(extract(&t, (0, 0), (0, 1), S).unwrap(), "e\u{301}x");
}

#[test]
fn a_leading_spacer_is_not_text() {
    let t = fed(5, 2, 0, "abcd中");
    assert_eq!(extract(&t, (0, 0), (1, 1), S).unwrap(), "abcd中");
}

#[test]
fn tabs_are_restored() {
    let t = fed(20, 2, 0, "a\tb\r\n\tc");
    assert_eq!(extract(&t, (0, 0), (1, 19), S).unwrap(), "a\tb\n\tc");
    assert_eq!(extract(&t, (0, 0), (0, 8), B).unwrap(), "a\tb");
}

#[test]
fn a_tab_over_existing_text_is_not_restored() {
    let t = fed(20, 1, 0, "abcdefghij\r\tX");
    assert_eq!(extract(&t, (0, 0), (0, 19), S).unwrap(), "abcdefghXj");
}

#[test]
fn a_tab_clamped_to_the_last_column_is_restored() {
    let t = fed(10, 1, 0, "a\t\t\t\tb");
    assert_eq!(extract(&t, (0, 0), (0, 9), S).unwrap(), "a\t\tb");
}

#[test]
fn a_selection_ending_inside_a_tab_drops_the_tab() {
    let t = fed(20, 2, 0, "a\tb\r\n\tc");
    assert_eq!(extract(&t, (0, 0), (0, 3), S).unwrap(), "a");
    assert_eq!(extract(&t, (0, 0), (1, 3), B).unwrap(), "a\n");
}

#[test]
fn a_tab_start_overwritten_is_spaces() {
    let t = fed(20, 1, 0, "a\t\x1b[2GX");
    assert_eq!(extract(&t, (0, 0), (0, 19), S).unwrap(), "aX");
}

#[test]
fn a_tab_overwritten_inside_its_span_is_spaces() {
    let t = fed(20, 1, 0, "a\tb\x1b[4GX");
    assert_eq!(extract(&t, (0, 0), (0, 19), S).unwrap(), "a  X    b");
}

#[test]
fn history_rows_are_text() {
    let t = fed(5, 2, 10, "a\r\nb\r\nc");
    assert_eq!(extract(&t, (-1, 0), (1, 0), S).unwrap(), "a\nb\nc");
}

#[test]
fn positions_follow_their_text_into_history() {
    let mut t = fed(10, 2, 10, "ab");
    let (from, to) = (p(&t, 0, 0), p(&t, 0, 1));
    feed(&mut t, b"\r\nc\r\nd\r\n");
    assert_eq!(text_all(&t, from, to, S).unwrap(), "ab");
    assert_eq!(at(&t, from), (-2, 0));
}

#[test]
fn positions_follow_reflow() {
    let mut t = fed(10, 3, 10, "abcdefghijkl");
    let (from, to) = (p(&t, 0, 0), p(&t, 1, 1));
    t.resize(Size::new(5, 3));
    assert_eq!(text_all(&t, from, to, S).unwrap(), "abcdefghijkl");
}

#[test]
fn budget_chunks_and_resumes() {
    let mut t = terminal_with_scrollback(5, 10, 0);
    feed(
        &mut t,
        b"r0\r\nr1\r\nr2\r\nr3\r\nr4\r\nr5\r\nr6\r\nr7\r\nr8\r\nr9",
    );
    let (mut from, mut to) = (p(&t, 0, 0), p(&t, 9, 4));
    let mut out = String::new();
    let TextProgress::More { from: next, .. } = t.text(from, to, S, 3, &mut out).unwrap() else {
        panic!("the first call must run out of budget");
    };
    assert_eq!((out.as_str(), at(&t, next)), ("r0\nr1\nr2\n", (3, 0)));
    let mut out = String::new();
    let mut calls = 0;
    loop {
        calls += 1;
        match t.text(from, to, S, 3, &mut out).unwrap() {
            TextProgress::More { from: f, to: u } => (from, to) = (f, u),
            TextProgress::Done => break,
        }
    }
    assert_eq!(calls, 4);
    assert_eq!(out, "r0\nr1\nr2\nr3\nr4\nr5\nr6\nr7\nr8\nr9");
}

#[test]
fn block_chunks_keep_the_rectangle() {
    let t = fed(10, 4, 0, "abcd\r\nefgh\r\nijkl\r\nmnop");
    let (mut from, mut to) = (p(&t, 0, 1), p(&t, 3, 2));
    let mut out = String::new();
    let mut calls = 0;
    while let TextProgress::More { from: f, to: u } = t.text(from, to, B, 1, &mut out).unwrap() {
        (from, to) = (f, u);
        calls += 1;
    }
    assert_eq!((calls + 1, out.as_str()), (4, "bc\nfg\njk\nno"));
}

#[test]
fn block_chunks_keep_the_rectangle_when_the_start_is_the_right_edge() {
    let t = fed(10, 3, 0, "abcd\r\nefgh\r\nijkl");
    let (mut from, mut to) = (p(&t, 0, 2), p(&t, 2, 1));
    let mut out = String::new();
    while let TextProgress::More { from: f, to: u } = t.text(from, to, B, 1, &mut out).unwrap() {
        (from, to) = (f, u);
    }
    assert_eq!(out, "bc\nfg\njk");
}

/// Runs `text` in one-row chunks, feeding each `More` back in, and gives the text and the number of calls.
fn chunked(
    t: &Terminal,
    from: Position,
    to: Position,
    shape: TextShape,
) -> Result<(String, usize), QueryError> {
    let (mut from, mut to) = (from, to);
    let mut out = String::new();
    for calls in 1..=20 {
        match t.text(from, to, shape, 1, &mut out)? {
            TextProgress::More { from: f, to: u } => (from, to) = (f, u),
            TextProgress::Done => return Ok((out, calls)),
        }
    }
    panic!("the chunked extraction never finished: {out:?}");
}

#[test]
fn a_reversed_stream_resumes_to_the_end() {
    let t = fed(10, 4, 0, "abcd\r\nefgh\r\nijkl\r\nmnop");
    let (from, to) = (p(&t, 2, 1), p(&t, 0, 2));
    assert_eq!(
        chunked(&t, from, to, S).unwrap(),
        ("cd\nefgh\nij".to_owned(), 3)
    );
}

#[test]
fn a_reversed_block_resumes_to_the_end() {
    let t = fed(10, 4, 0, "abcd\r\nefgh\r\nijkl\r\nmnop");
    let (from, to) = (p(&t, 3, 2), p(&t, 0, 1));
    assert_eq!(
        chunked(&t, from, to, B).unwrap(),
        ("bc\nfg\njk\nno".to_owned(), 4)
    );
    let (from, to) = (p(&t, 3, 1), p(&t, 0, 2));
    assert_eq!(
        chunked(&t, from, to, B).unwrap(),
        ("bc\nfg\njk\nno".to_owned(), 4)
    );
}

#[test]
fn budget_zero_moves_one_row() {
    let t = fed(5, 3, 0, "a\r\nb\r\nc");
    let (mut from, mut to) = (p(&t, 0, 0), p(&t, 2, 4));
    let mut out = String::new();
    let TextProgress::More {
        from: next,
        to: end,
    } = t.text(from, to, S, 0, &mut out).unwrap()
    else {
        panic!("a zero budget still moves one row and then stops");
    };
    assert_eq!(out, "a\n");
    (from, to) = (next, end);
    let mut calls = 1;
    while let TextProgress::More { from: f, to: u } = t.text(from, to, S, 0, &mut out).unwrap() {
        (from, to) = (f, u);
        calls += 1;
    }
    assert_eq!((calls + 1, out.as_str()), (3, "a\nb\nc"));
}

#[test]
fn stale_and_other_screen_positions_are_errors() {
    let mut t = fed(5, 2, 1, "a");
    let q = p(&t, 0, 0);
    feed(&mut t, b"\r\nb\r\nc\r\nd");
    let mut out = String::new();
    assert_eq!(t.text(q, q, S, 64, &mut out), Err(QueryError::Stale));
    let r = p(&t, 1, 0);
    feed(&mut t, b"\x1b[?1049h");
    assert_eq!(t.text(r, r, S, 64, &mut out), Err(QueryError::OtherScreen));
    let s = p(&t, 0, 0);
    assert_eq!(t.text(r, s, S, 64, &mut out), Err(QueryError::OtherScreen));
    assert_eq!(t.text(s, r, S, 64, &mut out), Err(QueryError::OtherScreen));
}

#[test]
fn a_stale_resume_position_is_an_error() {
    let mut t = fed(5, 3, 2, "r0\r\nr1\r\nr2\r\nr3\r\nr4");
    let to = p(&t, 2, 4);
    let mut out = String::new();
    let TextProgress::More { from: q, to: end } = t.text(p(&t, -2, 0), to, S, 1, &mut out).unwrap()
    else {
        panic!("one row of budget cannot cover five rows");
    };
    feed(&mut t, b"\r\nx\r\nx\r\nx\r\nx");
    assert_eq!(t.text(q, end, S, 1, &mut out), Err(QueryError::Stale));
}

#[test]
fn a_megabyte_line_is_chunked_linearly() {
    let mut t = terminal_with_scrollback(100, 10, 20_000);
    feed(&mut t, "a".repeat(1_000_000).as_bytes());
    feed(&mut t, b"\r\nb");
    let (mut from, mut to) = (p(&t, -9991, 0), p(&t, 8, 99));
    let mut out = String::new();
    let mut calls = 1;
    while let TextProgress::More { from: f, to: u } = t.text(from, to, S, 64, &mut out).unwrap() {
        (from, to) = (f, u);
        calls += 1;
    }
    assert_eq!(calls, 157);
    assert_eq!(out, "a".repeat(1_000_000));
}
