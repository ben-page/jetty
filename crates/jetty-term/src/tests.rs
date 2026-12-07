//! Behavioural tests for the emulation wrapper.

use std::fmt::Write as _;

use jetty_protocol::{
    CursorShape, MAX_TITLE, MouseEvent, MouseKind, MouseMode, RowBuilder, decode_row,
};

use jetty_core::{MAX_COMMAND_LEN, MarkKind, ShellMark};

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
    let raw = format!("{}\u{7f}\u{85}x{}", "a\x01".repeat(500), "b".repeat(500));
    let ev = feed(&mut t, &format!("\x1b]2;{raw}\x07"));
    let [TermEvent::Title(title)] = ev.as_slice() else {
        panic!("expected one title event, got {ev:?}");
    };
    assert!(title.chars().count() <= MAX_TITLE);
    assert!(!title.chars().any(char::is_control));
    assert!(title.starts_with("aaaa"));
    assert_eq!(sanitize_title("a\x1b[31mb\u{9b}c"), "a[31mbc");
}

#[test]
fn reset_title_and_bell() {
    let mut t = term();
    let ev = feed(&mut t, "\x07");
    assert_eq!(ev, vec![TermEvent::Bell]);
    feed(&mut t, "\x1b]2;one\x07\x1b[22;2t");
    let ev = feed(&mut t, "\x1b[23;2t");
    assert!(
        ev.contains(&TermEvent::ResetTitle) || ev.contains(&TermEvent::Title("one".into())),
        "{ev:?}"
    );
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
    // A block selection takes columns 5..=6 of each line.
    assert_eq!(t.text_between((0, 6), (1, 5), true), " w\nd ");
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
}

#[test]
fn sync_update_hidden_until_flushed() {
    let mut t = term();
    let mut rows = Vec::new();
    t.take_damage(&mut rows);
    feed(&mut t, "\x1b[?2026hsecret");
    assert!(t.sync_deadline().is_some());
    assert!(!screen_text(&t, 20, 5).contains("secret"));
    t.take_damage(&mut rows);

    t.flush_sync();
    assert!(t.sync_deadline().is_none());
    assert!(screen_text(&t, 20, 5).starts_with("secret"));
    assert_ne!(t.take_damage(&mut rows), DamageKind::None);
    assert!(rows.contains(&0));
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
fn epoch_changes_on_clear_reset_alt_screen_and_column_resize() {
    let mut t = small_with_lines(10);
    for seq in ["\x1b[2J", "\x1b[3J", "\x1bc", "\x1b[?1049h", "\x1b[?1049l"] {
        // Every case starts with history present (`3J` is a no-op without it).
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
    // An old epoch.
    feed(&mut t, "\x1b[2J");
    assert_ne!(t.line_base().epoch, base.epoch);
    assert_eq!(
        t.text_between_abs(base.epoch, (oldest, 0), (oldest, 9), false),
        None
    );
}

#[test]
fn reverse_scroll_at_top_bumps_the_epoch() {
    // A reverse scroll at the top of the screen shifts only screen rows, but
    // alacritty rotates the sentinel over history too; following it would
    // renumber history lines, so the epoch advances instead.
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
        feed(&mut t, seq);
        let after = t.line_base();
        assert_eq!(
            after.epoch,
            before.epoch + 1,
            "{seq:?} after {history} lines"
        );
        assert_eq!(after.scrolled, u64::from(t.history()), "{seq:?}");
    }
}

#[test]
fn forward_then_reverse_scroll_in_one_feed_bumps_the_epoch() {
    // Net +1 scroll while history grows by 2: the sentinel ends at a
    // plausible line, but the counts disagree.
    let mut t = small_with_lines(10);
    let before = t.line_base();
    feed(&mut t, "x\r\ny\r\n\x1b[H\x1bM");
    assert_eq!(t.line_base().epoch, before.epoch + 1);
}

#[test]
fn known_limitation_mixed_scroll_at_full_history() {
    // KNOWN LIMITATION (documented in `lines`): with history at its cap, a
    // feed that scrolls forward and reverse with a forward net cannot be told
    // from a plain forward scroll, so history lines are renumbered by the
    // reverse part without an epoch change.
    let mut t = small_with_lines(100);
    let before = t.line_base();
    feed(&mut t, "x\r\ny\r\n\x1b[H\x1bM");
    let after = t.line_base();
    assert_eq!(after.epoch, before.epoch);
    assert_eq!(after.scrolled, before.scrolled + 1);
}

#[test]
fn known_limitation_scroll_with_a_bottom_margin_renumbers_rows_below_it() {
    // KNOWN LIMITATION (documented in `lines`): a scroll inside a region
    // with top 0 and a bottom margin counts as a scroll of the whole screen,
    // but rows below the margin stay put, so their absolute lines name other
    // text. alacritty 0.26 keeps the margins private.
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
