//! Horizontal tabs: HT, CHT, CBT, HTS and TBC.

use crate::common::{at, run, text};

#[test]
fn ht_moves_to_the_next_stop() {
    let terminal = run(20, 1, b"a\tb\tc");
    assert_eq!(text(&terminal, 0), "a       b       c");
    assert_eq!(at(&terminal), (0, 17, false));
}

#[test]
fn ht_at_the_last_column_keeps_pending_wrap() {
    let terminal = run(5, 2, b"abcde\tX");
    assert_eq!(text(&terminal, 1), "X");
    let terminal = run(10, 1, b"a\t\t\t");
    assert_eq!(at(&terminal), (0, 9, false));
    let terminal = run(10, 1, b"0123456789\t");
    assert_eq!(at(&terminal), (0, 9, true));
}

#[test]
fn ht_does_not_erase() {
    let terminal = run(10, 1, b"abcdefghij\r\tX");
    assert_eq!(text(&terminal, 0), "abcdefghXj");
}

#[test]
fn cht_and_cbt() {
    assert_eq!(at(&run(30, 1, b"\x1b[2I")), (0, 16, false));
    assert_eq!(at(&run(30, 1, b"\x1b[0I")), (0, 8, false));
    assert_eq!(at(&run(30, 1, b"\x1b[20G\x1b[2Z")), (0, 8, false));
    assert_eq!(at(&run(30, 1, b"\x1b[5G\x1b[3Z")), (0, 0, false));
}

#[test]
fn cbt_clears_pending_wrap() {
    let terminal = run(10, 2, b"0123456789\x1b[ZX");
    assert_eq!(text(&terminal, 0), "01234567X9");
    assert_eq!(text(&terminal, 1), "");
}

#[test]
fn hts_and_tbc() {
    let set = run(30, 1, b"\x1b[3g\x1b[5G\x1bH\r\tX");
    assert_eq!(text(&set, 0), "    X");
    let cleared = run(30, 1, b"\x1b[9G\x1b[g\r\tX");
    assert_eq!(text(&cleared, 0), "                X");
    let explicit = run(30, 1, b"\x1b[9G\x1b[0g\r\tX");
    assert_eq!(text(&explicit, 0), "                X");
    let ignored = run(30, 1, b"\x1b[9G\x1b[2g\r\tX");
    assert_eq!(text(&ignored, 0), "        X");
}

#[test]
fn huge_counts_of_tabs() {
    assert_eq!(at(&run(80, 1, b"\x1b[65535I")), (0, 79, false));
    assert_eq!(at(&run(80, 1, b"\x1b[65535Z")), (0, 0, false));
    assert_eq!(at(&run(1, 1, b"\x1b[65535I")), (0, 0, false));
    assert_eq!(at(&run(1, 1, b"\x1b[65535Z")), (0, 0, false));
}
