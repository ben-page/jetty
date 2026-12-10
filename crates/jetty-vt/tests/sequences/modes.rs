//! Cursor style, the cursor-blink mode and DECCOLM.

use jetty_vt::{CursorShape, DecMode};

use crate::support::{feed, reply, screen_row_text, terminal};

fn style(input: &str) -> (CursorShape, bool) {
    let mut t = terminal(10, 1);
    feed(&mut t, input.as_bytes());
    let cursor = t.cursor();
    assert_eq!(t.modes().dec(DecMode::CursorBlink), cursor.blink);
    (cursor.shape, cursor.blink)
}

#[test]
fn decscusr_sets_shape_and_blink() {
    for (ps, shape, blink) in [
        (1, CursorShape::Block, true),
        (2, CursorShape::Block, false),
        (3, CursorShape::Underline, true),
        (4, CursorShape::Underline, false),
        (5, CursorShape::Bar, true),
        (6, CursorShape::Bar, false),
    ] {
        assert_eq!(style(&format!("\x1b[{ps} q")), (shape, blink), "Ps = {ps}");
    }
}

#[test]
fn decscusr_0_and_no_parameter_restore_the_host_cursor() {
    assert_eq!(style("\x1b[5 q"), (CursorShape::Bar, true));
    assert_eq!(style("\x1b[5 q\x1b[0 q"), (CursorShape::Unset, false));
    assert_eq!(style("\x1b[5 q\x1b[ q"), (CursorShape::Unset, false));
}

#[test]
fn decscusr_above_6_is_ignored() {
    assert_eq!(
        style("\x1b[6 q\x1b[7 q\x1b[99 q"),
        (CursorShape::Bar, false)
    );
}

#[test]
fn mode_12_sets_blink_and_keeps_the_shape() {
    assert_eq!(style("\x1b[2 q\x1b[?12h"), (CursorShape::Block, true));
    assert_eq!(
        style("\x1b[2 q\x1b[?12h\x1b[?12l"),
        (CursorShape::Block, false)
    );
}

#[test]
fn deccolm_changes_no_text_and_does_not_move_the_cursor() {
    let mut t = terminal(10, 2);
    feed(&mut t, b"abc\x1b[?3hX");
    assert_eq!(screen_row_text(&t, 0), "abcX");
    assert_eq!((t.cursor().row, t.cursor().col), (0, 4));
    feed(&mut t, b"\x1b[?3lY");
    assert_eq!(screen_row_text(&t, 0), "abcXY");
    assert_eq!((t.cursor().row, t.cursor().col), (0, 5));
}

#[test]
fn deccolm_is_not_stored_while_xterm_would_ignore_it() {
    let mut t = terminal(10, 1);
    let events = feed(&mut t, b"\x1b[?3h\x1b[?3$p");
    assert!(!t.modes().dec(DecMode::Columns132));
    assert_eq!(events, [reply("\x1b[?3;2$y")]);
}
