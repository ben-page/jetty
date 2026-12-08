//! Modes, scroll offsets, selection text and mouse events.

use jetty_protocol::{MouseEvent, MouseKind, MouseMode};

use super::{feed, term};

#[test]
fn modes_are_reported_in_update() {
    let mut t = term();
    assert_eq!(t.modes(), jetty_protocol::Modes::default());
    feed(&mut t, "\x1b[?1h");
    assert!(t.modes().app_cursor);
    feed(&mut t, "\x1b[?2004h");
    assert!(t.modes().bracketed_paste);
    feed(&mut t, "\x1b[?1004h");
    assert!(t.modes().focus_events);
    feed(&mut t, "\x1b[?1002h\x1b[?1006h");
    let m = t.modes();
    assert_eq!(m.mouse, MouseMode::Drag);
    assert!(m.sgr_mouse);
    assert!(!m.alt_screen);
    feed(&mut t, "\x1b[?1049h");
    assert!(t.modes().alt_screen);
}

#[test]
fn scrollback_scroll_changes_offset() {
    let mut t = term();
    for i in 0..100 {
        feed(&mut t, &format!("line {i}\r\n"));
    }
    assert_eq!(t.display_offset(), 0);
    assert!(t.history() >= 90);
    t.scroll(5);
    assert_eq!(t.display_offset(), 5);
    t.scroll(-2);
    assert_eq!(t.display_offset(), 3);
    t.scroll_to_bottom();
    assert_eq!(t.display_offset(), 0);
    t.scroll(100_000);
    assert_eq!(t.display_offset(), t.history());
}

#[test]
fn scroll_clamps_extreme_deltas() {
    let mut t = term();
    for i in 0..100 {
        feed(&mut t, &format!("line {i}\r\n"));
    }
    t.scroll(3);
    // A peer-supplied delta must not overflow the offset arithmetic.
    t.scroll(i32::MAX);
    assert_eq!(t.display_offset(), t.history());
    t.scroll(i32::MIN);
    assert_eq!(t.display_offset(), 0);
    t.scroll(i32::MIN);
    assert_eq!(t.display_offset(), 0);
}

#[test]
fn text_between_extracts_selection() {
    let mut t = term();
    feed(&mut t, "hello world\r\nsecond line\r\nthird");
    assert_eq!(t.text_between((0, 0), (0, 4), false), "hello");
    assert_eq!(t.text_between((0, 6), (1, 5), false), "world\nsecond");
    // Reversed endpoints are normalised.
    assert_eq!(t.text_between((1, 5), (0, 6), false), "world\nsecond");
    // A block selection takes columns 5..=6 of each line.
    assert_eq!(t.text_between((0, 6), (1, 5), true), " w\nd");
    // The same for a stream ending on a space.
    assert_eq!(t.text_between((0, 0), (0, 5), false), "hello");
    assert_eq!(t.text_between((0, 0), (2, 1), true), "he\nse\nth");
    // Out-of-range positions are clamped rather than panicking.
    assert_eq!(t.text_between((0, 0), (0, 500), false), "hello world");
    // Lines above the history are clamped to the oldest line.
    assert_eq!(t.text_between((-50, 0), (-40, 3), false), "hell");
}

#[test]
fn text_between_is_live_relative() {
    let mut t = term();
    for i in 0..30 {
        feed(&mut t, &format!("row{i:02}\r\n"));
    }
    // Line 0 is the top of the live screen whatever the viewport shows, so a
    // selection made at one scroll position copies the same text at another.
    let live_top = t.text_between((0, 0), (0, 4), false);
    let older = t.text_between((-10, 0), (-10, 4), false);
    assert_ne!(live_top, older);
    t.scroll(10);
    assert_eq!(t.text_between((0, 0), (0, 4), false), live_top);
    assert_eq!(t.text_between((-10, 0), (-10, 4), false), older);
}

#[test]
fn mouse_event_encoded_sgr_when_reporting() {
    let mut t = term();
    let mut ev = MouseEvent::default();
    ev.kind = MouseKind::Press;
    ev.button = 0;
    ev.col = 3;
    ev.row = 4;
    assert_eq!(t.mouse_report(&ev), None, "mouse off");

    feed(&mut t, "\x1b[?1000h\x1b[?1006h");
    assert_eq!(t.mouse_report(&ev).as_deref(), Some(&b"\x1b[<0;4;5M"[..]));
    ev.kind = MouseKind::Release;
    assert_eq!(t.mouse_report(&ev).as_deref(), Some(&b"\x1b[<0;4;5m"[..]));
    ev.kind = MouseKind::WheelUp;
    ev.mods = 1 | 4;
    assert_eq!(t.mouse_report(&ev).as_deref(), Some(&b"\x1b[<84;4;5M"[..]));
    ev.kind = MouseKind::WheelDown;
    ev.mods = 2;
    assert_eq!(t.mouse_report(&ev).as_deref(), Some(&b"\x1b[<73;4;5M"[..]));
    // Click mode ignores motion.
    ev.kind = MouseKind::Move;
    assert_eq!(t.mouse_report(&ev), None);
}

#[test]
fn mouse_motion_modes() {
    let mut t = term();
    let mut ev = MouseEvent::default();
    ev.kind = MouseKind::Move;
    ev.col = 0;
    ev.row = 0;
    feed(&mut t, "\x1b[?1002h\x1b[?1006h");
    ev.button = 0;
    assert_eq!(t.mouse_report(&ev).as_deref(), Some(&b"\x1b[<32;1;1M"[..]));
    ev.button = 3; // no button held
    assert_eq!(t.mouse_report(&ev), None);
    feed(&mut t, "\x1b[?1003h");
    assert_eq!(t.mouse_report(&ev).as_deref(), Some(&b"\x1b[<35;1;1M"[..]));
}

#[test]
fn mouse_x10_encoding_clamps() {
    let mut t = term();
    let mut ev = MouseEvent::default();
    ev.col = 3;
    ev.row = 4;
    feed(&mut t, "\x1b[?1000h");
    assert_eq!(
        t.mouse_report(&ev).unwrap(),
        vec![0x1b, b'[', b'M', 32, 36, 37]
    );
    ev.kind = MouseKind::Release;
    assert_eq!(
        t.mouse_report(&ev).unwrap(),
        vec![0x1b, b'[', b'M', 35, 36, 37]
    );
    ev.kind = MouseKind::Press;
    ev.button = 2;
    ev.col = 5000;
    ev.row = 300;
    // A position past the limit is the past-end marker NUL (ruled by corpus case
    // default_encoding_limit_and_past_end).
    assert_eq!(
        t.mouse_report(&ev).unwrap(),
        vec![0x1b, b'[', b'M', 34, 0, 0]
    );
}

#[test]
fn mouse_events_outside_the_wire_buttons_are_dropped() {
    let mut t = term();
    feed(&mut t, "\x1b[?1000h\x1b[?1006h");
    let mut ev = MouseEvent::default();
    ev.kind = MouseKind::Press;
    ev.button = 3;
    assert_eq!(t.mouse_report(&ev), None, "press of button 3");
    ev.kind = MouseKind::Release;
    ev.button = 7;
    assert_eq!(t.mouse_report(&ev), None, "release of button 7");
    // Wheel up with shift, alt and ctrl: 64 + 4 + 8 + 16.
    ev.kind = MouseKind::WheelUp;
    ev.mods = 1 | 2 | 4;
    assert_eq!(t.mouse_report(&ev).as_deref(), Some(&b"\x1b[<92;1;1M"[..]));
    // Far outside the screen, in the default encoding: never a panic.
    feed(&mut t, "\x1b[?1006l");
    ev.kind = MouseKind::Press;
    ev.button = 0;
    ev.mods = 0;
    ev.col = 5000;
    ev.row = 300;
    let _ = t.mouse_report(&ev);
}

#[test]
fn x10_mouse_mode_reaches_the_wire_as_click() {
    let mut t = term();
    feed(&mut t, "\x1b[?9h");
    assert_eq!(t.modes().mouse, MouseMode::Click);
}
