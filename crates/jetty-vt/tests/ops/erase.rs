//! ED, EL and ECH.

use jetty_vt::{CellKind, Color, Style};

use crate::common::{at, feed, run, style, text};

fn rows(cols: u16, rows: u16, bytes: &str) -> Vec<String> {
    let terminal = run(cols, rows, bytes.as_bytes());
    (0..usize::from(rows))
        .map(|row| text(&terminal, row))
        .collect()
}

fn kind(bytes: &str, cols: u16, col: usize) -> CellKind {
    run(cols, 1, bytes.as_bytes()).grid().rows()[0].cells()[col].kind()
}

#[test]
fn ed0_and_ed1() {
    let start = "aaaaa\r\nbbbbb\r\nccccc\x1b[2;3H";
    assert_eq!(rows(5, 3, &format!("{start}\x1b[J")), ["aaaaa", "bb", ""]);
    assert_eq!(
        rows(5, 3, &format!("{start}\x1b[1J")),
        ["", "   bb", "ccccc"]
    );
}

#[test]
fn el_variants() {
    let start = "abcdefgh\x1b[4G";
    assert_eq!(rows(10, 1, &format!("{start}\x1b[K")), ["abc"]);
    assert_eq!(rows(10, 1, &format!("{start}\x1b[1K")), ["    efgh"]);
    assert_eq!(rows(10, 1, &format!("{start}\x1b[2K")), [""]);
    assert_eq!(rows(10, 1, &format!("{start}\x1b[3K")), ["abcdefgh"]);
}

#[test]
fn ech_erases_in_place() {
    let terminal = run(10, 1, b"abcdefgh\x1b[3G\x1b[3X");
    assert_eq!(text(&terminal, 0), "ab   fgh");
    assert_eq!(at(&terminal), (0, 2, false));
    assert_eq!(rows(10, 1, "abcdefgh\x1b[3G\x1b[0X"), ["ab defgh"]);
    assert_eq!(rows(5, 2, "abcde\r\nfg\x1b[1;3H\x1b[99X"), ["ab", "fg"]);
}

#[test]
fn erase_uses_the_background_only() {
    let terminal = run(5, 1, b"abc\x1b[1;4;41m\x1b[1G\x1b[K");
    let erased = Style {
        bg: Color::Indexed(1),
        ..Style::default()
    };
    assert_eq!(style(&terminal, 0, 0), erased);
}

#[test]
fn erase_repairs_wide_pairs_at_both_ends() {
    let terminal = run(10, 1, "a中b\x1b[3G\x1b[K".as_bytes());
    assert_eq!(terminal.grid().rows()[0].cells()[1].ch(), ' ');
    assert_eq!(kind("a中b\x1b[3G\x1b[K", 10, 1), CellKind::Narrow);

    let terminal = run(6, 1, "ab中cd\x1b[2G\x1b[2X".as_bytes());
    assert_eq!(terminal.grid().rows()[0].cells()[3].ch(), ' ');
    assert_eq!(kind("ab中cd\x1b[2G\x1b[2X", 6, 3), CellKind::Narrow);
    assert_eq!(text(&terminal, 0), "a   cd");

    let terminal = run(6, 1, "a中bcd\x1b[2G\x1b[1K".as_bytes());
    assert_eq!(kind("a中bcd\x1b[2G\x1b[1K", 6, 2), CellKind::Narrow);
    assert_eq!(text(&terminal, 0), "   bcd");
}

#[test]
fn erase_clears_soft_wrap_with_the_last_column() {
    let wraps = |tail: &str| {
        let terminal = run(5, 3, format!("abcdefg{tail}").as_bytes());
        terminal.grid().rows()[0].wraps()
    };
    assert!(!wraps("\x1b[1;3H\x1b[K"));
    assert!(wraps("\x1b[1;3H\x1b[1X"));
    assert!(!wraps("\x1b[1;5H\x1b[X"));
    assert!(!wraps("\x1b[2;1H\x1b[1J"));
}

#[test]
fn erase_pending_wrap() {
    for clearing in ["\x1b[J", "\x1b[K", "\x1b[X"] {
        let terminal = run(5, 2, format!("abcde{clearing}").as_bytes());
        assert_eq!(text(&terminal, 0), "abcd", "{clearing:?}");
        assert!(!at(&terminal).2, "{clearing:?}");
    }
    for keeping in ["\x1b[1J", "\x1b[1K", "\x1b[2K"] {
        let terminal = run(5, 2, format!("abcde{keeping}").as_bytes());
        assert!(at(&terminal).2, "{keeping:?}");
    }
}

#[test]
fn erase_damages_only_erased_rows() {
    let mut terminal = run(10, 3, b"a\r\nb\r\nc");
    let mut damaged = Vec::new();
    let _ = terminal.take_damage(&mut damaged);
    feed(&mut terminal, b"\x1b[2;1H\x1b[K");
    let _ = terminal.take_damage(&mut damaged);
    assert_eq!(damaged, [1]);
    feed(&mut terminal, b"\x1b[J");
    let _ = terminal.take_damage(&mut damaged);
    assert_eq!(damaged, [1, 2]);
}

#[test]
fn huge_counts_erase_to_the_end() {
    let line = "x".repeat(80);
    assert_eq!(rows(80, 1, &format!("{line}\x1b[5G\x1b[65535X")), ["xxxx"]);
    assert_eq!(rows(1, 1, "x\x1b[65535X"), [""]);
}
