//! Full and soft reset.

use jetty_vt::CursorShape;
use jetty_vt::{
    AnsiMode, DecMode, Event, Keypad, KittyFlags, Modes, ModifyOtherKeys, MouseTracking, Size,
};

use crate::support::{feed, screen_row_text, take, terminal};

#[test]
fn ris_restores_the_power_on_state() {
    let mut t = terminal(10, 3);
    feed(
        &mut t,
        b"ab\x1b[?2004h\x1b[?25l\x1b[4h\x1b[?1h\x1b=\x1b[5 q\x1b[>4;2m\x1b[>1u",
    );
    assert_ne!(*t.modes(), Modes::default(), "the setup changed the modes");
    assert_eq!(feed(&mut t, b"\x1bc"), []);
    assert_eq!(*t.modes(), Modes::default());
    let cursor = t.cursor();
    assert_eq!(
        (cursor.row, cursor.col, cursor.pending_wrap, cursor.visible),
        (0, 0, false, true)
    );
    assert_eq!((cursor.shape, cursor.blink), (CursorShape::Unset, false));
    assert_eq!(t.kitty_flags(), KittyFlags::empty());
    assert!((0..3).all(|row| screen_row_text(&t, row).is_empty()));
}

#[test]
fn ris_keeps_titles_the_title_stack_and_resource_modes() {
    let mut t = terminal(10, 3);
    let events = feed(
        &mut t,
        b"\x1b]2;t\x07\x1b[22;2t\x1b[?1007l\x1b[?1042h\x1b[?2004h\x1bc\x1b[23;2t",
    );
    assert_eq!(events, [Event::Title("t".into()), Event::Title("t".into())]);
    assert!(!t.modes().dec(DecMode::AlternateScroll));
    assert!(t.modes().dec(DecMode::UrgencyOnBell));
    assert!(!t.modes().dec(DecMode::BracketedPaste));
}

#[test]
fn ris_clears_scrollback_and_keeps_the_size() {
    let mut t = terminal(5, 2);
    feed(&mut t, b"a\r\nb\r\nc");
    t.resize(Size::new(7, 2));
    assert_eq!(t.grid().history().len(), 1, "the setup scrolled a row off");
    feed(&mut t, b"\x1bc");
    assert_eq!(t.grid().history().len(), 0);
    assert_eq!(t.size(), Size::new(7, 2));
}

#[test]
fn ris_ends_a_synchronized_update() {
    let mut t = terminal(10, 3);
    feed(&mut t, b"\x1b[?2026h");
    assert!(t.sync_deadline().is_some());
    feed(&mut t, b"\x1bc");
    assert_eq!(t.sync_deadline(), None);
    assert!(!t.modes().dec(DecMode::SyncOutput));
}

#[test]
fn ris_damages_everything() {
    let mut t = terminal(10, 3);
    feed(&mut t, b"ab");
    take(&mut t);
    feed(&mut t, b"\x1bc");
    let (report, rows) = take(&mut t);
    assert!(report.full);
    assert_eq!(rows, [0, 1, 2]);
}

#[test]
fn decstr_resets_modes_cursor_style_and_modify_other_keys() {
    let mut t = terminal(10, 3);
    feed(
        &mut t,
        b"\x1b[4h\x1b[?25l\x1b[?7l\x1b[?1h\x1b=\x1b[5 q\x1b[>4;1m",
    );
    assert!(t.modes().ansi(AnsiMode::Insert));
    assert_eq!(t.modes().modify_other_keys(), ModifyOtherKeys::Level1);
    feed(&mut t, b"\x1b[!p");
    let modes = t.modes();
    assert!(!modes.ansi(AnsiMode::Insert));
    assert!(modes.dec(DecMode::ShowCursor));
    assert!(modes.dec(DecMode::AutoWrap));
    assert!(!modes.dec(DecMode::CursorKeys));
    assert_eq!(modes.keypad(), Keypad::Numeric);
    assert_eq!(modes.modify_other_keys(), ModifyOtherKeys::Off);
    assert!(!modes.dec(DecMode::CursorBlink));
    let cursor = t.cursor();
    assert_eq!((cursor.shape, cursor.blink), (CursorShape::Unset, false));
}

#[test]
fn decstr_keeps_text_position_and_other_modes() {
    let mut t = terminal(10, 3);
    feed(
        &mut t,
        b"ab\x1b[4h\x1b[20h\x1b[?1000h\x1b[?1004h\x1b[?2004h\x1b[>1u",
    );
    assert!(t.modes().ansi(AnsiMode::Insert));
    assert_eq!(feed(&mut t, b"\x1b[!p"), []);
    assert!(!t.modes().ansi(AnsiMode::Insert), "DECSTR reset IRM");
    assert_eq!(screen_row_text(&t, 0), "ab");
    let cursor = t.cursor();
    assert_eq!((cursor.row, cursor.col), (0, 2));
    assert!(t.modes().ansi(AnsiMode::Newline));
    assert_eq!(t.modes().mouse_tracking(), MouseTracking::Click);
    assert!(t.modes().dec(DecMode::FocusEvents));
    assert!(t.modes().dec(DecMode::BracketedPaste));
    assert_eq!(t.kitty_flags().bits(), 1);
}
