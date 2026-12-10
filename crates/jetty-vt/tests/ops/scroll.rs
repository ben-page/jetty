//! IND, NEL, RI, SU and SD.

use jetty_vt::Color;

use crate::common::{at, feed, history_text, rows, run, style, text};

#[test]
fn index_scrolls_at_the_bottom_margin() {
    let terminal = run(5, 3, b"\x1b[1;2ra\x1bD\x1bDb");
    assert_eq!(rows(&terminal), ["", " b", ""]);
    assert_eq!(history_text(&terminal).len(), 0);
}

#[test]
fn index_and_reverse_index_outside_the_region() {
    let terminal = run(5, 5, b"\x1b[2;3r\x1b[5;1Ha\x1bD");
    assert_eq!((at(&terminal).0, text(&terminal, 4)), (4, "a".into()));
    assert_eq!(history_text(&terminal).len(), 0);

    let terminal = run(5, 5, b"\x1b[2;3r\x1b[H\x1bM");
    assert_eq!(at(&terminal).0, 0);

    let terminal = run(5, 5, b"\x1b[2;3r\x1b[5;1H\x1bM");
    assert_eq!(at(&terminal).0, 3);
}

#[test]
fn nel_returns_and_scrolls() {
    let terminal = run(5, 2, b"ab\x1bEc\x1bEd");
    assert_eq!(rows(&terminal), ["c", "d"]);
    assert_eq!(history_text(&terminal), ["ab"]);
}

#[test]
fn reverse_index_scrolls_the_region_down() {
    let terminal = run(5, 4, b"a\r\nb\r\nc\r\nd\x1b[2;3r\x1b[2;1H\x1bM");
    assert_eq!(rows(&terminal), ["a", "", "b", "d"]);
}

#[test]
fn su_and_sd_follow_decision_nine() {
    let terminal = run(5, 3, b"a\r\nb\r\nc\x1b[2S");
    assert_eq!(rows(&terminal), ["c", "", ""]);
    assert_eq!(history_text(&terminal), ["a", "b"]);

    let terminal = run(5, 4, b"a\r\nb\r\nc\r\nd\x1b[2;3r\x1b[S");
    assert_eq!(rows(&terminal), ["a", "c", "", "d"]);
    assert_eq!(history_text(&terminal).len(), 0);

    let terminal = run(5, 3, b"a\r\nb\r\nc\x1b[T");
    assert_eq!(rows(&terminal), ["", "a", "b"]);
    assert_eq!(history_text(&terminal).len(), 0);
}

#[test]
fn scrolled_in_rows_take_the_background() {
    let terminal = run(5, 2, b"a\x1b[41m\x1b[T");
    assert_eq!(style(&terminal, 0, 0).bg, Color::Indexed(1));
    let terminal = run(5, 2, b"a\x1b[41m\x1b[S");
    assert_eq!(style(&terminal, 1, 0).bg, Color::Indexed(1));
}

#[test]
fn scroll_pending_wrap() {
    for (bytes, kept) in [
        (&b"\x1bD"[..], false),
        (b"\x1bE", false),
        (b"\x1bM", false),
        (b"\x1b[S", true),
        (b"\x1b[T", true),
    ] {
        let mut input = b"\x1b[2;1Habcde".to_vec();
        input.extend_from_slice(bytes);
        let terminal = run(5, 3, &input);
        assert_eq!(at(&terminal).2, kept, "{}", bytes.escape_ascii());
    }
}

#[test]
fn huge_counts_scroll_the_region_once() {
    let mut input = Vec::new();
    for _ in 0..23 {
        input.extend_from_slice(b"x\r\n");
    }
    input.extend_from_slice(b"x\x1b[65535S");
    let terminal = run(80, 24, &input);
    assert_eq!(history_text(&terminal).len(), 24);
    assert!(rows(&terminal).iter().all(String::is_empty));

    let mut terminal = run(80, 24, &input[..input.len() - 8]);
    feed(&mut terminal, b"\x1b[65535T");
    assert!(rows(&terminal).iter().all(String::is_empty));

    let mut terminal = run(1, 1, b"x\x1b[65535S");
    feed(&mut terminal, b"y\x1b[65535T");
    assert_eq!(rows(&terminal), [""]);
}

#[test]
fn a_region_scroll_by_its_height_or_more_blanks_the_region_and_nothing_else() {
    // Rows 2 to 4 of 5 are the region, three rows high.
    for count in [3, 4, 99] {
        for direction in ['S', 'T'] {
            let input = format!("a\r\nb\r\nc\r\nd\r\ne\x1b[2;4r\x1b[{count}{direction}");
            let terminal = run(5, 5, input.as_bytes());
            assert_eq!(
                rows(&terminal),
                ["a", "", "", "", "e"],
                "CSI {count} {direction}"
            );
            assert!(
                history_text(&terminal).is_empty(),
                "CSI {count} {direction}"
            );
        }
    }
}
