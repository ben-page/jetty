//! SGR: the pen that printed cells take and the erase style that blanks take.

use jetty_vt::{Attrs, CellKind, Color, Style, StyleId};

use crate::common::{cell, run, style, text};

#[test]
fn printed_cells_take_the_pen() {
    let terminal = run(10, 2, b"\x1b[1;31mA\x1b[mB");
    assert_eq!(
        style(&terminal, 0, 0),
        Style {
            fg: Color::Indexed(1),
            attrs: Attrs::BOLD,
            ..Style::default()
        }
    );
    assert_eq!(
        terminal.grid().rows()[0].cells()[1].style(),
        StyleId::DEFAULT
    );
}

#[test]
fn equal_styles_share_an_id() {
    let terminal = run(10, 2, b"\x1b[1mA\x1b[mx\x1b[1mB");
    let cells = terminal.grid().rows()[0].cells();
    assert_ne!(cells[0].style(), StyleId::DEFAULT);
    assert_eq!(cells[0].style(), cells[2].style());
}

#[test]
fn blanks_take_only_the_background() {
    let terminal = run(5, 2, b"a\x1b[1;4;41m\r\n\r\n");
    assert_eq!(
        style(&terminal, 1, 0),
        Style {
            bg: Color::Indexed(1),
            ..Style::default()
        }
    );
}

#[test]
fn overwriting_a_spacer_blanks_its_head_with_the_background() {
    // Checked in the re-triage of #114 (item 1), which rio-vt failed: the left half took the default style.
    let terminal = run(10, 2, "\x1b[44m中\x1b[1;2Hx\x1b[0m".as_bytes());
    let blue = Style {
        bg: Color::Indexed(4),
        ..Style::default()
    };
    assert_eq!(text(&terminal, 0), " x");
    assert_eq!(cell(&terminal, 0, 0).kind(), CellKind::Narrow);
    assert_eq!(style(&terminal, 0, 0), blue);
    assert_eq!(style(&terminal, 0, 1), blue);
}

#[test]
fn sgr_keeps_pending_wrap() {
    let terminal = run(5, 2, b"abcde\x1b[1mX");
    assert_eq!(text(&terminal, 1), "X");
}
