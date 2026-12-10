//! Link lookup (OSC 8 first, then the detector) and the OSC 7 host.

use jetty_core::links::{DetectedKind, RawLink};
use jetty_protocol::Pos;
use jetty_vt::LineText;

use super::{feed, term};
use crate::TermState;

/// The position of a live row and column.
fn pos(t: &TermState, row: i32, col: u16) -> Pos {
    t.position_at_line(row, col).unwrap()
}

#[test]
fn osc8_beats_detection() {
    let mut t = term();
    feed(
        &mut t,
        "\x1b]8;;https://x.test/\x1b\\src/a.rs:3\x1b]8;;\x1b\\",
    );
    let hit = t
        .link_at(pos(&t, 0, 2), &mut LineText::default())
        .unwrap()
        .unwrap();
    assert_eq!(hit.raw, RawLink::Uri("https://x.test/".into()));
}

#[test]
fn detected_path_maps_to_its_cells() {
    let mut t = term();
    feed(&mut t, "see src/a.rs:3 ok");
    let hit = t
        .link_at(pos(&t, 0, 6), &mut LineText::default())
        .unwrap()
        .unwrap();
    assert_eq!(
        hit.raw,
        RawLink::Text(DetectedKind::Path {
            path: "src/a.rs".into(),
            line: Some(3),
            col: None
        })
    );
    assert_eq!(hit.ranges.len(), 1);
    assert_eq!(
        (hit.ranges[0].start, hit.ranges[0].end),
        (pos(&t, 0, 4), pos(&t, 0, 13))
    );
    assert_eq!(
        t.link_at(pos(&t, 0, 0), &mut LineText::default()).unwrap(),
        None
    );
}

#[test]
fn detected_url_after_a_wide_character_and_across_a_wrap() {
    let mut t = term();
    // Twenty columns: the URL starts at column 3 (after a two-column character and a space) and wraps.
    feed(&mut t, "\u{4e2d} https://example.com/abc");
    let hit = t
        .link_at(pos(&t, 1, 2), &mut LineText::default())
        .unwrap()
        .unwrap();
    assert_eq!(
        hit.raw,
        RawLink::Text(DetectedKind::Url("https://example.com/abc".into()))
    );
    assert_eq!(
        (hit.ranges[0].start, hit.ranges[0].end),
        (pos(&t, 0, 3), pos(&t, 1, 5))
    );
}

#[test]
fn cwd_keeps_the_host() {
    let mut t = term();
    feed(&mut t, "\x1b]7;file://box/a\x07\x1b]133;A\x07");
    assert_eq!(
        t.cwd_at(pos(&t, 0, 0)).unwrap(),
        Some(("box".into(), "/a".into()))
    );
    let mut t = term();
    feed(&mut t, "\x1b]7;file:///a\x07\x1b]133;A\x07");
    assert_eq!(
        t.cwd_at(pos(&t, 0, 0)).unwrap(),
        Some((String::new(), "/a".into()))
    );
}

#[test]
fn a_detected_link_ending_in_a_wide_character_ends_on_its_spacer_column() {
    let mut t = term();
    feed(&mut t, "https://a.example/\u{65e5}");
    let hit = t
        .link_at(pos(&t, 0, 2), &mut LineText::default())
        .unwrap()
        .unwrap();
    assert_eq!(
        hit.raw,
        RawLink::Text(DetectedKind::Url("https://a.example/\u{65e5}".into()))
    );
    assert_eq!(
        (hit.ranges[0].start, hit.ranges[0].end),
        (pos(&t, 0, 0), pos(&t, 0, 19))
    );
}

#[test]
fn an_osc8_link_ending_in_a_wide_character_ends_on_its_spacer_column() {
    let mut t = term();
    feed(
        &mut t,
        "\x1b]8;;https://x.test/\x1b\\ab\u{65e5}\x1b]8;;\x1b\\",
    );
    let hit = t
        .link_at(pos(&t, 0, 0), &mut LineText::default())
        .unwrap()
        .unwrap();
    assert_eq!(
        (hit.ranges[0].start, hit.ranges[0].end),
        (pos(&t, 0, 0), pos(&t, 0, 3))
    );
}

/// The live row of absolute line `line` after `lines` lines were fed into a five-row terminal and the cursor sits
/// on the next one.
fn live_row(line: i32, lines: i32) -> i32 {
    line - (lines + 1 - 5)
}

#[test]
fn a_url_longer_than_the_detection_window_is_not_a_link() {
    // Twenty columns: the 800-byte URL takes 40 rows, more than the 16 the detector reads.
    let url = format!("https://example.com/{}", "a".repeat(780));
    let mut t = term();
    feed(&mut t, &format!("{url}\r\n"));
    let mut scratch = LineText::default();
    // Near its start the window's end cuts it; near its end the window's start does.
    assert_eq!(
        t.link_at(pos(&t, live_row(0, 40), 2), &mut scratch)
            .unwrap(),
        None
    );
    assert_eq!(
        t.link_at(pos(&t, live_row(1, 40), 2), &mut scratch)
            .unwrap(),
        None
    );
    assert_eq!(
        t.link_at(pos(&t, live_row(39, 40), 5), &mut scratch)
            .unwrap(),
        None
    );
}

#[test]
fn a_short_url_inside_a_long_cut_line_still_links() {
    let pad = "word ".repeat(100);
    let mut t = term();
    // 500 bytes, the URL (20 bytes, one row), 500 bytes: 51 rows, cut at both ends around the URL.
    feed(&mut t, &format!("{pad}https://a.test/xyz {pad}\r\n"));
    let hit = t
        .link_at(pos(&t, live_row(25, 51), 3), &mut LineText::default())
        .unwrap()
        .unwrap();
    assert_eq!(
        hit.raw,
        RawLink::Text(DetectedKind::Url("https://a.test/xyz".into()))
    );
}

#[test]
fn a_url_cut_by_the_window_just_after_punctuation_is_not_a_link() {
    // The 16-row window ends on byte 319, the `.`: trimming it must not hide that the URL runs on past the window.
    let url = format!(
        "https://example.com/{}.{}",
        "a".repeat(299),
        "b".repeat(480)
    );
    let mut t = term();
    feed(&mut t, &format!("{url}\r\n"));
    assert_eq!(
        t.link_at(pos(&t, live_row(0, 40), 2), &mut LineText::default())
            .unwrap(),
        None
    );
}

#[test]
fn a_path_whose_start_was_evicted_is_not_a_link() {
    // Two rows of history: the path's first three rows are evicted, so what is left reads as a relative path.
    let mut t = TermState::new(20, 5, 2);
    feed(&mut t, &format!("/{}end.rs", "abcdefghi/".repeat(19)));
    assert_eq!(
        t.link_at(pos(&t, 0, 4), &mut LineText::default()).unwrap(),
        None
    );
}
