//! Behavioural tests for the emulation wrapper.

use std::fmt::Write as _;

use jetty_protocol::{
    CursorShape, MAX_TITLE, MouseEvent, MouseKind, MouseMode, RowBuilder, decode_row,
};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use jetty_core::{
    BlockedKind, MAX_COMMAND_LEN, MAX_NOTIFY_BODY, MAX_NOTIFY_TITLE, MarkKind, NotifySource,
    Occasion, ReportState, ShellMark, StatusReport, TerminalNotification, Urgency,
};

use crate::{DamageKind, LineBase, RawRows, TermEvent, TermState, encode_rows, sanitize_title};

fn term() -> TermState {
    TermState::new(20, 5, 1000)
}

fn feed(t: &mut TermState, s: &str) -> Vec<TermEvent> {
    let mut ev = Vec::new();
    t.feed(s.as_bytes(), &mut ev);
    ev
}

/// Decoded screen text, one line per row, trailing blanks trimmed.
fn screen_text(t: &TermState, cols: u16, rows: u16) -> String {
    let idx: Vec<u16> = (0..rows).collect();
    let mut raw = RawRows::new();
    t.snapshot_rows(&idx, &mut raw);
    let mut enc = Vec::new();
    encode_rows(&raw, &mut RowBuilder::new(), &mut enc);
    let mut out = String::new();
    let mut cells = Vec::new();
    for row in &enc {
        decode_row(row, cols, &mut cells);
        let line: String = cells
            .iter()
            .filter(|c| !c.wide_spacer)
            .map(|c| c.text.as_str())
            .collect();
        out.push_str(line.trim_end());
        out.push('\n');
    }
    out
}

#[test]
fn term_state_is_send() {
    fn assert_send<T: Send>() {}
    assert_send::<TermState>();
}

#[test]
fn size_reports_cols_and_rows() {
    let mut t = TermState::new(80, 24, 100);
    assert_eq!(t.size(), (80, 24));
    t.resize(100, 30);
    assert_eq!(t.size(), (100, 30));
    t.resize(0, 0);
    assert_eq!(t.size(), (1, 1));
}

#[test]
fn feed_text_damages_row_0() {
    let mut t = term();
    let mut rows = Vec::new();
    // Drain the initial full damage.
    t.take_damage(&mut rows);
    assert_eq!(t.take_damage(&mut rows), DamageKind::None);
    assert_eq!(rows, Vec::new());

    feed(&mut t, "hello");
    assert_eq!(t.take_damage(&mut rows), DamageKind::Partial);
    assert_eq!(rows, vec![0]);
    assert_eq!(t.take_damage(&mut rows), DamageKind::None);
}

#[test]
fn cursor_and_mode_changes_damage_the_cursor_row() {
    // A change that touches no cell (cursor visibility or shape, a mode) still reaches clients:
    // every damage report includes the cursor's row, as alacritty's did.
    for seq in [
        "\x1b[?25l",
        "\x1b[5 q",
        "\x1b[?1000h",
        "\x1b[?2004h",
        "\x1b[?1h",
    ] {
        let mut t = term();
        feed(&mut t, "ab\r\ncd");
        let mut rows = Vec::new();
        t.take_damage(&mut rows);
        assert_eq!(t.take_damage(&mut rows), DamageKind::None, "{seq:?}");
        feed(&mut t, seq);
        assert_eq!(t.take_damage(&mut rows), DamageKind::Partial, "{seq:?}");
        assert_eq!(rows, vec![1], "{seq:?}");
    }
    // Still held while a synchronized update is pending (D3).
    let mut t = term();
    let mut rows = Vec::new();
    t.take_damage(&mut rows);
    feed(&mut t, "\x1b[?2026h\x1b[?25l");
    assert_eq!(t.take_damage(&mut rows), DamageKind::None);
}

#[test]
fn resize_and_scroll_force_full_damage() {
    let mut t = term();
    let mut rows = vec![99];
    t.take_damage(&mut rows);
    t.resize(30, 6);
    assert_eq!(t.take_damage(&mut rows), DamageKind::Full);
    assert_eq!(rows, vec![0, 1, 2, 3, 4, 5]);
    for _ in 0..20 {
        feed(&mut t, "x\r\n");
    }
    t.take_damage(&mut rows);
    t.scroll(3);
    assert_eq!(t.take_damage(&mut rows), DamageKind::Full);
    assert_eq!(rows.len(), 6);
}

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
fn osc7_sets_cwd() {
    let mut t = term();
    let ev = feed(&mut t, "\x1b]7;file://host/home/u/my%20dir\x07");
    assert_eq!(ev, vec![TermEvent::Cwd("/home/u/my dir".into())]);
    let ev = feed(&mut t, "\x1b]7;file:///tmp/a\x1b\\");
    assert_eq!(ev, vec![TermEvent::Cwd("/tmp/a".into())]);
}

#[test]
fn osc7_split_across_feeds() {
    let mut t = term();
    assert_eq!(feed(&mut t, "abc\x1b]7;file://h"), Vec::new());
    assert_eq!(feed(&mut t, "ost/home/u/m"), Vec::new());
    assert_eq!(feed(&mut t, "y%2"), Vec::new());
    let ev = feed(&mut t, "0d\x1b");
    assert_eq!(ev, Vec::new());
    let ev = feed(&mut t, "\\rest");
    assert_eq!(ev, vec![TermEvent::Cwd("/home/u/my d".into())]);
}

#[test]
fn osc7_among_csi_and_split_after_esc() {
    let mut t = term();
    // SGR noise, then an OSC 7 whose introducer is split between ESC and ']'.
    assert_eq!(feed(&mut t, "\x1b[31mred\x1b[0m \x1b"), Vec::new());
    let ev = feed(&mut t, "]7;file:///a\x07\x1b[1mb\x1b\x1b]7;file:///b\x07");
    assert_eq!(
        ev,
        vec![TermEvent::Cwd("/a".into()), TermEvent::Cwd("/b".into())]
    );
    // An ESC that ends a feed and turns out to start a CSI is not an OSC.
    assert_eq!(feed(&mut t, "x\x1b"), Vec::new());
    assert_eq!(feed(&mut t, "[0m]7;file:///c\x1b\\"), Vec::new());
    // Nor is ']' right after the ESC that ended an OSC.
    assert_eq!(
        feed(&mut t, "\x1b]2;t\x1b\\]7;file:///d\x1b\\"),
        vec![TermEvent::Title("t".into())]
    );
}

#[test]
fn osc7_rejects_non_file_urls() {
    let mut t = term();
    assert_eq!(feed(&mut t, "\x1b]7;http://host/home\x07"), Vec::new());
    assert_eq!(feed(&mut t, "\x1b]7;file://host\x07"), Vec::new());
    assert_eq!(feed(&mut t, "\x1b]7;file://host/a%zz\x07"), Vec::new());
    assert_eq!(feed(&mut t, "\x1b]7;file://host/a%ff\x07"), Vec::new());
    assert_eq!(feed(&mut t, "\x1b]7;file://host/a%00b\x07"), Vec::new());
}

#[test]
fn osc7_overlong_is_dropped() {
    let mut t = term();
    let long = format!(
        "\x1b]7;file:///{}\x07",
        "a".repeat(4 * MAX_COMMAND_LEN + 2048)
    );
    assert_eq!(feed(&mut t, &long), Vec::new());
    // The scanner recovers for the next sequence.
    let ev = feed(&mut t, "\x1b]7;file:///ok\x07");
    assert_eq!(ev, vec![TermEvent::Cwd("/ok".into())]);
}

fn mark(kind: MarkKind, nonce: Option<&str>) -> TermEvent {
    TermEvent::Shell(ShellMark {
        kind,
        nonce: nonce.map(Into::into),
    })
}

#[test]
fn osc133_marks_and_exit_codes() {
    let mut t = term();
    let ev = feed(
        &mut t,
        "\x1b]133;A;jetty=n\x07\x1b]133;C;jetty=n\x1b\\\x1b]133;D;2;jetty=n\x07",
    );
    assert_eq!(
        ev,
        vec![
            mark(MarkKind::PromptStart, Some("n")),
            mark(MarkKind::CommandStart, Some("n")),
            mark(MarkKind::CommandEnd { exit: Some(2) }, Some("n")),
        ]
    );
}

#[test]
fn osc133_d_without_exit_and_unknown_kinds() {
    let mut t = term();
    assert_eq!(
        feed(&mut t, "\x1b]133;D\x07"),
        vec![mark(MarkKind::CommandEnd { exit: None }, None)]
    );
    assert_eq!(feed(&mut t, "\x1b]133;P;k=i\x07"), Vec::new());
    assert_eq!(feed(&mut t, "\x1b]133;L\x07"), Vec::new());
    assert_eq!(feed(&mut t, "\x1b]133;Z\x07"), Vec::new());
}

#[test]
fn osc633_e_unescapes_and_carries_nonce() {
    let mut t = term();
    let ev = feed(&mut t, "\x1b]633;E;echo a\\x3bb \\\\ c\\x0a;n\x07");
    assert_eq!(
        ev,
        vec![mark(
            MarkKind::CommandLine("echo a;b \\ c\n".into()),
            Some("n")
        )]
    );
}

#[test]
fn osc633_e_bad_escape_is_dropped() {
    let mut t = term();
    assert_eq!(feed(&mut t, "\x1b]633;E;bad\\q;n\x07"), Vec::new());
}

#[test]
fn osc133_c_cmdline_url_gives_untrusted_line_then_start() {
    let mut t = term();
    let ev = feed(&mut t, "\x1b]133;C;cmdline_url=git%20status\x07");
    assert_eq!(
        ev,
        vec![
            mark(MarkKind::CommandLine("git status".into()), None),
            mark(MarkKind::CommandStart, None),
        ]
    );
}

#[test]
fn osc633_e_split_across_feeds() {
    let full = "\x1b]633;E;echo a\\x3bb \\\\ c;n\x1b\\";
    let want = vec![mark(
        MarkKind::CommandLine("echo a;b \\ c".into()),
        Some("n"),
    )];
    for at in 0..=full.len() {
        let mut t = term();
        let mut ev = feed(&mut t, &full[..at]);
        ev.extend(feed(&mut t, &full[at..]));
        assert_eq!(ev, want, "split at {at}");
    }
}

#[test]
fn long_command_line_up_to_cap_is_kept_and_over_cap_dropped() {
    let mut t = term();
    let at_cap = format!("\x1b]633;E;{};n\x07", "\\x41".repeat(MAX_COMMAND_LEN));
    let ev = feed(&mut t, &at_cap);
    assert_eq!(
        ev,
        vec![mark(
            MarkKind::CommandLine("A".repeat(MAX_COMMAND_LEN)),
            Some("n")
        )]
    );
    let ev = feed(&mut t, "\x1b]133;A\x07");
    assert_eq!(ev, vec![mark(MarkKind::PromptStart, None)]);

    let over = format!("\x1b]633;E;{};n\x07", "\\x41".repeat(MAX_COMMAND_LEN + 1));
    assert_eq!(feed(&mut t, &over), Vec::new());
    let ev = feed(&mut t, "\x1b]133;A\x07");
    assert_eq!(ev, vec![mark(MarkKind::PromptStart, None)]);
}

#[test]
fn vscode_633_marks_alias_133() {
    let mut t = term();
    let ev = feed(&mut t, "\x1b]633;A\x07\x1b]633;D;0\x07");
    assert_eq!(
        ev,
        vec![
            mark(MarkKind::PromptStart, None),
            mark(MarkKind::CommandEnd { exit: Some(0) }, None),
        ]
    );
}

#[test]
fn title_is_sanitized_and_capped() {
    let mut t = term();
    // RULING: at most 255 bytes, the longest title rio-vt 0.5.32 passes on (see
    // `known_limitation_titles_over_255_bytes_are_dropped`).
    let raw = format!("{}\u{7f}\u{85}x{}", "a\x01".repeat(100), "b".repeat(50));
    assert!(raw.len() <= 255);
    let ev = feed(&mut t, &format!("\x1b]2;{raw}\x07"));
    let [TermEvent::Title(title)] = ev.as_slice() else {
        panic!("expected one title event, got {ev:?}");
    };
    assert!(!title.chars().any(char::is_control));
    assert!(title.starts_with("aaaa"));
    assert!(title.ends_with(&format!("x{}", "b".repeat(50))));
    // The cap now applies only past rio-vt's limit, so it is exercised directly.
    assert_eq!(sanitize_title(&"t".repeat(1000)).chars().count(), MAX_TITLE);
    assert_eq!(sanitize_title("a\x1b[31mb\u{9b}c"), "a[31mbc");
}

#[test]
fn known_limitation_titles_over_255_bytes_are_dropped() {
    // KNOWN LIMITATION: rio-vt 0.5.32 ignores an OSC 0/2 title over 255 bytes or with invalid
    // UTF-8 (performer/osc.rs, MAX_TITLE_BYTES), where alacritty passed it on and Jetty
    // truncated it; the tab keeps its old title. Tracked in
    // https://github.com/ben-page/jetty/issues/109.
    // Handling OSC 0/2 in Jetty's own scanner was rejected for now: rio-vt's title stack
    // (`CSI 22/23 t`) would still emit titles, giving two sources to order.
    let mut t = term();
    let ev = feed(&mut t, &format!("\x1b]2;{}\x07", "a".repeat(255)));
    assert_eq!(ev, vec![TermEvent::Title("a".repeat(255))]);
    assert_eq!(
        feed(&mut t, &format!("\x1b]2;{}\x07", "b".repeat(256))),
        Vec::new()
    );
    assert_eq!(feed_bytes(&mut t, b"\x1b]2;a\xffb\x07"), Vec::new());
}

#[test]
fn reset_title_and_bell() {
    let mut t = term();
    let ev = feed(&mut t, "\x07");
    assert_eq!(ev, vec![TermEvent::Bell]);
    // RULING: rio-vt emits a title only when it changes, so the pop restores a different title.
    feed(&mut t, "\x1b]2;one\x07\x1b[22;2t\x1b]2;two\x07");
    let ev = feed(&mut t, "\x1b[23;2t");
    assert_eq!(ev, vec![TermEvent::Title("one".into())]);
    // An empty title resets to the default (rio-vt reports it as an empty title), and so does
    // a full reset.
    assert_eq!(feed(&mut t, "\x1b]2;\x07"), vec![TermEvent::ResetTitle]);
    feed(&mut t, "\x1b]2;three\x07");
    assert!(feed(&mut t, "\x1bc").contains(&TermEvent::ResetTitle));
}

#[test]
fn da_query_produces_pty_write() {
    let mut t = term();
    let ev = feed(&mut t, "\x1b[c");
    assert!(
        ev.iter()
            .any(|e| matches!(e, TermEvent::PtyWrite(b) if b.starts_with(b"\x1b[?"))),
        "{ev:?}"
    );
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
    // A peer-supplied delta must not overflow alacritty's offset arithmetic.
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
    // A block selection takes columns 5..=6 of each line. RULING: rio-vt drops blanks at the
    // end of each range, written spaces included (crosswords/mod.rs:2725-2731); alacritty kept
    // "d " here.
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
    assert_eq!(
        t.mouse_report(&ev).unwrap(),
        vec![0x1b, b'[', b'M', 34, 255, 255]
    );
}

#[test]
fn cursor_reports_position_shape_and_visibility() {
    let mut t = term();
    feed(&mut t, "ab\r\ncd");
    let c = t.cursor();
    assert_eq!((c.row, c.col, c.visible), (1, 2, true));
    assert_eq!(c.shape, CursorShape::Unset);
    feed(&mut t, "\x1b[6 q");
    assert_eq!(t.cursor().shape, CursorShape::Beam);
    feed(&mut t, "\x1b[4 q");
    assert_eq!(t.cursor().shape, CursorShape::Underline);
    feed(&mut t, "\x1b[?25l");
    assert!(!t.cursor().visible);
    feed(&mut t, "\x1b[?25h");
    for _ in 0..30 {
        feed(&mut t, "x\r\n");
    }
    assert!(t.cursor().visible);
    t.scroll(10);
    assert!(!t.cursor().visible, "cursor scrolled out of the viewport");
}

#[test]
fn cursor_is_unset_until_the_program_sets_one() {
    let mut t = term();
    assert_eq!(t.cursor().shape, CursorShape::Unset);
    assert!(t.cursor().visible);
    feed(&mut t, "\x1b[6 q");
    assert_eq!(t.cursor().shape, CursorShape::Beam);
    feed(&mut t, "\x1b[0 q");
    assert_eq!(t.cursor().shape, CursorShape::Unset, "DECSCUSR 0 resets");
    feed(&mut t, "\x1b[?12h");
    assert_eq!(
        t.cursor().shape,
        CursorShape::Unset,
        "blink alone sets no shape"
    );
    assert!(t.cursor().visible);
    feed(&mut t, "\x1b[2 q");
    assert_eq!(
        t.cursor().shape,
        CursorShape::Block,
        "a program's block stays a block"
    );
    feed(&mut t, "\x1bc");
    assert_eq!(
        t.cursor().shape,
        CursorShape::Unset,
        "a full reset forgets the shape"
    );
}

#[test]
fn encode_rows_matches_screen() {
    let mut t = TermState::new(12, 4, 100);
    feed(
        &mut t,
        "plain\r\n\x1b[1;31mbold red\x1b[0m ok\r\n日本語 e\u{301}x\r\n\x1b[48;2;1;2;3mbg\x1b[0m",
    );
    insta::assert_snapshot!(screen_text(&t, 12, 4));
}

#[test]
fn encode_rows_carries_styles_and_zero_width() {
    use jetty_protocol::{Color, flags};
    let mut t = TermState::new(12, 3, 100);
    feed(&mut t, "\x1b[1;31mA\x1b[2;38;5;200mB\x1b[0m日e\u{301}");
    let mut raw = RawRows::new();
    t.snapshot_rows(&[0, 9], &mut raw);
    let mut enc = Vec::new();
    encode_rows(&raw, &mut RowBuilder::new(), &mut enc);
    assert_eq!(enc.len(), 1, "out-of-range rows are skipped");
    let row = &enc[0];
    assert_eq!(row.index, 0);
    assert_eq!(row.runs.len(), 4);
    assert_eq!(row.runs[0].style.fg, Color::Indexed(1));
    assert_eq!(row.runs[0].style.flags, flags::BOLD);
    assert_eq!(row.runs[1].style.fg, Color::Indexed(200));
    assert_eq!(
        row.runs[1].style.flags,
        flags::BOLD | flags::DIM,
        "SGR 2 keeps bold"
    );
    assert_eq!(row.runs[2].text, "日");
    assert_eq!(row.runs[2].style.flags, flags::WIDE);
    assert_eq!(row.runs[3].text, "e");
    assert_eq!(row.zerowidth, vec![(4, "\u{301}".to_string())]);
}

#[test]
fn zero_width_chars_are_capped_per_cell() {
    let mut t = TermState::new(12, 3, 100);
    // 100 combining marks on one base char: only the first 16 are kept.
    let marks = "\u{301}".repeat(100);
    feed(&mut t, &format!("e{marks}x"));
    let mut raw = RawRows::new();
    t.snapshot_rows(&[0], &mut raw);
    let mut enc = Vec::new();
    encode_rows(&raw, &mut RowBuilder::new(), &mut enc);
    let row = &enc[0];
    assert_eq!(row.zerowidth.len(), 1);
    assert_eq!(row.zerowidth[0].0, 0);
    assert_eq!(
        row.zerowidth[0].1.chars().count(),
        jetty_protocol::MAX_ZEROWIDTH_PER_CELL
    );
    assert_eq!(row.runs[0].text, "ex", "the next cell is unaffected");
}

#[test]
fn snapshot_rows_reuses_buffers() {
    let mut t = term();
    feed(&mut t, "abc");
    let mut raw = RawRows::new();
    t.snapshot_rows(&[0, 1, 2, 3, 4], &mut raw);
    assert_eq!(raw.len(), 5);
    let caps: Vec<usize> = (0..5).map(|i| raw.cell_capacity(i)).collect();
    assert!(caps.iter().all(|&c| c >= 20));

    t.snapshot_rows(&[1], &mut raw);
    assert_eq!(raw.len(), 1);
    let mut enc = Vec::new();
    encode_rows(&raw, &mut RowBuilder::new(), &mut enc);
    assert_eq!(enc.len(), 1);
    assert_eq!(enc[0].index, 1);
    assert_eq!(enc[0].runs.len(), 0);

    t.snapshot_rows(&[0, 1, 2, 3, 4], &mut raw);
    assert_eq!(raw.len(), 5);
    let after: Vec<usize> = (0..5).map(|i| raw.cell_capacity(i)).collect();
    assert_eq!(
        after, caps,
        "Full -> Partial -> Full keeps every row buffer"
    );
}

#[test]
fn no_sync_deadline_normally() {
    let mut t = term();
    assert!(t.sync_deadline().is_none());
    feed(&mut t, "hello");
    assert!(t.sync_deadline().is_none());
    // A resize starts no update, before or after one has ended.
    let mut rows = Vec::new();
    t.resize(30, 6);
    assert!(t.sync_deadline().is_none());
    assert_eq!(t.take_damage(&mut rows), DamageKind::Full);
    feed(&mut t, "\x1b[?2026hx\x1b[?2026l");
    t.resize(20, 5);
    assert!(t.sync_deadline().is_none());
    assert_eq!(t.take_damage(&mut rows), DamageKind::Full);
}

#[test]
fn sync_update_holds_damage_until_flushed() {
    // RULING (D3): rio-vt applies a synchronized update's bytes as they arrive (alacritty
    // buffered them), so the screen holds them at once. Clients keep the previous frame because
    // `take_damage` reports nothing while the update is pending, viewport scrolls and resizes
    // included, and reports everything once it ends.
    let mut t = term();
    for i in 0..30 {
        feed(&mut t, &format!("line {i}\r\n"));
    }
    let mut rows = Vec::new();
    t.take_damage(&mut rows);
    feed(&mut t, "\x1b[?2026hsecret");
    assert!(t.sync_deadline().is_some());
    assert_eq!(t.take_damage(&mut rows), DamageKind::None);
    t.scroll(3);
    assert_eq!(t.take_damage(&mut rows), DamageKind::None, "after a scroll");
    let deadline = t.sync_deadline();
    t.resize(30, 6);
    assert_eq!(t.take_damage(&mut rows), DamageKind::None, "after a resize");
    assert_eq!(rows, Vec::<u16>::new());
    assert_eq!(
        t.sync_deadline(),
        deadline,
        "a resize keeps the update and its deadline"
    );

    t.flush_sync();
    assert!(t.sync_deadline().is_none());
    assert_eq!(t.take_damage(&mut rows), DamageKind::Full);
    assert_eq!(rows, vec![0, 1, 2, 3, 4, 5]);
    t.scroll_to_bottom();
    assert!(screen_text(&t, 30, 6).contains("secret"));

    // An update given up with only text written is a full report too.
    t.take_damage(&mut rows);
    feed(&mut t, "\x1b[?2026hmore");
    assert_eq!(t.take_damage(&mut rows), DamageKind::None);
    t.flush_sync();
    assert_eq!(t.take_damage(&mut rows), DamageKind::Full);
    assert_eq!(rows, vec![0, 1, 2, 3, 4, 5]);
}

/// A 10x4 terminal keeping 20 history lines, with `n` lines `line N` fed one feed each and the
/// cursor left on the empty last row.
fn small_with_lines(n: usize) -> TermState {
    let mut t = TermState::new(10, 4, 20);
    for i in 0..n {
        feed(&mut t, &format!("line {i}\r\n"));
    }
    t
}

/// Every history line of `t` as `(absolute line, text)`, oldest first.
fn history_texts(t: &TermState) -> Vec<(u64, Option<String>)> {
    let base = t.line_base();
    let oldest = base.scrolled - u64::from(t.history());
    (oldest..base.scrolled)
        .map(|abs| {
            (
                abs,
                t.text_between_abs(base.epoch, (abs, 0), (abs, 9), false),
            )
        })
        .collect()
}

#[test]
fn scrolled_counts_lines_into_history() {
    let mut t = TermState::new(10, 4, 20);
    assert_eq!(t.line_base(), LineBase::default());
    for i in 0..10 {
        feed(&mut t, &format!("line {i}\r\n"));
        let base = t.line_base();
        assert_eq!(base.scrolled, u64::from(t.history()), "after line {i}");
        assert_eq!(base.epoch, 0);
    }
    assert_eq!(t.history(), 7);
}

#[test]
fn scrolled_counts_lines_after_history_is_full() {
    let mut t = TermState::new(10, 4, 20);
    for i in 0..100u64 {
        feed(&mut t, &format!("line {i}\r\n"));
        // Line i's "\r\n" makes i + 2 lines; the first screen holds 4 without scrolling.
        assert_eq!(
            t.line_base().scrolled,
            (i + 2).saturating_sub(4),
            "after line {i}"
        );
    }
    assert_eq!(t.history(), 20);
    let base = t.line_base();
    assert_eq!(base.epoch, 0);
    assert_eq!(base.scrolled, 97);
    let oldest = base.scrolled - 20;
    assert_eq!(
        t.text_between_abs(base.epoch, (oldest, 0), (oldest, 9), false)
            .as_deref(),
        Some("line 77")
    );
    // Absolute and live-relative addressing agree.
    assert_eq!(t.text_between((-20, 0), (-20, 9), false), "line 77");
}

#[test]
fn user_scroll_does_not_change_scrolled() {
    let mut t = small_with_lines(30);
    let base = t.line_base();
    t.scroll(5);
    assert_eq!(t.display_offset(), 5);
    assert_eq!(t.line_base(), base);
    t.scroll_to_bottom();
    assert_eq!(t.line_base(), base);
}

#[test]
fn rows_only_resize_keeps_the_epoch_and_tracks_lines() {
    let mut t = small_with_lines(10);
    assert_eq!(t.cursor().row, 3, "cursor on the last row");
    let base = t.line_base();
    let abs = base.scrolled + 1;
    let text = t.text_between_abs(base.epoch, (abs, 0), (abs, 9), false);
    assert_eq!(text.as_deref(), Some("line 8"));

    t.resize(10, 2);
    let after = t.line_base();
    assert_eq!(after.epoch, base.epoch);
    assert_eq!(after.scrolled, base.scrolled + 2);
    assert_eq!(
        t.text_between_abs(after.epoch, (abs, 0), (abs, 9), false),
        text
    );

    // Growing again pulls the lines back out of history.
    t.resize(10, 4);
    let grown = t.line_base();
    assert_eq!(grown.epoch, base.epoch);
    assert_eq!(grown.scrolled, base.scrolled);
    assert_eq!(
        t.text_between_abs(grown.epoch, (abs, 0), (abs, 9), false),
        text
    );
}

#[test]
fn epoch_changes_on_alt_screen_and_column_resize() {
    let mut t = small_with_lines(10);
    for seq in ["\x1b[?1049h", "\x1b[?1049l"] {
        for i in 0..10 {
            feed(&mut t, &format!("line {i}\r\n"));
        }
        let before = t.line_base();
        feed(&mut t, seq);
        let after = t.line_base();
        assert_eq!(after.epoch, before.epoch + 1, "{seq:?}");
        assert_eq!(after.scrolled, u64::from(t.history()), "{seq:?}");
    }
    let before = t.line_base();
    t.resize(12, 4);
    assert_eq!(t.line_base().epoch, before.epoch + 1, "column resize");
    assert_eq!(t.line_base().scrolled, u64::from(t.history()));
}

#[test]
fn clear_and_reset_keep_the_epoch() {
    // RULING (D2): rio-vt counts the lines dropped from history, so `scrolled` (lines dropped
    // plus lines held) keeps naming the same lines across clear screen (which pushes the screen
    // into history), clear scrollback and full reset. alacritty kept no count, so these advanced
    // the epoch.
    let mut t = small_with_lines(10);
    for seq in ["\x1b[2J", "\x1b[3J", "\x1bc"] {
        // Every case starts with history present (`3J` is a no-op without it).
        for i in 0..10 {
            feed(&mut t, &format!("line {i}\r\n"));
        }
        let before = t.line_base();
        let history = history_texts(&t);
        let screen: Vec<_> = (0..4u64)
            .map(|r| before.scrolled + r)
            .map(|abs| {
                (
                    abs,
                    t.text_between_abs(before.epoch, (abs, 0), (abs, 9), false),
                )
            })
            .collect();
        feed(&mut t, seq);
        let after = t.line_base();
        assert_eq!(after.epoch, before.epoch, "{seq:?}");
        // A history line still held reads its old text; one dropped (cap, 3J, ESC c) is None.
        let oldest = after.scrolled - u64::from(t.history());
        for (abs, text) in &history {
            let now = t.text_between_abs(after.epoch, (*abs, 0), (*abs, 9), false);
            let want = if *abs < oldest { None } else { text.clone() };
            assert_eq!(now, want, "{seq:?} line {abs}");
        }
        if seq == "\x1b[2J" {
            // The screen went into history under the same numbers.
            assert!(after.scrolled > before.scrolled, "{seq:?}");
            for (abs, text) in &screen {
                let now = t.text_between_abs(after.epoch, (*abs, 0), (*abs, 9), false);
                assert_eq!(now, *text, "{seq:?} line {abs}");
            }
        } else {
            // History dropped, nothing scrolled.
            assert_eq!(t.history(), 0, "{seq:?}");
            assert_eq!(after.scrolled, before.scrolled, "{seq:?}");
            let oldest = history.first().map_or(0, |h| h.0);
            assert_eq!(
                t.text_between_abs(after.epoch, (oldest, 0), (oldest, 9), false),
                None,
                "{seq:?}"
            );
        }
    }
}

#[test]
fn text_between_abs_rejects_old_epoch_and_rotated_lines() {
    let mut t = small_with_lines(100);
    let base = t.line_base();
    let oldest = base.scrolled - u64::from(t.history());
    assert!(
        t.text_between_abs(base.epoch, (oldest, 0), (oldest, 9), false)
            .is_some()
    );
    // A line that rotated out of history.
    assert_eq!(
        t.text_between_abs(base.epoch, (oldest - 1, 0), (oldest, 9), false),
        None
    );
    // Reversed endpoints are normalised before the check.
    assert_eq!(
        t.text_between_abs(base.epoch, (oldest, 9), (oldest - 1, 0), false),
        None
    );
    // An old epoch. RULING (D2): clear screen keeps the epoch now; the alternate screen does not.
    feed(&mut t, "\x1b[?1049h");
    assert_ne!(t.line_base().epoch, base.epoch);
    assert_eq!(
        t.text_between_abs(base.epoch, (oldest, 0), (oldest, 9), false),
        None
    );
}

#[test]
fn reverse_scroll_at_top_keeps_history_numbers() {
    // RULING (D2): a reverse scroll at the top of the screen shifts only screen rows. rio-vt
    // leaves history alone and counts nothing, so history lines keep their numbers and text.
    // (alacritty rotated the line-tracking sentinel over history too, so the epoch advanced.)
    for (seq, history) in [
        ("\x1b[H\x1bM", 10),      // RI at row 0
        ("\x1b[H\x1bM\x1bM", 10), // two RIs
        ("\x1b[2T", 10),          // SD (CSI T)
        ("\x1b[H\x1b[L", 10),     // IL at row 0
        ("\x1b[H\x1bM", 100),     // RI with history at its cap
    ] {
        let mut t = small_with_lines(history);
        assert!(t.history() > 0);
        let before = t.line_base();
        let texts = history_texts(&t);
        feed(&mut t, seq);
        assert_eq!(t.line_base(), before, "{seq:?} after {history} lines");
        assert_eq!(history_texts(&t), texts, "{seq:?} after {history} lines");
    }
}

#[test]
fn forward_then_reverse_scroll_counts_exactly() {
    // RULING (D2): two lines scroll into history and the reverse scroll touches only the screen.
    let mut t = small_with_lines(10);
    let before = t.line_base();
    let texts = history_texts(&t);
    feed(&mut t, "x\r\ny\r\n\x1b[H\x1bM");
    let after = t.line_base();
    assert_eq!(after.epoch, before.epoch);
    assert_eq!(after.scrolled, before.scrolled + 2);
    assert_eq!(history_texts(&t)[..texts.len()], texts[..]);
}

#[test]
fn mixed_scroll_at_full_history_counts_exactly() {
    // RULING (D2): with history at its cap the same feed drops the two oldest lines; the rest
    // keep their numbers and text (alacritty could not tell this from a plain forward scroll).
    let mut t = small_with_lines(100);
    let before = t.line_base();
    let texts = history_texts(&t);
    feed(&mut t, "x\r\ny\r\n\x1b[H\x1bM");
    let after = t.line_base();
    assert_eq!(after.epoch, before.epoch);
    assert_eq!(after.scrolled, before.scrolled + 2);
    for (abs, text) in &texts {
        let now = t.text_between_abs(after.epoch, (*abs, 0), (*abs, 9), false);
        if *abs < before.scrolled - u64::from(t.history()) + 2 {
            assert_eq!(now, None, "line {abs} dropped");
        } else {
            assert_eq!(now, *text, "line {abs}");
        }
    }
}

#[test]
fn known_limitation_scroll_with_a_bottom_margin_renumbers_rows_below_it() {
    // KNOWN LIMITATION (documented in `lines`): a scroll inside a region
    // with top 0 and a bottom margin counts as a scroll of the whole screen
    // (rio-vt pushes the top line into history, as alacritty did), but rows
    // below the margin stay put, so their absolute lines name other text.
    let mut t = TermState::new(10, 4, 20);
    feed(&mut t, "\x1b[1;3ra\r\nb\r\nc\x1b[4;1Hstatus\x1b[3;1H");
    let before = t.line_base();
    let status = before.scrolled + 3;
    let b = before.scrolled + 1;
    let q = |t: &TermState, abs: u64| t.text_between_abs(before.epoch, (abs, 0), (abs, 9), false);
    assert_eq!(q(&t, status).as_deref(), Some("status"));
    feed(&mut t, "\n");
    let after = t.line_base();
    assert_eq!(after.epoch, before.epoch);
    assert_eq!(after.scrolled, before.scrolled + 1);
    assert_eq!(
        q(&t, b).as_deref(),
        Some("b"),
        "rows inside the region track"
    );
    assert_eq!(
        q(&t, status).as_deref(),
        Some(""),
        "the status row does not"
    );
}

/// Every line of `t` from the oldest held to the bottom of the screen, as `(absolute line, text)`.
fn all_texts(t: &TermState, rows: u16) -> Vec<(u64, Option<String>)> {
    let base = t.line_base();
    let oldest = base.scrolled - u64::from(t.history());
    (oldest..base.scrolled + u64::from(rows))
        .map(|abs| {
            (
                abs,
                t.text_between_abs(base.epoch, (abs, 0), (abs, 9), false),
            )
        })
        .collect()
}

#[test]
fn rows_grow_past_the_scrollback_cap_keeps_numbers() {
    // rio-vt counts blank rows as evicted when a grow needs more rows than history and its cap
    // can give; the tracker discounts them, so every line keeps its number.
    for (scrollback, lines, grown) in [(2, 10, 10), (20, 100, 30)] {
        let mut t = TermState::new(10, 4, scrollback);
        for i in 0..lines {
            feed(&mut t, &format!("line {i}\r\n"));
        }
        let before = t.line_base();
        let history = t.history();
        let texts = all_texts(&t, 4);
        t.resize(10, grown);
        let after = t.line_base();
        assert_eq!(after.epoch, before.epoch, "scrollback {scrollback}");
        for (abs, text) in &texts {
            let now = t.text_between_abs(after.epoch, (*abs, 0), (*abs, 9), false);
            assert_eq!(now, *text, "scrollback {scrollback}, line {abs}");
        }
        // Lines pulled out of history: live row r is still absolute line `scrolled + r`.
        assert_eq!(
            after.scrolled + u64::from(history),
            before.scrolled + u64::from(t.history()),
            "scrollback {scrollback}"
        );
    }
}

#[test]
fn text_between_abs_rejects_lines_below_the_screen() {
    // Shrinking drops the blank rows below the cursor; their absolute lines
    // name nothing until the screen grows again.
    let mut t = TermState::new(10, 4, 20);
    feed(&mut t, "a\r\nb");
    let base = t.line_base();
    t.resize(10, 2);
    assert_eq!(t.line_base(), base, "only blank rows were dropped");
    let below = base.scrolled + 3;
    assert_eq!(
        t.text_between_abs(base.epoch, (below, 0), (below, 9), false),
        None
    );
    // The end is still clamped to the screen.
    let top = base.scrolled;
    assert_eq!(
        t.text_between_abs(base.epoch, (top, 0), (below, 9), false)
            .as_deref(),
        Some("a\nb")
    );
}

#[test]
fn shrink_that_drops_text_below_the_cursor_bumps_the_epoch() {
    // The rows below the cursor are discarded, and growing back brings blank
    // rows: "d" would turn into "" under the same absolute line.
    let mut t = TermState::new(10, 4, 20);
    feed(&mut t, "a\r\nb\r\nc\r\nd\x1b[2;1H");
    let base = t.line_base();
    let d = base.scrolled + 3;
    assert_eq!(
        t.text_between_abs(base.epoch, (d, 0), (d, 9), false)
            .as_deref(),
        Some("d")
    );
    t.resize(10, 2);
    assert_eq!(t.line_base().epoch, base.epoch + 1);
    assert_eq!(t.text_between_abs(base.epoch, (d, 0), (d, 9), false), None);
}

#[test]
fn one_feed_far_past_history_counts_every_line() {
    let mut t = TermState::new(10, 4, 20);
    let big = (0..5000).fold(String::new(), |mut s, i| {
        writeln!(s, "l{i}\r").expect("writing to a String cannot fail");
        s
    });
    feed(&mut t, &big);
    let base = t.line_base();
    assert_eq!(base.epoch, 0);
    // 5001 lines, 4 on screen.
    assert_eq!(base.scrolled, 4997);
    let oldest = base.scrolled - 20;
    assert_eq!(
        t.text_between_abs(base.epoch, (oldest, 0), (oldest, 9), false)
            .as_deref(),
        Some("l4977")
    );
}

// --- Engine behaviours the rio-vt port must keep or fix (ADR-0018) ---

/// Viewport row `row` decoded into `cols` cells.
fn decoded_row(t: &TermState, row: u16, cols: u16) -> Vec<jetty_protocol::DecodedCell> {
    let mut raw = RawRows::new();
    t.snapshot_rows(&[row], &mut raw);
    let mut enc = Vec::new();
    encode_rows(&raw, &mut RowBuilder::new(), &mut enc);
    let mut cells = Vec::new();
    decode_row(&enc[0], cols, &mut cells);
    cells
}

#[test]
fn cursor_stays_visible_when_scrolled_but_on_screen() {
    let mut t = small_with_lines(30);
    feed(&mut t, "\x1b[2;1H");
    assert_eq!(t.cursor().row, 1);
    t.scroll(1);
    let c = t.cursor();
    assert!(c.visible, "the viewport still shows the cursor's row");
    assert_eq!(c.row, 2);
    t.scroll(10);
    assert!(!t.cursor().visible, "cursor scrolled out of the viewport");
}

#[test]
fn scroll_during_sync_update_holds_damage() {
    let mut t = small_with_lines(30);
    let mut rows = Vec::new();
    t.take_damage(&mut rows);
    feed(&mut t, "\x1b[?2026hhalf");
    t.scroll(3);
    assert_eq!(
        t.take_damage(&mut rows),
        DamageKind::None,
        "held while pending"
    );
    assert_eq!(rows, Vec::<u16>::new());
    t.flush_sync();
    assert_eq!(t.take_damage(&mut rows), DamageKind::Full);
    assert_eq!(rows, vec![0, 1, 2, 3]);
}

#[test]
fn styles_past_the_cap_keep_text() {
    // More distinct styles than a u16 style id can name: the overflow may lose its colours
    // (ADR-0018 known limit), never its text.
    const CELLS: u32 = 70_000;
    const COLS: u16 = 300;
    const ROWS: u16 = 240;
    let mut t = TermState::new(COLS, ROWS, 0);
    let letter = |i: u32| char::from(b'a' + u8::try_from(i % 26).unwrap_or(0));
    let mut bytes = String::new();
    for i in 0..CELLS {
        let [_, r, g, b] = i.to_be_bytes();
        write!(bytes, "\x1b[38;2;{r};{g};{b}m{}", letter(i)).expect("writing to a String");
    }
    feed(&mut t, &bytes);
    let mut want = String::new();
    for row in 0..u32::from(ROWS) {
        let start = row * u32::from(COLS);
        let end = (start + u32::from(COLS)).min(CELLS);
        want.extend((start..end).map(letter));
        want.push('\n');
    }
    assert_eq!(screen_text(&t, COLS, ROWS), want);
}

#[test]
fn erased_cells_encode_as_spaces_with_background() {
    use jetty_protocol::Color;
    let mut t = term();
    feed(&mut t, "\x1b[44m\x1b[2J");
    let cells = decoded_row(&t, 0, 20);
    for (col, cell) in cells.iter().enumerate() {
        assert_eq!(cell.text, " ", "col {col}");
        assert_eq!(cell.style.bg, Color::Indexed(4), "col {col}");
        assert_eq!(cell.style.fg, Color::Default, "col {col}");
        assert_eq!(cell.style.flags, 0, "col {col}");
        assert!(!cell.wide_spacer, "col {col}");
    }
}

#[test]
fn cursor_on_a_wide_spacer_reports_the_wide_cell() {
    use jetty_protocol::flags;
    // A wide char in the last two columns leaves the cursor on its spacer (pending wrap).
    let mut t = TermState::new(10, 3, 100);
    feed(&mut t, "abcdefgh日");
    let c = t.cursor();
    assert_eq!((c.row, c.col), (0, 8));
    let cells = decoded_row(&t, 0, 10);
    assert_eq!(cells[8].text, "日");
    assert_eq!(cells[8].style.flags, flags::WIDE);
    assert!(cells[9].wide_spacer, "the snapshot skips the spacer");
    // A cursor moved onto a spacer mid-row reports the wide cell too.
    feed(&mut t, "\r\n日x\x1b[2;2H");
    let c = t.cursor();
    assert_eq!((c.row, c.col), (1, 0));
}

#[test]
fn grapheme_cluster_only_after_mode_2027() {
    use jetty_protocol::flags;
    const FAMILY: &str = "\u{1f468}\u{200d}\u{1f469}\u{200d}\u{1f467}";
    let mut t = TermState::new(20, 3, 100);
    // Off by default: every emoji takes its own wcwidth cells, each ZWJ joins the cell before.
    feed(&mut t, FAMILY);
    assert_eq!(t.cursor().col, 6);
    let cells = decoded_row(&t, 0, 20);
    assert_eq!(cells[0].text, "\u{1f468}\u{200d}");
    assert_eq!(cells[2].text, "\u{1f469}\u{200d}");
    assert_eq!(cells[4].text, "\u{1f467}");
    // Mode 2027: one wide cell, the rest as zero-width characters.
    feed(&mut t, &format!("\r\n\x1b[?2027h{FAMILY}"));
    assert_eq!(t.cursor().col, 2);
    let cells = decoded_row(&t, 1, 20);
    assert_eq!(cells[0].text, FAMILY);
    assert_eq!(cells[0].style.flags, flags::WIDE);
    assert!(cells[1].wide_spacer);
    assert_eq!(cells[2].text, " ");
}

#[test]
#[ignore = "rio-vt 0.5.32: raphamorim/rio#2151"]
fn decom_homes_the_cursor_on_set_and_reset() {
    // VT100 and VT510 DECOM, xterm, tmux and Ghostty: setting or resetting origin mode moves the
    // cursor to the home position (raphamorim/rio#2151).
    let pos = |t: &TermState| {
        let c = t.cursor();
        (c.row, c.col)
    };
    let mut t = TermState::new(10, 6, 100);
    feed(&mut t, "\x1b[3;5H\x1b[?6h");
    assert_eq!(pos(&t), (0, 0), "set, no region");
    feed(&mut t, "\x1b[3;5H\x1b[?6l");
    assert_eq!(pos(&t), (0, 0), "reset, no region");

    // With a region, set homes to its top-left (row 1 on screen, (0,0) within the margins);
    // reset to the screen's.
    let mut t = TermState::new(10, 6, 100);
    feed(&mut t, "\x1b[2;4r\x1b[5;5H\x1b[?6h");
    assert_eq!(pos(&t), (1, 0), "set, region 2..4");
    feed(&mut t, "\x1b[2;3H\x1b[?6l");
    assert_eq!(pos(&t), (0, 0), "reset, region 2..4");
}

#[test]
#[ignore = "rio-vt 0.5.32: raphamorim/rio#2152"]
fn blank_lines_take_only_the_background() {
    // VT510 DL/ED, xterm ClearCells, tmux and Ghostty: blank lines from deleting, erasing or
    // scrolling take only the current background, never inverse, underline or strike
    // (raphamorim/rio#2152).
    use jetty_protocol::Color;
    let blank = |cells: &[jetty_protocol::DecodedCell], bg: Color, what: &str| {
        for (col, cell) in cells.iter().enumerate() {
            assert_eq!(cell.text, " ", "{what} col {col}");
            assert_eq!(cell.style.flags, 0, "{what} col {col}");
            assert_eq!(cell.style.bg, bg, "{what} col {col}");
        }
    };
    // DL with inverse: the line added at the bottom.
    let mut t = term();
    feed(&mut t, "\x1b[7m\x1b[M\x1b[0m");
    blank(&decoded_row(&t, 4, 20), Color::Default, "DL inverse");
    // DL with inverse and a background: background only.
    let mut t = term();
    feed(&mut t, "\x1b[7;9;44m\x1b[M\x1b[0m");
    blank(
        &decoded_row(&t, 4, 20),
        Color::Indexed(4),
        "DL inverse+strike on blue",
    );
    // ED 2 with inverse.
    let mut t = term();
    feed(&mut t, "\x1b[7m\x1b[2J\x1b[0m");
    for row in 0..5 {
        blank(&decoded_row(&t, row, 20), Color::Default, "ED 2 inverse");
    }
    // Scrolling with underline: only the written text is underlined.
    let mut t = TermState::new(10, 4, 20);
    feed(&mut t, "\x1b[4m1\r\n2\r\n3\r\n4\r\n5\r\n6\x1b[0m");
    for (row, digit) in (0..4).zip(["3", "4", "5", "6"]) {
        let cells = decoded_row(&t, row, 10);
        assert_eq!(cells[0].text, digit);
        assert_eq!(cells[0].style.flags, jetty_protocol::flags::UNDERLINE);
        blank(&cells[1..], Color::Default, "scroll underline");
    }
}

#[test]
fn kitty_keyboard_query_gets_no_reply() {
    // Kitty keyboard reporting is off until #108, so `CSI ? u` gets no reply.
    let mut t = term();
    let ev = feed(&mut t, "\x1b[?u");
    assert!(writes(&ev).is_empty(), "{ev:?}");
}

#[test]
fn da1_reply_matches_alacritty() {
    // rio-vt's DA1 advertises sixel (4) and OSC 52 (52), neither of which Jetty supports; the
    // reply is rewritten to the one alacritty sent. A richer DA1 is a separate decision.
    let mut t = term();
    assert_eq!(writes(&feed(&mut t, "\x1b[c")), vec![b"\x1b[?6c".to_vec()]);
    assert_eq!(writes(&feed(&mut t, "\x1b[0c")), vec![b"\x1b[?6c".to_vec()]);
}

#[test]
fn allowed_replies_match_alacritty() {
    // Every reply kind alacritty_terminal 0.26 sent, with exact bytes.
    let mut t = term();
    let mut one = |q: &str, want: &[u8]| {
        assert_eq!(writes(&feed(&mut t, q)), vec![want.to_vec()], "{q:?}");
    };
    // DA2 carries the engine's version (rio-vt 0.5.32 here); it changes on upgrade.
    one("\x1b[>c", b"\x1b[>0;532;1c");
    one("\x1b[5n", b"\x1b[0n");
    one("ab\r\ncd\x1b[6n", b"\x1b[2;3R");
    one("\x1b[?2004h\x1b[?2004$p", b"\x1b[?2004;1$y");
    one("\x1b[4$p", b"\x1b[4;2$y");
    one("\x1b[18t", b"\x1b[8;5;20t");
}

#[test]
fn xtsmgraphics_gets_no_reply() {
    // rio-vt reports sixel graphics attributes; Jetty shows no images until #56.
    let mut t = term();
    let ev = feed(&mut t, "\x1b[?1;1;0S");
    assert!(writes(&ev).is_empty(), "{ev:?}");
}

#[test]
fn xtgettcap_gets_no_reply() {
    // rio-vt answers `TN=rio`, the identity XTVERSION is kept from leaking too.
    let mut t = term();
    let ev = feed(&mut t, "\x1bP+q544e\x1b\\");
    assert!(writes(&ev).is_empty(), "{ev:?}");
}

#[test]
fn cell_pixel_size_query_gets_no_reply() {
    // rio-vt answers `CSI 16 t` with a 0x0-pixel cell (it knows no pixel sizes here); alacritty
    // sent no reply.
    let mut t = term();
    let ev = feed(&mut t, "\x1b[16t");
    assert!(writes(&ev).is_empty(), "{ev:?}");
}

#[test]
fn kitty_graphics_query_gets_no_reply() {
    // Jetty shows no images until #56, so the kitty graphics query gets no reply (rio-vt answers
    // OK even with its `graphics` feature off; alacritty ignored APC).
    let mut t = term();
    let ev = feed(&mut t, "\x1b_Gi=31,s=1,v=1,a=q,t=d,f=24;AAAA\x1b\\");
    assert!(writes(&ev).is_empty(), "{ev:?}");
}

#[test]
fn xtversion_gets_no_reply() {
    // rio-vt names itself ("Rio 0.5.32"); alacritty sent no reply. Jetty answers as itself later.
    let mut t = term();
    let ev = feed(&mut t, "\x1b[>q");
    assert!(writes(&ev).is_empty(), "{ev:?}");
    // Control: other queries on the same terminal still get replies.
    assert_eq!(
        writes(&feed(&mut t, "\x1b[6n")),
        vec![b"\x1b[1;1R".to_vec()]
    );
}

// --- OSC 7501 program status ---

const STATUS_REPLY: &[u8] = b"\x1b]7501;?\x1b\\";

fn b64(s: &str) -> String {
    BASE64.encode(s)
}

/// `ESC ] <payload> ESC \`.
fn osc(payload: &str) -> String {
    format!("\x1b]{payload}\x1b\\")
}

fn report(state: ReportState) -> StatusReport {
    StatusReport {
        state,
        id: None,
        kind: None,
        progress: None,
        app: None,
        title: None,
        msg: None,
    }
}

fn statuses(ev: &[TermEvent]) -> Vec<StatusReport> {
    ev.iter()
        .filter_map(|e| match e {
            TermEvent::ProgramStatus(r) => Some(r.clone()),
            _ => None,
        })
        .collect()
}

fn writes(ev: &[TermEvent]) -> Vec<Vec<u8>> {
    ev.iter()
        .filter_map(|e| match e {
            TermEvent::PtyWrite(b) => Some(b.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn program_status_report_parses_fields() {
    let mut t = term();
    let payload = format!(
        "7501;state=blocked:kind=permission:app=claude-code:id=a/b:progress=40:msg={}:title={}",
        b64("Allow rm?"),
        b64("fix-auth")
    );
    let want = TermEvent::ProgramStatus(StatusReport {
        state: ReportState::Blocked,
        id: Some("a/b".into()),
        kind: Some(BlockedKind::Permission),
        progress: Some(40),
        app: Some("claude-code".into()),
        title: Some("fix-auth".into()),
        msg: Some("Allow rm?".into()),
    });
    assert_eq!(feed(&mut t, &osc(&payload)), vec![want.clone()]);
    assert_eq!(feed(&mut t, &format!("\x1b]{payload}\x07")), vec![want]);
}

#[test]
fn program_status_skips_bad_pairs_and_unknown_keys() {
    let mut t = term();
    let ev = feed(&mut t, &osc("7501;state=done:zzz=1:noequals:=x"));
    assert_eq!(statuses(&ev), vec![report(ReportState::Done)]);
}

#[test]
fn program_status_requires_known_state() {
    let mut t = term();
    for payload in ["7501;app=x", "7501;state=busy", "7501;", "7501;state="] {
        assert_eq!(feed(&mut t, &osc(payload)), Vec::new(), "{payload}");
    }
    // Control: a known state on the same terminal is reported.
    assert_eq!(statuses(&feed(&mut t, &osc("7501;state=idle"))).len(), 1);
}

#[test]
fn program_status_rejects_control_chars_and_oversize() {
    let mut t = term();
    let mut none = |payload: String| {
        assert_eq!(feed(&mut t, &osc(&payload)), Vec::new(), "{payload:.80}");
    };
    none(format!("7501;state=done:msg={}", b64("two\nlines")));
    none(format!("7501;state=done:title={}", b64("bell\u{85}")));
    none(format!("7501;state=done:msg={}", "A".repeat(2736)));
    none(format!("7501;state=done:title={}", b64(&"t".repeat(193))));
    none("7501;state=done:app=claude!".into());
    none(format!("7501;state=done:app={}", "a".repeat(33)));
    none("7501;state=done:id=a/b/c/d/e/f/g/h/i".into());
    none(format!("7501;state=done:id=a/{}", "s".repeat(33)));
    none("7501;state=done:id=a//b".into());
    none("7501;state=done:msg=A".into());
    none(format!(
        "7501;state=done:msg={}",
        BASE64.encode([0xff, 0xfe])
    ));
    // 2 (`ESC ]`) + 5 (`7501;`) + payload + 2 (`ESC \`) = 4097 bytes.
    none(format!("7501;state=done:zzz={}", "a".repeat(4073)));

    // The limits themselves are allowed.
    let mut one = |payload: String| {
        let ev = feed(&mut t, &osc(&payload));
        let got = statuses(&ev);
        assert_eq!(got.len(), 1, "{payload:.80}");
        got.into_iter()
            .next()
            .unwrap_or_else(|| report(ReportState::Clear))
    };
    let r = one(format!("7501;state=done:msg={}", b64(&"m".repeat(2048))));
    assert_eq!(r.msg.map(|m| m.len()), Some(2048));
    let r = one(format!("7501;state=done:title={}", b64(&"t".repeat(192))));
    assert_eq!(r.title.map(|m| m.len()), Some(192));
    let r = one(format!(
        "7501;state=done:id=a/b/c/d/e/f/g/{}:app={}",
        "s".repeat(32),
        "a".repeat(32)
    ));
    assert_eq!(r.id.map(|i| i.len()), Some(46));
    one(format!("7501;state=done:zzz={}", "a".repeat(4072)));
    // Unpadded base64 decodes too.
    let r = one("7501;state=done:msg=aGk".into());
    assert_eq!(r.msg.as_deref(), Some("hi"));

    let r = one("7501;state=blocked:kind=nope".into());
    assert_eq!((r.state, r.kind), (ReportState::Blocked, None));
    let r = one("7501;state=working:progress=101".into());
    assert_eq!((r.state, r.progress), (ReportState::Working, None));
    let r = one("7501;state=working:progress=100".into());
    assert_eq!(r.progress, Some(100));
}

#[test]
fn program_status_query_gets_reply() {
    let mut t = term();
    let ev = feed(&mut t, &osc("7501;?"));
    assert_eq!(ev, vec![TermEvent::PtyWrite(STATUS_REPLY.to_vec())]);
    let ev = feed(&mut t, "ab\x1b]7501;?\x07cd");
    assert_eq!(ev, vec![TermEvent::PtyWrite(STATUS_REPLY.to_vec())]);
    // Splitting the parse at the query loses no text.
    assert_eq!(screen_text(&t, 20, 5).lines().next(), Some("abcd"));
}

#[test]
fn program_status_query_reply_precedes_da_reply() {
    let check = |ev: &[TermEvent]| {
        let w = writes(ev);
        assert_eq!(w.len(), 2, "{ev:?}");
        assert_eq!(w[0], STATUS_REPLY);
        assert!(w[1].starts_with(b"\x1b[?"), "{ev:?}");
    };
    let mut t = term();
    check(&feed(&mut t, "\x1b]7501;?\x1b\\\x1b[c"));

    // Split mid-OSC: the query completes in the second feed.
    let mut t = term();
    let mut ev = feed(&mut t, "\x1b]75");
    ev.extend(feed(&mut t, "01;?\x1b\\\x1b[c"));
    check(&ev);

    // Split inside the terminator.
    let mut t = term();
    let mut ev = feed(&mut t, "\x1b]7501;?\x1b");
    ev.extend(feed(&mut t, "\\\x1b[c"));
    check(&ev);

    // DA first, then the query: replies keep the query order.
    let mut t = term();
    let w = writes(&feed(&mut t, "\x1b[c\x1b]7501;?\x07"));
    assert_eq!(w.len(), 2);
    assert!(w[0].starts_with(b"\x1b[?"));
    assert_eq!(w[1], STATUS_REPLY);
}

// --- OSC 9 / 99 / 777 notifications ---

fn notification(source: NotifySource, title: Option<&str>, body: &str) -> TerminalNotification {
    TerminalNotification {
        source,
        title: title.map(str::to_owned),
        body: body.to_owned(),
        urgency: None,
        occasion: None,
    }
}

fn notifications(ev: &[TermEvent]) -> Vec<TerminalNotification> {
    ev.iter()
        .filter_map(|e| match e {
            TermEvent::Notification(n) => Some(n.clone()),
            _ => None,
        })
        .collect()
}

fn feed_bytes(t: &mut TermState, b: &[u8]) -> Vec<TermEvent> {
    let mut ev = Vec::new();
    t.feed(b, &mut ev);
    ev
}

#[test]
fn osc9_text_is_notification_but_conemu_codes_are_not() {
    let mut t = term();
    let ev = feed(&mut t, "\x1b]9;Build finished\x07");
    assert_eq!(
        ev,
        vec![TermEvent::Notification(notification(
            NotifySource::Osc9,
            None,
            "Build finished"
        ))]
    );
    assert_eq!(feed(&mut t, "\x1b]9;4;1;50\x07"), Vec::new());
    assert_eq!(feed(&mut t, "\x1b]9;1\x07"), Vec::new());
    // Digits followed by text are a message.
    assert_eq!(
        notifications(&feed(&mut t, "\x1b]9;3 tests failed\x07")),
        vec![notification(NotifySource::Osc9, None, "3 tests failed")]
    );
}

#[test]
fn osc777_notify_has_title_and_body() {
    let mut t = term();
    let ev = feed(&mut t, "\x1b]777;notify;Claude;Needs input\x07");
    assert_eq!(
        ev,
        vec![TermEvent::Notification(notification(
            NotifySource::Osc777,
            Some("Claude"),
            "Needs input"
        ))]
    );
    assert_eq!(feed(&mut t, "\x1b]777;other;x\x07"), Vec::new());
    // A `;` in the body stays in the body.
    assert_eq!(
        notifications(&feed(&mut t, &osc("777;notify;T;a;b"))),
        vec![notification(NotifySource::Osc777, Some("T"), "a;b")]
    );
}

#[test]
fn osc99_title_and_body_chunks_make_one_notification() {
    let mut t = term();
    assert_eq!(feed(&mut t, &osc("99;i=1:d=0:p=title;Build")), Vec::new());
    assert_eq!(feed(&mut t, &osc("99;i=1:d=0:p=body;fin")), Vec::new());
    let ev = feed(&mut t, &osc("99;i=1:p=body;ished"));
    assert_eq!(
        ev,
        vec![TermEvent::Notification(notification(
            NotifySource::Osc99,
            Some("Build"),
            "finished"
        ))]
    );
}

#[test]
fn osc99_single_chunk_urgency_and_base64() {
    let mut t = term();
    assert_eq!(
        notifications(&feed(&mut t, &osc("99;;Hello"))),
        vec![notification(NotifySource::Osc99, Some("Hello"), "")]
    );
    let ev = feed(
        &mut t,
        &osc(&format!("99;u=2:e=1;{}", b64("Deploy failed"))),
    );
    let mut want = notification(NotifySource::Osc99, Some("Deploy failed"), "");
    want.urgency = Some(Urgency::Critical);
    assert_eq!(notifications(&ev), vec![want]);
    let ev = feed(&mut t, &osc("99;u=0;x"));
    assert_eq!(notifications(&ev)[0].urgency, Some(Urgency::Low));

    let ev = feed(&mut t, &osc("99;o=invisible;x"));
    let mut want = notification(NotifySource::Osc99, Some("x"), "");
    want.occasion = Some(Occasion::Invisible);
    assert_eq!(notifications(&ev), vec![want]);
    let ev = feed(&mut t, &osc("99;o=sometimes;x"));
    assert_eq!(
        notifications(&ev),
        vec![notification(NotifySource::Osc99, Some("x"), "")]
    );

    // `u` and `o` from earlier chunks of an id carry to the event; the last value wins.
    feed(&mut t, &osc("99;i=k:d=0:u=0:o=always;T"));
    let ev = feed(&mut t, &osc("99;i=k:u=1:p=body;B"));
    let mut want = notification(NotifySource::Osc99, Some("T"), "B");
    want.urgency = Some(Urgency::Normal);
    want.occasion = Some(Occasion::Always);
    assert_eq!(notifications(&ev), vec![want]);
}

#[test]
fn osc99_queries_and_other_payloads_are_ignored() {
    let mut t = term();
    for payload in [
        "99;p=?;",
        "99;i=q:p=?;",
        "99;p=icon;aWNvbg==",
        "99;p=buttons;OK",
        "99;e=1;!!",
        "99;no-payload-separator",
    ] {
        assert_eq!(feed(&mut t, &osc(payload)), Vec::new(), "{payload}");
    }
    // An ignored chunk does not disturb a pending id.
    feed(&mut t, &osc("99;i=z:d=0;Title"));
    feed(&mut t, &osc("99;i=z:d=0:p=icon;eA=="));
    let ev = feed(&mut t, &osc("99;i=z:p=body;Body"));
    assert_eq!(
        notifications(&ev),
        vec![notification(NotifySource::Osc99, Some("Title"), "Body")]
    );
}

#[test]
fn osc99_pending_ids_are_bounded() {
    let mut t = term();
    for n in 1..=5 {
        assert_eq!(
            feed(&mut t, &osc(&format!("99;i={n}:d=0;t{n}"))),
            Vec::new()
        );
    }
    // The first-opened id was dropped: finishing it with no text yields nothing.
    assert_eq!(feed(&mut t, &osc("99;i=1;")), Vec::new());
    for n in 2..=5 {
        let title = format!("t{n}");
        assert_eq!(
            notifications(&feed(&mut t, &osc(&format!("99;i={n};")))),
            vec![notification(NotifySource::Osc99, Some(&title), "")],
            "id {n}"
        );
    }
    // An id over 64 bytes is ignored.
    let long = "i".repeat(65);
    assert_eq!(feed(&mut t, &osc(&format!("99;i={long};x"))), Vec::new());
}

#[test]
fn each_notification_is_its_own_event() {
    let mut t = term();
    let ev = feed(&mut t, "\x1b]9;same\x07\x1b]9;same\x07");
    let one = notification(NotifySource::Osc9, None, "same");
    assert_eq!(notifications(&ev), vec![one.clone(), one]);
}

#[test]
fn notification_text_is_sanitised_and_capped() {
    let mut t = term();
    // C0, DEL and C1 controls are removed.
    let ev = feed(&mut t, "\x1b]9;a\x01b\x7fc\u{85}d\x07");
    assert_eq!(
        notifications(&ev),
        vec![notification(NotifySource::Osc9, None, "abcd")]
    );
    // Invalid UTF-8 is replaced, not dropped.
    let ev = feed_bytes(&mut t, b"\x1b]9;a\xffb\x07");
    assert_eq!(notifications(&ev)[0].body, "a\u{fffd}b");
    // Caps.
    let ev = feed(&mut t, &format!("\x1b]9;{}\x07", "x".repeat(3000)));
    assert_eq!(notifications(&ev)[0].body.chars().count(), MAX_NOTIFY_BODY);
    let ev = feed(&mut t, &osc(&format!("777;notify;{};b", "T".repeat(300))));
    let n = &notifications(&ev)[0];
    assert_eq!(
        n.title.as_deref().map(|s| s.chars().count()),
        Some(MAX_NOTIFY_TITLE)
    );
    // A pending OSC 99 id is capped as it accumulates.
    let chunk = "y".repeat(1000);
    for _ in 0..3 {
        feed(&mut t, &osc(&format!("99;i=c:d=0:p=body;{chunk}")));
    }
    let ev = feed(&mut t, &osc(&format!("99;i=c:p=body;{chunk}")));
    assert_eq!(notifications(&ev)[0].body.chars().count(), MAX_NOTIFY_BODY);
    let ev = feed(&mut t, &osc(&format!("99;e=1;{}", b64("ti\ttle"))));
    assert_eq!(notifications(&ev)[0].title.as_deref(), Some("title"));
}
