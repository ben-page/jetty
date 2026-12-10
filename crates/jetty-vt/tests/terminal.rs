//! `Terminal` through the public API only.

use std::time::Instant;

use jetty_vt::{
    AnsiMode, Config, CursorState, DamageReport, DecMode, Event, Grid, Keypad, Modes,
    MouseEncoding, MouseTracking, Size, Terminal,
};

fn terminal(cols: u16, rows: u16) -> Terminal {
    Terminal::new(Config::new(Size::new(cols, rows)))
}

fn feed(terminal: &mut Terminal, bytes: &[u8]) -> Vec<Event> {
    let mut events = Vec::new();
    terminal.feed(bytes, Instant::now(), &mut events);
    events
}

fn row_text(grid: &Grid, row: usize) -> String {
    let text: String = grid.rows()[row]
        .cells()
        .iter()
        .map(|cell| cell.ch())
        .collect();
    text.trim_end().to_owned()
}

fn screen_text(terminal: &Terminal) -> Vec<String> {
    (0..usize::from(terminal.size().rows()))
        .map(|row| row_text(terminal.grid(), row))
        .collect()
}

fn take(terminal: &mut Terminal) -> (DamageReport, Vec<u16>) {
    let mut rows = vec![99];
    let report = terminal.take_damage(Instant::now(), &mut rows);
    (report, rows)
}

fn at(terminal: &Terminal) -> (u16, u16, bool) {
    let CursorState {
        row,
        col,
        pending_wrap,
        ..
    } = terminal.cursor();
    (row, col, pending_wrap)
}

#[test]
fn terminal_is_send() {
    fn send<T: Send>() {}
    send::<Terminal>();
}

#[test]
fn feed_prints_and_moves_the_cursor() {
    let mut t = terminal(10, 3);
    assert_eq!(feed(&mut t, b"ab\r\ncd"), []);
    assert_eq!(screen_text(&t), ["ab", "cd", ""]);
    assert_eq!(at(&t), (1, 2, false));
}

#[test]
fn bel_emits_bell_in_byte_order() {
    let mut t = terminal(10, 3);
    assert_eq!(feed(&mut t, b"a\x07b\x07"), [Event::Bell, Event::Bell]);
    assert_eq!(screen_text(&t)[0], "ab");
}

#[test]
fn bel_inside_a_string_rings_the_bell_but_does_not_end_it() {
    let mut t = terminal(10, 1);
    assert_eq!(
        feed(&mut t, b"\x1b_Zx\x07y\x1b\\a\x1bPqz\x07w\x1b\\b"),
        [Event::Bell, Event::Bell]
    );
    assert_eq!(screen_text(&t), ["ab"]);
}

#[test]
fn sub_cancels_a_sequence_and_prints_the_error_character() {
    let mut t = terminal(5, 1);
    feed(&mut t, b"\x1b[3\x1aXab");
    assert_eq!(screen_text(&t), ["\u{2426}Xab"]);
    assert_eq!(at(&t), (0, 4, false));
}

#[test]
fn every_v1_dec_mode_sets_and_resets() {
    let mut t = terminal(10, 3);
    // DECCOLM is never stored while 132 columns are not allowed (tests/sequences/modes.rs).
    for mode in DecMode::ALL
        .into_iter()
        .filter(|mode| *mode != DecMode::Columns132)
    {
        let set = format!("\x1b[?{}h", mode.number());
        let reset = format!("\x1b[?{}l", mode.number());
        feed(&mut t, set.as_bytes());
        assert!(t.modes().dec(mode), "{mode:?} after set");
        feed(&mut t, reset.as_bytes());
        assert!(!t.modes().dec(mode), "{mode:?} after reset");
    }
    feed(&mut t, b"\x1b[?1;2004h");
    assert!(t.modes().dec(DecMode::CursorKeys) && t.modes().dec(DecMode::BracketedPaste));
}

#[test]
fn mouse_modes_follow_the_selection_rules() {
    let mut t = terminal(10, 3);
    feed(&mut t, b"\x1b[?1002h\x1b[?1006h");
    assert_eq!(t.modes().mouse_tracking(), MouseTracking::Drag);
    assert_eq!(t.modes().mouse_encoding(), MouseEncoding::Sgr);
    feed(&mut t, b"\x1b[?1000l\x1b[?1005l");
    assert_eq!(t.modes().mouse_tracking(), MouseTracking::Off);
    assert_eq!(t.modes().mouse_encoding(), MouseEncoding::Sgr);
}

#[test]
fn ansi_modes_set_and_reset() {
    let mut t = terminal(10, 3);
    feed(&mut t, b"\x1b[4;20h");
    assert!(t.modes().ansi(AnsiMode::Insert) && t.modes().ansi(AnsiMode::Newline));
    feed(&mut t, b"\x1b[4l");
    assert!(!t.modes().ansi(AnsiMode::Insert) && t.modes().ansi(AnsiMode::Newline));
}

#[test]
fn unknown_modes_change_nothing() {
    let mut t = terminal(10, 3);
    feed(&mut t, b"\x1b[?4h\x1b[?1034h\x1b[?9999h\x1b[2h");
    assert_eq!(*t.modes(), Modes::default());
}

#[test]
fn keypad_modes() {
    let mut t = terminal(10, 3);
    feed(&mut t, b"\x1b=");
    assert_eq!(t.modes().keypad(), Keypad::Application);
    feed(&mut t, b"\x1b>");
    assert_eq!(t.modes().keypad(), Keypad::Numeric);
}

#[test]
fn lnm_makes_linefeed_return() {
    let mut t = terminal(10, 3);
    feed(&mut t, b"\x1b[20hab\ncd");
    assert_eq!(screen_text(&t), ["ab", "cd", ""]);
    assert_eq!(at(&t), (1, 2, false));
}

#[test]
fn first_take_is_full() {
    let mut t = terminal(10, 3);
    let (report, rows) = take(&mut t);
    assert!(report.full);
    assert_eq!(rows, [0, 1, 2]);
}

#[test]
fn take_reports_rows_and_cursor_or_modes() {
    let mut t = terminal(10, 3);
    feed(&mut t, b"ab\r\ncd");
    take(&mut t);
    feed(&mut t, b"\rX");
    let (report, rows) = take(&mut t);
    assert_eq!(
        (report.full, report.cursor_or_modes, rows),
        (false, true, vec![1])
    );
    let (report, rows) = take(&mut t);
    assert_eq!(
        (report.full, report.cursor_or_modes, rows),
        (false, false, vec![])
    );
    feed(&mut t, b"\x1b[?25l");
    let (report, rows) = take(&mut t);
    assert_eq!(
        (report.full, report.cursor_or_modes, rows),
        (false, true, vec![])
    );
}

#[test]
fn unknown_sequences_produce_nothing() {
    for bytes in [
        &b"\x1b[?996n"[..],
        b"\x1b[>q",
        b"\x1b]8;;http://x\x1b\\",
        b"\x1bP+q544e\x1b\\",
        b"\x1b_Gf=1\x1b\\",
        b"\x1b[22J",
        b"\x1b%G",
        b"\x1bN",
    ] {
        let mut t = terminal(10, 3);
        feed(&mut t, b"ab");
        assert_eq!(feed(&mut t, bytes), [], "{bytes:?}");
        assert_eq!(screen_text(&t), ["ab", "", ""], "{bytes:?}");
        assert_eq!(at(&t), (0, 2, false), "{bytes:?}");
    }
}

#[test]
fn resize_keeps_state_consistent() {
    let mut t = terminal(10, 3);
    feed(&mut t, b"abcdefghij");
    take(&mut t);
    t.resize(Size::new(5, 2));
    assert_eq!(t.size(), Size::new(5, 2));
    assert_eq!(t.grid().rows().len(), 2);
    assert!(t.grid().rows().iter().all(|row| row.len() == 5));
    assert!(t.cursor().col <= 4 && t.cursor().row <= 1);
    let (report, rows) = take(&mut t);
    assert!(report.full);
    assert_eq!(rows, [0, 1]);
}
