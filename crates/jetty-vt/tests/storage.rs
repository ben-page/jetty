//! Plan 04 storage behavior through the public API only.

use std::time::Instant;

use jetty_vt::{Config, DamageReport, Point, Position, Size, Terminal};

fn terminal(cols: u16, rows: u16) -> Terminal {
    Terminal::new(Config::new(Size::new(cols, rows)))
}

fn feed(terminal: &mut Terminal, bytes: &[u8]) {
    terminal.feed(bytes, Instant::now(), &mut Vec::new());
}

fn point(row: i64, col: u16) -> Point {
    Point { row, col }
}

#[test]
fn positions_survive_output_through_the_public_api() {
    let mut t = terminal(5, 2);
    feed(&mut t, b"ab\r\ncd");
    let p = t.position_at(point(0, 1)).unwrap();
    feed(&mut t, b"\r\nef\r\ngh");
    assert_eq!(t.locate(p), Some(point(-2, 1)));
    assert_eq!(Position::new(p.screen(), p.line(), p.offset()), p);
}

#[test]
fn positions_count_cells_within_a_logical_line() {
    let mut t = terminal(5, 3);
    feed(&mut t, "abcdefgh\r\nxy".as_bytes());
    let p00 = t.position_at(point(0, 0)).unwrap();
    let p13 = t.position_at(point(1, 3)).unwrap();
    let p20 = t.position_at(point(2, 0)).unwrap();
    assert_eq!(p00.offset(), 0);
    assert_eq!(p13.line(), p00.line());
    assert_eq!(p13.offset(), 8);
    assert!(p20.line() > p00.line());
    assert_eq!(p20.offset(), 0);

    let mut wide = terminal(6, 1);
    feed(&mut wide, "中a".as_bytes());
    assert_eq!(wide.position_at(point(0, 2)).unwrap().offset(), 2);
}

fn terminal_with_scrollback(cols: u16, rows: u16, scrollback: usize) -> Terminal {
    let mut config = Config::new(Size::new(cols, rows));
    config.scrollback = scrollback;
    Terminal::new(config)
}

fn viewport_text(terminal: &Terminal, row: u16) -> Option<String> {
    let row = terminal.viewport_row(row)?;
    let text: String = row.cells().iter().map(|cell| cell.ch()).collect();
    Some(text.trim_end().to_owned())
}

fn shown(terminal: &Terminal) -> Vec<Option<String>> {
    (0..terminal.size().rows())
        .map(|row| viewport_text(terminal, row))
        .collect()
}

fn text(rows: &[&str]) -> Vec<Option<String>> {
    rows.iter().map(|row| Some((*row).to_owned())).collect()
}

fn damage(terminal: &mut Terminal) -> (DamageReport, Vec<u16>) {
    let mut rows = Vec::new();
    let report = terminal.take_damage(&mut rows);
    (report, rows)
}

/// 5x2 fed `1\r\n2\r\n3\r\n4`: history "1", "2", screen "3", "4".
fn two_rows_of_history() -> Terminal {
    let mut t = terminal(5, 2);
    feed(&mut t, b"1\r\n2\r\n3\r\n4");
    t
}

#[test]
fn viewport_starts_at_the_bottom() {
    let t = two_rows_of_history();
    assert_eq!(t.viewport_offset(), 0);
    assert_eq!(shown(&t), text(&["3", "4"]));
}

#[test]
fn scroll_viewport_is_clamped() {
    let mut t = two_rows_of_history();
    for (delta, offset) in [(1, 1), (100, 2), (-1, 1), (i64::MIN, 0), (i64::MAX, 2)] {
        t.scroll_viewport(delta);
        assert_eq!(t.viewport_offset(), offset, "after scrolling {delta}");
    }
}

#[test]
fn viewport_rows_show_history_then_live() {
    let mut t = two_rows_of_history();
    t.scroll_viewport(1);
    assert_eq!(shown(&t), text(&["2", "3"]));
    assert!(t.viewport_row(2).is_none());
}

#[test]
fn viewport_stays_put_as_output_arrives() {
    let mut t = two_rows_of_history();
    t.scroll_viewport(1);
    feed(&mut t, b"\r\n5\r\n6");
    assert_eq!(t.viewport_offset(), 3);
    assert_eq!(shown(&t), text(&["2", "3"]));
}

#[test]
fn viewport_at_the_bottom_follows_output() {
    let mut t = two_rows_of_history();
    feed(&mut t, b"\r\n5");
    assert_eq!(t.viewport_offset(), 0);
    assert_eq!(shown(&t), text(&["4", "5"]));
}

#[test]
fn viewport_pins_to_the_oldest_row_when_its_text_is_evicted() {
    let mut t = terminal_with_scrollback(5, 2, 3);
    feed(&mut t, b"1\r\n2\r\n3\r\n4\r\n5");
    t.scroll_viewport(3);
    assert_eq!(shown(&t), text(&["1", "2"]));
    feed(&mut t, b"\r\n6");
    assert_eq!(t.viewport_offset(), 3);
    assert_eq!(shown(&t), text(&["2", "3"]));
}

#[test]
fn scroll_viewport_to_bottom_returns_to_live() {
    let mut t = two_rows_of_history();
    t.scroll_viewport(2);
    t.scroll_viewport_to_bottom();
    assert_eq!(t.viewport_offset(), 0);
    assert_eq!(viewport_text(&t, 0).as_deref(), Some("3"));
}

#[test]
fn viewport_damage_maps_live_rows() {
    let mut t = two_rows_of_history();
    let _ = damage(&mut t);
    t.scroll_viewport(1);
    let (report, rows) = damage(&mut t);
    assert!(report.full);
    assert_eq!(rows, [0, 1]);

    // Live row 1 is not on the screen at offset 1.
    feed(&mut t, b"\x08Z");
    let (report, rows) = damage(&mut t);
    assert!(!report.full);
    assert_eq!(rows, Vec::<u16>::new());

    // A 5x3 screen shows one more live row: the one that scrolled in is shifted by the offset.
    let mut t = terminal(5, 3);
    feed(&mut t, b"1\r\n2\r\n3\r\n4");
    t.scroll_viewport(1);
    let _ = damage(&mut t);
    feed(&mut t, b"\r\n");
    assert_eq!(shown(&t), text(&["1", "2", "3"]));
    let (report, rows) = damage(&mut t);
    assert!(!report.full);
    assert_eq!(rows, [2]);
}
