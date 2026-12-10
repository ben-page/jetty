//! The viewport text accessor.

use super::{feed, term};

#[test]
fn viewport_text_joins_rows_with_newlines() {
    let mut t = term();
    feed(&mut t, "one\r\ntwo  \r\nthree");
    assert_eq!(t.viewport_text(), "one\ntwo\nthree\n\n");
}

#[test]
fn viewport_text_of_an_empty_screen_is_only_row_breaks() {
    assert_eq!(term().viewport_text(), "\n\n\n\n");
}

#[test]
fn viewport_text_keeps_a_wide_character_once() {
    let mut t = term();
    feed(&mut t, "a\u{6f22}b");
    assert_eq!(t.viewport_text().lines().next(), Some("a\u{6f22}b"));
}

#[test]
fn viewport_text_follows_a_scrolled_viewport() {
    let mut t = term();
    for i in 0..30 {
        feed(&mut t, &format!("line {i}\r\n"));
    }
    t.scroll(10);
    let scrolled = t.viewport_text();
    let rows: Vec<&str> = scrolled.split('\n').collect();
    // 30 lines and the empty cursor row: the bottom screen starts at line 26, ten rows up at 16.
    assert_eq!(
        rows,
        ["line 16", "line 17", "line 18", "line 19", "line 20"]
    );
    t.scroll_to_bottom();
    assert_ne!(t.viewport_text(), scrolled);
}
