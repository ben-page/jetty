//! DECSC and DECRC, and the SCO forms that share their slot.

use jetty_vt::{Attrs, Color, DecMode, Size};

use crate::common::{at, feed, run, style, text};

#[test]
fn decsc_decrc_restore_position_pen_and_wrap() {
    let terminal = run(10, 3, b"\x1b[2;3H\x1b[1;31m\x1b7\x1b[m\x1b[3;5H\x1b8X");
    assert_eq!(text(&terminal, 1), "  X");
    let marked = style(&terminal, 1, 2);
    assert_eq!(marked.fg, Color::Indexed(1));
    assert!(marked.attrs.contains(Attrs::BOLD));

    let terminal = run(5, 2, b"abcde\x1b7\x1b[H\x1b8X");
    assert_eq!(text(&terminal, 1), "X");
}

#[test]
fn decsc_saves_charsets_gl_and_origin() {
    let terminal = run(10, 1, b"\x1b)0\x0e\x1b7\x0f\x1b8q");
    assert_eq!(text(&terminal, 0), "─");

    let terminal = run(10, 5, b"\x1b[2;4r\x1b[?6h\x1b7\x1b[?6l\x1b8");
    assert!(terminal.modes().dec(DecMode::Origin));
    assert_eq!(at(&terminal), (1, 0, false));
}

#[test]
fn decrc_without_a_save() {
    let mut terminal = run(10, 5, b"\x1b[1m\x1b(0\x1b[?6h\x1b[2;5H\x1b8");
    assert_eq!(at(&terminal), (0, 0, false));
    assert!(!terminal.modes().dec(DecMode::Origin));
    feed(&mut terminal, b"q");
    assert_eq!(text(&terminal, 0), "q");
    assert_eq!(style(&terminal, 0, 0), jetty_vt::Style::default());
}

#[test]
fn restore_clamps_into_the_screen() {
    let mut terminal = run(10, 5, b"\x1b[5;10H\x1b7");
    terminal.resize(Size::new(5, 3));
    feed(&mut terminal, b"\x1b8");
    assert_eq!(at(&terminal), (2, 4, false));
}

#[test]
fn restore_with_origin_above_the_current_margin_stays_in_the_region() {
    let terminal = run(
        10,
        8,
        b"\x1b[?6h\x1b[2;6r\x1b[1;1H\x1b7\x1b[4;8r\x1b[8;1H\x1b8",
    );
    assert_eq!(at(&terminal), (3, 0, false));
}

#[test]
fn sco_forms_share_the_slot() {
    let terminal = run(10, 3, b"\x1b[2;3H\x1b[s\x1b[H\x1b[u");
    assert_eq!(at(&terminal), (1, 2, false));
    let terminal = run(10, 3, b"\x1b[2;3H\x1b7\x1b[H\x1b[u");
    assert_eq!(at(&terminal), (1, 2, false));
    let terminal = run(10, 3, b"\x1b[2;3H\x1b[s\x1b[H\x1b8");
    assert_eq!(at(&terminal), (1, 2, false));
}

#[test]
fn sco_forms_with_a_parameter_do_nothing() {
    let terminal = run(10, 3, b"\x1b[2;3H\x1b[s\x1b[3;5H\x1b[1s\x1b[u");
    assert_eq!(at(&terminal), (1, 2, false));
    let terminal = run(10, 3, b"\x1b[2;3H\x1b[s\x1b[3;5H\x1b[1u");
    assert_eq!(at(&terminal), (2, 4, false));
    let terminal = run(10, 3, b"\x1b[2;3H\x1b[0s\x1b[3;5H\x1b[u");
    assert_eq!(at(&terminal), (0, 0, false));
}

#[test]
fn decsc_keeps_pending_wrap() {
    let terminal = run(5, 2, b"abcde\x1b7X");
    assert_eq!(text(&terminal, 1), "X");
}
