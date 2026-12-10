//! The working folder stored at each shell mark, and a logical line's text with its cell map.

#![allow(
    clippy::unwrap_used,
    clippy::unnecessary_wraps,
    reason = "the helpers fail the test on a bad fixture; `some` mirrors `cwd_at`'s Option for comparisons"
)]

use std::sync::Arc;

use jetty_vt::{Config, LineText, Point, Position, QueryError, Size, Terminal};

use crate::support::{feed, terminal, terminal_with};

fn pos(t: &Terminal, row: i64, col: u16) -> Position {
    t.position_at(Point { row, col }).unwrap()
}

fn cwd_at(t: &Terminal, row: i64) -> Option<Vec<u8>> {
    t.cwd_at(pos(t, row, 0)).unwrap().map(|cwd| cwd.to_vec())
}

fn some(path: &str) -> Option<Vec<u8>> {
    Some(path.as_bytes().to_vec())
}

fn small(scrollback: usize) -> Terminal {
    let mut config = Config::new(Size::new(20, 3));
    config.scrollback = scrollback;
    terminal_with(config)
}

const A: &[u8] = b"\x1b]7;file://h/a\x07\x1b]133;A\x07\x1b]133;C\x07x\r\n";
const B: &[u8] = b"\x1b]7;file://h/b\x07\x1b]133;A\x07\x1b]133;C\x07y\r\n";

#[test]
fn each_mark_keeps_its_folder() {
    let mut t = terminal(20, 10);
    feed(&mut t, A);
    feed(&mut t, B);
    assert_eq!(cwd_at(&t, 0), some("file://h/a"));
    assert_eq!(cwd_at(&t, 1), some("file://h/b"));
}

#[test]
fn a_folder_set_after_the_prompt_mark_applies_to_the_output() {
    let mut t = terminal(20, 10);
    feed(
        &mut t,
        b"\x1b]133;A\x07\x1b]7;file://h/a\x07\x1b]133;C\x07out",
    );
    assert_eq!(cwd_at(&t, 0), some("file://h/a"));
}

#[test]
fn the_latest_mark_on_a_row_wins() {
    let mut t = terminal(20, 10);
    feed(
        &mut t,
        b"\x1b]7;/a\x07\x1b]133;A\x07\x1b]7;/b\x07\x1b]133;B\x07",
    );
    assert_eq!(cwd_at(&t, 0), some("/b"));
}

#[test]
fn no_mark_above_gives_none() {
    let mut t = terminal(20, 10);
    feed(&mut t, b"\x1b]7;/a\x07text\r\nmore");
    assert_eq!(cwd_at(&t, 1), None);
    // A mark below `at` does not count.
    feed(&mut t, b"\r\n\x1b]133;A\x07");
    assert_eq!(cwd_at(&t, 1), None);
}

#[test]
fn a_mark_without_a_folder_answers_none() {
    let mut t = terminal(20, 10);
    feed(&mut t, b"\x1b]7;/a\x07\x1b]133;A\x07\r\n");
    feed(&mut t, b"\x1b]7;\x07\x1b]133;C\x07out\r\nmore");
    assert_eq!(cwd_at(&t, 0), some("/a"));
    assert_eq!(cwd_at(&t, 1), None);
    assert_eq!(cwd_at(&t, 2), None);
}

#[test]
fn an_over_long_or_empty_folder_is_unknown() {
    let mut t = terminal(20, 10);
    feed(&mut t, b"\x1b]7;/a\x07\x1b]133;A\x07\r\n");
    let mut long = b"\x1b]7;file://h/".to_vec();
    long.extend(b"x".repeat(5000));
    long.extend(b"\x07\x1b]133;C\x07out");
    feed(&mut t, &long);
    // The new mark stores nothing, so the older folder answers for its row only.
    assert_eq!(cwd_at(&t, 0), some("/a"));
    let row_one = t.grid().rows()[1].cwd().cloned();
    assert!(row_one.is_none());
    let mut edge = b"\x1b]7;".to_vec();
    edge.extend(b"y".repeat(4096));
    edge.extend(b"\x07\r\n\x1b]133;C\x07");
    feed(&mut t, &edge);
    assert_eq!(t.grid().rows()[2].cwd().map(|c| c.len()), Some(4096));
}

#[test]
fn a_record_leaves_with_its_row() {
    let mut t = small(10);
    feed(&mut t, A);
    assert_eq!(cwd_at(&t, 0), some("file://h/a"));
    for _ in 0..30 {
        feed(&mut t, b"line\r\n");
    }
    let last = pos(&t, 2, 0);
    assert_eq!(t.cwd_at(last), Ok(None));
}

#[test]
fn the_folder_is_found_through_history() {
    let mut t = small(100);
    feed(&mut t, A);
    for _ in 0..30 {
        feed(&mut t, b"line\r\n");
    }
    assert_eq!(cwd_at(&t, 2), some("file://h/a"));
}

#[test]
fn ris_forgets_the_folder() {
    let mut t = terminal(20, 10);
    feed(&mut t, b"\x1b]7;/a\x07\x1bc\x1b]133;A\x07x");
    assert_eq!(cwd_at(&t, 0), None);
}

#[test]
fn marks_share_one_allocation() {
    let mut t = terminal(20, 10);
    feed(&mut t, b"\x1b]7;/a\x07\x1b]133;A\x07\r\n\x1b]133;C\x07");
    let first = t.grid().rows()[0].cwd().unwrap();
    let second = t.grid().rows()[1].cwd().unwrap();
    assert!(Arc::ptr_eq(first, second));
}

#[test]
fn a_narrowing_resize_keeps_the_folder_on_the_marked_row() {
    let mut t = terminal(20, 10);
    feed(
        &mut t,
        b"\x1b]7;file://h/a\x07\x1b]133;A\x07$ abcdefghijklmnopq\r\nnext",
    );
    t.resize(Size::new(5, 10));
    assert_eq!(cwd_at(&t, 0), some("file://h/a"));
    assert_eq!(cwd_at(&t, 3), some("file://h/a"));
}

#[test]
fn cwd_at_looks_at_most_ten_thousand_rows_up() {
    let mut t = small(20_000);
    feed(&mut t, b"\x1b]7;file://h/a\x07\x1b]133;A\x07$\r\n");
    feed(&mut t, "x\r\n".repeat(10_000).as_bytes());
    // The mark is on the oldest row; the cursor's row is 10 001 rows below it.
    let top = -i64::try_from(t.grid().history().len()).unwrap();
    assert_eq!(cwd_at(&t, top), some("file://h/a"));
    assert_eq!(
        cwd_at(&t, top + 9_999),
        some("file://h/a"),
        "the 10 000th row"
    );
    assert_eq!(cwd_at(&t, top + 10_000), None, "past the walk's reach");
}

fn line(t: &Terminal, row: i64, col: u16, rows: usize, bytes: usize) -> (LineText, usize) {
    let mut out = LineText::default();
    let offset = t
        .line_text(pos(t, row, col), rows, bytes, &mut out)
        .unwrap();
    (out, offset)
}

fn cols_of(t: &Terminal, out: &LineText) -> Vec<(usize, i64, u16)> {
    out.starts
        .iter()
        .map(|&(start, p)| {
            let point = t.locate(p).unwrap();
            (start, point.row, point.col)
        })
        .collect()
}

#[test]
fn line_text_joins_soft_wraps() {
    let mut t = terminal(4, 5);
    feed(&mut t, b"abcdefgh");
    let (out, offset) = line(&t, 1, 1, 16, 4096);
    assert_eq!(out.text, "abcdefgh");
    assert_eq!(offset, 5);
    assert_eq!(out.starts.len(), 8);
    let (_, offset) = line(&t, 0, 0, 16, 4096);
    assert_eq!(offset, 0);
}

#[test]
fn line_text_stops_at_a_hard_break() {
    let mut t = terminal(4, 5);
    feed(&mut t, b"abcdef\r\nxyz");
    let (out, _) = line(&t, 0, 0, 16, 4096);
    assert_eq!(out.text, "abcdef");
    let (out, offset) = line(&t, 2, 1, 16, 4096);
    assert_eq!((out.text.as_str(), offset), ("xyz", 1));
}

#[test]
fn line_text_is_bounded() {
    let mut t = terminal(4, 120);
    feed(&mut t, "abcd".repeat(100).as_bytes());
    let (out, offset) = line(&t, 50, 0, 16, 4096);
    assert_eq!(out.text.len(), 64);
    assert_eq!(offset, 28);
    let cells = cols_of(&t, &out);
    assert_eq!(cells[0], (0, 43, 0));
    assert_eq!(cells[63], (63, 58, 3));
}

#[test]
fn the_row_window_shifts_at_the_ends_of_the_line() {
    let mut t = terminal(4, 120);
    feed(&mut t, "abcd".repeat(100).as_bytes());
    let (out, offset) = line(&t, 0, 1, 16, 4096);
    assert_eq!((out.text.len(), offset), (64, 1));
    let (out, offset) = line(&t, 99, 3, 16, 4096);
    assert_eq!((out.text.len(), offset), (64, 63));
    assert_eq!(cols_of(&t, &out)[0], (0, 84, 0));
}

#[test]
fn line_text_is_bounded_in_bytes() {
    let mut t = terminal(100, 5);
    let text: String = ('a'..='z').cycle().take(300).collect();
    feed(&mut t, text.as_bytes());
    let (out, offset) = line(&t, 1, 0, 16, 40);
    assert_eq!(out.text.len(), 40);
    assert_eq!(out.text, text[80..120]);
    assert_eq!(offset, 20);
    assert_eq!(out.starts.len(), 40);
    let first = t.locate(out.starts[0].1).unwrap();
    assert_eq!((first.row, first.col), (0, 80));
    // Near the start the window does not run off the front.
    let (out, offset) = line(&t, 0, 3, 16, 40);
    assert_eq!((out.text, offset), (text[..40].to_owned(), 3));
}

#[test]
fn line_text_says_where_it_cut_the_line() {
    let mut t = terminal(4, 120);
    feed(&mut t, "abcd".repeat(100).as_bytes());
    // Rows: cut at both ends in the middle, at only one end near each end of the line.
    let (out, _) = line(&t, 50, 0, 16, 4096);
    assert_eq!((out.cut_start, out.cut_end), (true, true));
    let (out, _) = line(&t, 0, 1, 16, 4096);
    assert_eq!((out.cut_start, out.cut_end), (false, true));
    let (out, _) = line(&t, 99, 3, 16, 4096);
    assert_eq!((out.cut_start, out.cut_end), (true, false));
    // Bytes.
    let mut t = terminal(100, 5);
    feed(&mut t, "x".repeat(300).as_bytes());
    let (out, _) = line(&t, 1, 0, 16, 40);
    assert_eq!((out.cut_start, out.cut_end), (true, true));
    let (out, _) = line(&t, 0, 3, 16, 40);
    assert_eq!((out.cut_start, out.cut_end), (false, true));
    // A whole line is not cut.
    let mut t = terminal(4, 5);
    feed(&mut t, b"abcdefgh\r\nxyz");
    let (out, _) = line(&t, 1, 1, 16, 4096);
    assert_eq!((out.cut_start, out.cut_end), (false, false));
    let (out, _) = line(&t, 2, 1, 16, 4096);
    assert_eq!((out.cut_start, out.cut_end), (false, false));
}

#[test]
fn line_text_says_a_line_whose_start_was_evicted_is_cut() {
    // Three rows and two of history hold five of the line's ten rows: its first five were evicted.
    let mut t = small(2);
    feed(&mut t, "x".repeat(200).as_bytes());
    let (out, _) = line(&t, -2, 0, 16, 4096);
    assert_eq!((out.cut_start, out.cut_end), (true, false));
    let (out, _) = line(&t, 1, 0, 16, 4096);
    assert_eq!((out.cut_start, out.cut_end), (true, false));
    // A line that began on the oldest row kept is whole, though rows before it were evicted.
    let mut t = small(2);
    feed(&mut t, b"a\r\nb\r\nc\r\nd\r\n");
    feed(&mut t, "y".repeat(50).as_bytes());
    let (out, _) = line(&t, -2, 0, 16, 4096);
    assert_eq!((out.text.as_str(), out.cut_start), ("c", false));
    let (out, _) = line(&t, 0, 0, 16, 4096);
    assert_eq!((out.cut_start, out.cut_end), (false, false));
}

#[test]
fn line_text_maps_wide_cells() {
    let mut t = terminal(10, 3);
    feed(&mut t, "日x".as_bytes());
    let (out, offset) = line(&t, 0, 0, 16, 4096);
    assert_eq!(out.text, "日x");
    assert_eq!(cols_of(&t, &out), [(0, 0, 0), (3, 0, 2)]);
    assert_eq!(offset, 0);
    // The spacer answers for its wide character.
    assert_eq!(line(&t, 0, 1, 16, 4096).1, 0);
    assert_eq!(line(&t, 0, 2, 16, 4096).1, 3);
}

#[test]
fn line_text_keeps_combining_marks_and_inner_blanks() {
    let mut t = terminal(10, 3);
    feed(&mut t, "e\u{301}\x1b[3Cx   ".as_bytes());
    let (out, offset) = line(&t, 0, 4, 16, 4096);
    assert_eq!(out.text, "e\u{301}   x");
    assert_eq!(
        cols_of(&t, &out),
        [(0, 0, 0), (3, 0, 1), (4, 0, 2), (5, 0, 3), (6, 0, 4)]
    );
    assert_eq!(offset, 6);
}

#[test]
fn line_text_past_the_text_is_at_its_end() {
    let mut t = terminal(10, 3);
    feed(&mut t, b"ab");
    let (out, offset) = line(&t, 0, 7, 16, 4096);
    assert_eq!((out.text.as_str(), offset), ("ab", 2));
}

#[test]
fn line_text_reuses_its_buffer() {
    let mut t = terminal(10, 3);
    feed(&mut t, b"hello\r\nworld");
    let mut out = LineText::default();
    t.line_text(pos(&t, 0, 0), 16, 4096, &mut out).unwrap();
    let (text_ptr, starts_ptr) = (out.text.as_ptr(), out.starts.as_ptr());
    let offset = t.line_text(pos(&t, 1, 2), 16, 4096, &mut out).unwrap();
    assert_eq!((out.text.as_str(), offset), ("world", 2));
    assert_eq!(
        (out.text.as_ptr(), out.starts.as_ptr()),
        (text_ptr, starts_ptr)
    );
}

#[test]
fn line_text_errors_on_a_stale_position() {
    let mut t = small(0);
    let old = pos(&t, 0, 0);
    for _ in 0..10 {
        feed(&mut t, b"line\r\n");
    }
    let mut out = LineText::default();
    assert_eq!(t.line_text(old, 16, 4096, &mut out), Err(QueryError::Stale));
    assert_eq!(t.cwd_at(old), Err(QueryError::Stale));
}

#[test]
fn a_later_folderless_mark_wins_when_reflow_merges_rows() {
    let mut t = terminal(5, 10);
    feed(&mut t, b"\x1b]7;/a\x07\x1b]133;A\x07$ abcd");
    feed(&mut t, b"\x1b]7;\x07\x1b]133;C\x07ef");
    assert!(t.grid().rows()[0].wraps());
    assert_eq!(cwd_at(&t, 0), some("/a"));
    assert_eq!(cwd_at(&t, 1), None);
    t.resize(Size::new(20, 10));
    assert!(!t.grid().rows()[0].wraps());
    assert_eq!(cwd_at(&t, 0), None);
}

#[test]
fn the_alternate_screen_has_its_own_marks() {
    let mut t = terminal(20, 5);
    feed(&mut t, A);
    feed(
        &mut t,
        b"\x1b[?1049h\x1b]7;file://h/alt\x07\x1b]133;A\x07vim",
    );
    // The cursor keeps its row across the switch, so the mark is on row 1 of the alternate screen.
    assert_eq!(cwd_at(&t, 0), None);
    assert_eq!(cwd_at(&t, 1), some("file://h/alt"));
    feed(&mut t, b"\x1b[?1049l");
    assert_eq!(cwd_at(&t, 0), some("file://h/a"));
    assert_eq!(cwd_at(&t, 1), some("file://h/a"));
}

#[test]
fn line_text_walks_a_long_line_only_near_at() {
    let mut t = terminal(4, 1200);
    feed(&mut t, "abcd".repeat(1000).as_bytes());
    let (out, offset) = line(&t, 500, 0, 16, 4096);
    assert_eq!((out.text.len(), offset), (64, 28));
    assert_eq!(cols_of(&t, &out)[0], (0, 493, 0));
}
