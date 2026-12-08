//! Character sets: SCS designation, SO and SI, and DEC Special Graphics.

use crate::common::{run, text};

#[test]
fn designate_and_shift() {
    let terminal = run(10, 1, b"\x1b(0lqk\x1b(Bq");
    assert_eq!(text(&terminal, 0), "┌─┐q");
    let terminal = run(10, 1, b"\x1b)0\x0eq\x0fq");
    assert_eq!(text(&terminal, 0), "─q");
    let terminal = run(10, 1, b"\x1b*0\x1b+0q");
    assert_eq!(text(&terminal, 0), "q");
}

#[test]
fn unsupported_sets_are_consumed() {
    let terminal = run(10, 1, b"\x1b(A#\x1b(Kq\x1b-Aq");
    assert_eq!(text(&terminal, 0), "#qq");
}

#[test]
fn graphics_reach_runs_of_ascii() {
    let terminal = run(20, 1, b"\x1b(0qqqqqqqqqq");
    assert_eq!(text(&terminal, 0), "──────────");
}

#[test]
fn charset_controls_keep_pending_wrap() {
    let terminal = run(5, 2, b"abcde\x0e\x0f\x1b(0\x1b(BX");
    assert_eq!(text(&terminal, 1), "X");
}
