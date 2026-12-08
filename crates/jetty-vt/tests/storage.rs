//! Plan 04 storage behavior through the public API only.

use std::time::Instant;

use jetty_vt::{Config, Point, Position, Size, Terminal};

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
