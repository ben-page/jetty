//! ICH, DCH, IL, DL, insert mode, REP and DECALN.

use jetty_vt::{CellKind, Color, DecMode, Terminal};

use crate::common::{at, cell, history_text, rows, run, style, text};

/// Characters and kinds of row 0, one pair per cell.
fn cells(terminal: &Terminal) -> Vec<(char, CellKind)> {
    terminal.grid().rows()[0]
        .cells()
        .iter()
        .map(|cell| (cell.ch(), cell.kind()))
        .collect()
}

fn all_narrow(terminal: &Terminal, chars: &str) {
    let expected: Vec<_> = chars.chars().map(|c| (c, CellKind::Narrow)).collect();
    assert_eq!(cells(terminal), expected);
}

#[test]
fn ich_and_dch_shift_and_clamp() {
    let terminal = run(6, 1, b"abcdef\x1b[3G\x1b[2@");
    assert_eq!(text(&terminal, 0), "ab  cd");
    assert_eq!(at(&terminal), (0, 2, false));

    let terminal = run(10, 2, b"abcdefghij\x1b[1;8H\x1b[5P");
    assert_eq!(text(&terminal, 0), "abcdefg");

    let terminal = run(6, 1, b"abcdef\x1b[1G\x1b[0P");
    assert_eq!(text(&terminal, 0), "bcdef");
}

#[test]
fn ich_and_dch_repair_wide_pairs() {
    let terminal = run(5, 1, b"abc\xe4\xb8\xad\x1b[1G\x1b[@");
    assert_eq!(text(&terminal, 0), " abc");
    assert_eq!(cell(&terminal, 0, 4).ch(), ' ');
    assert_eq!(cell(&terminal, 0, 4).kind(), CellKind::Narrow);

    for cursor in [b"\x1b[3G", b"\x1b[2G"] {
        let mut bytes = "a中bcd".as_bytes().to_vec();
        bytes.extend_from_slice(cursor);
        bytes.extend_from_slice(b"\x1b[P");
        let terminal = run(6, 1, &bytes);
        all_narrow(&terminal, "a bcd ");
        assert_eq!(text(&terminal, 0), "a bcd");
    }

    let terminal = run(6, 1, "a中bcd\x1b[3G\x1b[@".as_bytes());
    all_narrow(&terminal, "a   bc");
}

#[test]
fn dch_blanks_a_leading_spacer_instead_of_shifting_it() {
    let terminal = run(5, 3, "abcd中\x1b[H\x1b[P".as_bytes());
    all_narrow(&terminal, "bcd  ");
    assert!(terminal.grid().rows()[0].wraps());
}

#[test]
fn insert_mode_repairs_a_wide_char_pushed_off() {
    let terminal = run(5, 1, "abc中\x1b[1G\x1b[4hX".as_bytes());
    assert_eq!(text(&terminal, 0), "Xabc");
    assert_eq!(cell(&terminal, 0, 4).ch(), ' ');
    assert_eq!(cell(&terminal, 0, 4).kind(), CellKind::Narrow);
}

#[test]
fn insert_mode_drops_a_wide_char_pushed_past_the_margin_and_keeps_its_neighbours() {
    // Checked in the re-triage of #114 (item 2), which rio-vt failed: it rotated the pushed-out halves to the cursor.
    let terminal = run(4, 1, "中😀\x1b[1;1H\x1b[4hxy\x1b[4l".as_bytes());
    assert_eq!(
        cells(&terminal),
        [
            ('x', CellKind::Narrow),
            ('y', CellKind::Narrow),
            ('中', CellKind::Wide),
            (' ', CellKind::Spacer)
        ]
    );
    // A longer run keeps the character before the cursor.
    let terminal = run(6, 1, "ab中😀\x1b[1;3H\x1b[4hxyz\x1b[4l".as_bytes());
    all_narrow(&terminal, "abxyz ");
}

#[test]
fn insert_mode_inserts_and_drops() {
    assert_eq!(text(&run(6, 1, b"abcd\x1b[1G\x1b[4hXY"), 0), "XYabcd");
    assert_eq!(text(&run(5, 1, b"abcde\x1b[1G\x1b[4hX"), 0), "Xabcd");
    assert_eq!(text(&run(5, 1, "ab\x1b[1G\x1b[4h中".as_bytes()), 0), "中ab");
}

#[test]
fn il_dl_in_the_region() {
    let start = b"a\r\nb\r\nc\r\nd\r\ne\x1b[2;4r\x1b[2;3H";
    let with = |tail: &[u8]| {
        let mut bytes = start.to_vec();
        bytes.extend_from_slice(tail);
        run(5, 5, &bytes)
    };
    let terminal = with(b"\x1b[2L");
    assert_eq!(rows(&terminal), ["a", "", "", "b", "e"]);
    assert_eq!(at(&terminal), (1, 0, false));
    let terminal = with(b"\x1b[2M");
    assert_eq!(rows(&terminal), ["a", "d", "", "", "e"]);
    assert_eq!(at(&terminal), (1, 0, false));
}

#[test]
fn il_dl_outside_the_region_do_nothing() {
    for op in [&b"\x1b[L"[..], b"\x1b[M"] {
        let mut bytes = b"a\r\nb\r\nc\x1b[1;2r\x1b[4;1Hdddde".to_vec();
        bytes.extend_from_slice(op);
        let terminal = run(5, 4, &bytes);
        assert_eq!(rows(&terminal), ["a", "b", "c", "dddde"]);
        assert_eq!(at(&terminal), (3, 4, true));
    }
}

#[test]
fn dl_at_the_top_of_a_full_screen_region_pushes_history() {
    let terminal = run(5, 3, b"a\r\nb\r\nc\x1b[H\x1b[M");
    assert_eq!(rows(&terminal), ["b", "c", ""]);
    assert_eq!(history_text(&terminal), ["a"]);
    let terminal = run(5, 3, b"a\r\nb\r\nc\x1b[H\x1b[2M");
    assert_eq!(rows(&terminal), ["c", "", ""]);
    assert_eq!(history_text(&terminal), ["a", "b"]);
}

#[test]
fn dl_below_the_top_or_in_a_smaller_region_keeps_history_empty() {
    // DL pushes only when it shifts the whole screen: from row 0 with margins on the whole screen.
    for (bytes, screen) in [
        (&b"a\r\nb\r\nc\x1b[2H\x1b[M"[..], ["a", "c", ""]),
        (b"a\r\nb\r\nc\x1b[1;2r\x1b[H\x1b[M", ["b", "", "c"]),
    ] {
        let terminal = run(5, 3, bytes);
        assert_eq!(rows(&terminal), screen, "{bytes:?}");
        assert_eq!(history_text(&terminal), Vec::<String>::new(), "{bytes:?}");
    }
}

#[test]
fn new_cells_and_rows_take_the_background() {
    let terminal = run(6, 2, b"abc\x1b[1;44m\x1b[1G\x1b[@\x1b[P\x1b[L");
    for (row, col) in [(0, 0), (0, 5)] {
        let style = style(&terminal, row, col);
        assert_eq!(style.bg, Color::Indexed(4), "cell ({row}, {col})");
        assert!(style.attrs.is_empty());
    }
}

#[test]
fn rep_repeats_only_right_after_printing() {
    let cases: [(&str, &str); 6] = [
        ("a\x1b[3b", "aaaa"),
        ("a\x1b[2b\r\x1b[3bX", "Xaa"),
        ("ab\x1b[b\x1b[1m\x1b[3b", "abb"),
        ("a\x1b[2b\x1b[2b", "aaa"),
        ("中\x1b[2b", "中中中"),
        ("\x1b[3b", ""),
    ];
    for (input, expected) in cases {
        assert_eq!(
            text(&run(10, 1, input.as_bytes()), 0),
            expected,
            "{input:?}"
        );
    }
}

#[test]
fn rep_repeats_the_last_char_of_an_ascii_run() {
    assert_eq!(text(&run(10, 1, b"abc\x1b[2b"), 0), "abccc");
}

#[test]
fn rep_uses_the_current_charset() {
    assert_eq!(text(&run(10, 1, b"\x1b(0q\x1b[2b"), 0), "───");
}

#[test]
fn decaln_fills_and_resets() {
    let mut terminal = run(3, 3, b"\x1b[2;3r\x1b[?6h\x1b[1m\x1b[2;2H\x1b#8");
    assert_eq!(rows(&terminal), ["EEE", "EEE", "EEE"]);
    assert_eq!(at(&terminal), (0, 0, false));
    assert!(!terminal.modes().dec(DecMode::Origin));

    crate::common::feed(&mut terminal, b"X");
    assert!(style(&terminal, 0, 0).attrs.is_empty());
    crate::common::feed(&mut terminal, b"\x1b[3;1H\n");
    assert_eq!(history_text(&terminal), ["XEE"]);
}

#[test]
fn edit_pending_wrap() {
    for tail in [&b"\x1b[@"[..], b"\x1b[P", b"\x1b[L", b"\x1b[M", b"\x1b#8"] {
        let mut bytes = b"\x1b[2;1Habcde".to_vec();
        bytes.extend_from_slice(tail);
        let terminal = run(5, 3, &bytes);
        assert!(!at(&terminal).2, "{tail:?}");
    }
}

#[test]
fn huge_counts_edit_within_bounds() {
    for (cols, rows) in [(80, 24), (1, 1)] {
        let terminal = run(cols, rows, b"\x1b[65535@\x1b[65535P\x1b[65535L\x1b[65535M");
        assert!(
            terminal
                .grid()
                .rows()
                .iter()
                .all(|row| row.len() == usize::from(cols))
        );
    }
    let terminal = run(80, 24, b"a\x1b[65535b");
    assert_eq!(text(&terminal, 22), "a".repeat(80));
    assert_eq!(text(&terminal, 23), "a".repeat(16));
    assert_eq!(at(&terminal), (23, 16, false));
}
