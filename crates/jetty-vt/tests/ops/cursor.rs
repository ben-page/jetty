//! Cursor motion, margins and origin mode.

use crate::common::{at, feed, run, text};

fn cursor(cols: u16, rows: u16, bytes: &str) -> (u16, u16) {
    let (row, col, _) = at(&run(cols, rows, bytes.as_bytes()));
    (row, col)
}

#[test]
fn cuu_cud_stop_at_the_margins() {
    let up = |from: &str| cursor(10, 6, &format!("\x1b[2;4r{from}\x1b[9A")).0;
    let down = |from: &str| cursor(10, 6, &format!("\x1b[2;4r{from}\x1b[9B")).0;
    assert_eq!(up("\x1b[3;1H"), 1);
    assert_eq!(down("\x1b[3;1H"), 3);
    assert_eq!(up("\x1b[6;1H"), 1);
    assert_eq!(up("\x1b[1;1H"), 0);
    assert_eq!(down("\x1b[6;1H"), 5);
}

#[test]
fn motion_outside_the_region() {
    assert_eq!(cursor(10, 6, "\x1b[3;4r\x1b[9A"), (0, 0));
    assert_eq!(cursor(10, 6, "\x1b[3;4r\x1b[1B"), (1, 0));
    assert_eq!(cursor(10, 6, "\x1b[3;4r\x1b[6;1H\x1b[9B"), (5, 0));
    assert_eq!(cursor(10, 6, "\x1b[3;4r\x1b[6;1H\x1b[9A"), (2, 0));
}

#[test]
fn vpr_ignores_the_bottom_margin() {
    assert_eq!(cursor(10, 6, "\x1b[2;3r\x1b[2;1H\x1b[9e"), (5, 0));
    assert_eq!(cursor(10, 6, "\x1b[2;3r\x1b[?6h\x1b[9e"), (2, 0));
}

#[test]
fn horizontal_motion_clamps() {
    assert_eq!(cursor(5, 1, "\x1b[9C").1, 4);
    assert_eq!(cursor(5, 1, "\x1b[4C\x1b[9D").1, 0);
    assert_eq!(cursor(5, 1, "\x1b[3a").1, 3);
    assert_eq!(cursor(5, 1, "\x1b[99G").1, 4);
    assert_eq!(cursor(5, 1, "\x1b[2`").1, 1);
    assert_eq!(cursor(5, 1, "\x1b[2G\x1b[0C").1, 2);
}

#[test]
fn cnl_and_cpl_return_to_column_zero() {
    assert_eq!(cursor(10, 4, "ab\x1b[2E"), (2, 0));
    assert_eq!(cursor(10, 4, "ab\x1b[2E\x1b[F"), (1, 0));
    assert_eq!(cursor(10, 4, "ab\x1b[2E\x1b[9F"), (0, 0));
}

#[test]
fn vpa_and_cup_with_and_without_origin() {
    let mut t = run(10, 5, b"\x1b[2;4r");
    let mut check = |bytes: &str, expected: (u16, u16)| {
        feed(&mut t, bytes.as_bytes());
        let (row, col, _) = at(&t);
        assert_eq!((row, col), expected, "after {bytes:?}");
    };
    check("\x1b[9;9H", (4, 8));
    check("\x1b[2d", (1, 8));
    check("\x1b[?6h", (1, 0));
    check("\x1b[9;9H", (3, 8));
    check("\x1b[2d", (2, 8));
    check("\x1b[H", (1, 0));
    check("\x1b[?6l", (0, 0));
    check("\x1b[;5H", (0, 4));
    check("\x1b[0;0H", (0, 0));
}

#[test]
fn decstbm_sets_validates_and_homes() {
    let filled = || run(10, 5, b"a\r\nb\r\nc\r\nd\r\ne");
    let rows = |t: &jetty_vt::Terminal| (0..5).map(|row| text(t, row)).collect::<Vec<_>>();

    let mut t = filled();
    feed(&mut t, b"\x1b[3;3H\x1b[2;4r");
    assert_eq!(at(&t), (0, 0, false));
    feed(&mut t, b"\x1b[4;1H\n");
    assert_eq!(rows(&t), ["a", "c", "d", "", "e"]);
    assert_eq!(at(&t), (3, 0, false));

    let mut t = filled();
    feed(&mut t, b"\x1b[3;3H\x1b[4;2r");
    assert_eq!(at(&t), (2, 2, false));
    feed(&mut t, b"\x1b[5;1H\n");
    assert_eq!(rows(&t), ["b", "c", "d", "e", ""]);

    let mut t = filled();
    feed(&mut t, b"\x1b[2;3r\x1b[3;3H\x1b[r");
    assert_eq!(at(&t), (0, 0, false));
    feed(&mut t, b"\x1b[5;1H\n");
    assert_eq!(rows(&t), ["b", "c", "d", "e", ""]);

    let mut t = filled();
    feed(&mut t, b"\x1b[2;99r\x1b[5;1H\n");
    assert_eq!(rows(&t), ["a", "c", "d", "e", ""]);

    let mut t = filled();
    feed(&mut t, b"\x1b[3;3H\x1b[6;9r");
    assert_eq!(at(&t), (2, 2, false));
}

#[test]
fn origin_mode_homes_on_set_and_reset() {
    assert_eq!(cursor(10, 5, "\x1b[2;4r\x1b[5;5H\x1b[?6h"), (1, 0));
    assert_eq!(cursor(10, 5, "\x1b[2;4r\x1b[?6h\x1b[5;5H\x1b[?6l"), (0, 0));
}

#[test]
fn cursor_motion_clears_pending_wrap() {
    let sequences = [
        "\x1b[A", "\x1b[B", "\x1b[e", "\x1b[C", "\x1b[a", "\x1b[D", "\x1b[E", "\x1b[F", "\x1b[G",
        "\x1b[`", "\x1b[d", "\x1b[H", "\x1b[f", "\x1b[r", "\x1b[?6h",
    ];
    for sequence in sequences {
        let mut t = run(5, 3, b"\x1b[2;1Habcde");
        assert_eq!(at(&t), (1, 4, true), "before {sequence:?}");
        feed(&mut t, sequence.as_bytes());
        assert!(!at(&t).2, "{sequence:?} left the wrap pending");
    }
}

#[test]
fn huge_counts_clamp() {
    assert_eq!(cursor(80, 24, "\x1b[65535B"), (23, 0));
    assert_eq!(cursor(80, 24, "\x1b[65535C"), (0, 79));
    assert_eq!(cursor(80, 24, "\x1b[65535A"), (0, 0));
    assert_eq!(cursor(80, 24, "\x1b[5;5H\x1b[65535D"), (4, 0));
    assert_eq!(cursor(80, 24, "\x1b[65535e"), (23, 0));
    assert_eq!(cursor(80, 24, "\x1b[65535;65535H"), (23, 79));
    assert_eq!(cursor(80, 24, "\x1b[65535G"), (0, 79));
    assert_eq!(cursor(80, 24, "\x1b[65535d"), (23, 0));
    for sequence in [
        "\x1b[65535B",
        "\x1b[65535C",
        "\x1b[65535A",
        "\x1b[65535D",
        "\x1b[65535e",
        "\x1b[65535;65535H",
        "\x1b[65535G",
        "\x1b[65535d",
        "\x1b[65535a",
        "\x1b[65535E",
        "\x1b[65535F",
        "\x1b[65535;65535r",
    ] {
        assert_eq!(cursor(1, 1, sequence), (0, 0), "{sequence:?}");
    }
}
