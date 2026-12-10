//! Full and soft reset.

use jetty_vt::{
    AnsiMode, DecMode, Event, Keypad, KittyFlags, Modes, ModifyOtherKeys, MouseTracking, Point,
    ScreenKind, Size, StyleId, Terminal,
};
use jetty_vt::{Config, CursorShape};

use crate::support::{feed, screen_row_text, take, terminal, terminal_with};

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

/// Asserts the cursor is at (`row`, `col`) with no wrap pending.
fn assert_cursor_at(t: &Terminal, row: u16, col: u16) {
    let cursor = t.cursor();
    assert_eq!(
        (cursor.row, cursor.col, cursor.pending_wrap),
        (row, col, false)
    );
}

// Issue #228: RIS resets in place. Everything is back at its default except what RIS lists as kept: the size, the
// titles and their stack, the two resource-backed modes and line numbering.
#[test]
fn ris_leaves_only_what_it_lists() {
    let mut t = terminal(10, 3);
    // The titles, the resource-backed modes, then the primary screen: text with scrollback, kitty flags pushed, a
    // saved cursor, then margins, cleared tab stops, DEC Special Graphics and a pen, which the alternate screen takes.
    feed(
        &mut t,
        b"\x1b]2;t\x07\x1b[22;2t\x1b]2;u\x07\x1b[?1007l\x1b[?1042h\
          a\r\nb\r\nc\r\nd\x1b[=3u\x1b[>1u\x1b[2;3H\x1b7\
          \x1b[1;2r\x1b[3g\x1b(0\x1b[31m",
    );
    let before = t.position_at(Point { row: 0, col: 0 }).unwrap();
    t.scroll_viewport(1);
    assert_eq!(t.viewport_offset(), 1);
    take(&mut t);
    // The alternate screen, without clearing or saving: text, kitty flags pushed, a saved cursor and an OSC left
    // open.
    feed(
        &mut t,
        b"\x1b[?47hxyz\x1b[=3u\x1b[>1u\x1b[2;4H\x1b7\x1b]2;open",
    );
    // A viewport cannot be scrolled here: entering the alternate screen returned it to live, and the alternate screen
    // holds no history.
    t.scroll_viewport(1);
    assert_eq!(t.screen_kind(), ScreenKind::Alternate);
    assert_eq!(t.kitty_flags().bits(), 1);
    assert!(t.styles().len() > 1);

    assert_eq!(feed(&mut t, b"\x1bc"), [], "the open OSC was abandoned");
    assert_eq!(feed(&mut t, b"\x07"), [Event::Bell], "and does not resume");

    // Reset: the active screen, its text, scrollback and viewport, the cursor, the modes, the kitty stack, the
    // styles.
    assert_eq!(t.screen_kind(), ScreenKind::Primary);
    assert!((0..3).all(|row| screen_row_text(&t, row).is_empty()));
    assert_eq!(t.grid().history().len(), 0);
    assert_eq!(t.viewport_offset(), 0);
    assert_cursor_at(&t, 0, 0);
    let cursor = t.cursor();
    assert!(cursor.visible);
    assert_eq!((cursor.shape, cursor.blink), (CursorShape::Unset, false));
    let (modes, defaults) = (*t.modes(), Modes::default());
    for mode in DecMode::ALL {
        let expected = match mode {
            DecMode::AlternateScroll => false,
            DecMode::UrgencyOnBell => true,
            _ => defaults.dec(mode),
        };
        assert_eq!(modes.dec(mode), expected, "{mode:?}");
    }
    for mode in AnsiMode::ALL {
        assert!(!modes.ansi(mode), "{mode:?}");
    }
    assert_eq!(modes.keypad(), Keypad::Numeric);
    assert_eq!(modes.modify_other_keys(), ModifyOtherKeys::Off);
    assert_eq!(t.styles().len(), 1);
    assert_eq!(t.kitty_flags(), KittyFlags::empty());
    feed(&mut t, b"\x1b[<u");
    assert_eq!(t.kitty_flags(), KittyFlags::empty(), "the stack was empty");

    // Kept: line numbering, the title and the title stack.
    assert_eq!(t.locate(before), None);
    let after = t.position_at(Point { row: 0, col: 0 }).unwrap();
    assert!(after.line() > before.line());
    assert_eq!(
        feed(&mut t, b"\x1b[22;2t\x1b[23;2t\x1b[23;2t\x1b[23;2t"),
        [Event::Title("u".into()), Event::Title("t".into())]
    );

    // The primary screen's charsets, pen, tab stops, saved cursor and margins are reset. DECRC comes after the
    // print, as it would restore the default charsets and pen itself.
    feed(&mut t, b"q\r\t");
    let cell = t.grid().rows()[0].cells()[0];
    assert_eq!((cell.ch(), cell.style()), ('q', StyleId::DEFAULT));
    assert_cursor_at(&t, 0, 8);
    feed(&mut t, b"\x1b[3;5H\x1b8");
    assert_cursor_at(&t, 0, 0);
    feed(&mut t, b"\x1b[3;1H\n");
    assert_eq!(t.grid().history().len(), 1, "the margins cover the screen");

    // The alternate screen is blank, with an empty kitty stack and no saved cursor.
    feed(&mut t, b"\x1b[?47h");
    assert!((0..3).all(|row| screen_row_text(&t, row).is_empty()));
    assert_eq!(t.kitty_flags(), KittyFlags::empty());
    feed(&mut t, b"\x1b[<u\x1b[3;5H\x1b8");
    assert_eq!(t.kitty_flags(), KittyFlags::empty(), "the stack was empty");
    assert_cursor_at(&t, 0, 0);
    assert_eq!(t.size(), Size::new(10, 3));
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

#[test]
fn ris_keeps_the_synchronized_update_cap() {
    use std::time::{Duration, Instant};

    use crate::support::feed_at;

    let mut t = terminal(10, 3);
    let t0 = Instant::now();
    feed_at(&mut t, b"\x1b[?2026h", t0);
    feed_at(&mut t, b"\x1b[?2026h", t0 + Duration::from_millis(900));
    // RIS ends the hold as `?2026l` does, so a begin in the same output cannot start a fresh cap (t0 + 2 s).
    feed_at(
        &mut t,
        b"\x1bc\x1b[?2026h",
        t0 + Duration::from_millis(1800),
    );
    assert_eq!(t.sync_deadline(), Some(t0 + Duration::from_secs(2)));
}

#[test]
fn ris_returns_a_scrolled_viewport_to_live() {
    let mut config = Config::new(Size::new(5, 2));
    config.scrollback = 10;
    let mut t = terminal_with(config);
    feed(&mut t, b"1\r\n2\r\n3\r\n4\r\n5");
    t.scroll_viewport(2);
    assert_eq!(t.viewport_offset(), 2, "the setup scrolled the viewport");
    feed(&mut t, b"\x1bc");
    feed(&mut t, b"a\r\nb\r\nc\r\nd\r\ne");
    assert_eq!(t.viewport_offset(), 0);
}
