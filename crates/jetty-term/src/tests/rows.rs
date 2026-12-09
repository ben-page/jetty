//! Encoded rows, cursor, styles, wide cells and graphemes.

use std::fmt::Write as _;

use jetty_protocol::{Color, CursorShape, RowBuilder};

use super::{decoded_row, feed, screen_text, small_with_lines, term};
use crate::{RawRows, TermState, encode_rows};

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
    use jetty_protocol::flags;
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
fn cells_differing_only_by_link_encode_as_one_run() {
    let mut t = TermState::new(12, 1, 100);
    feed(
        &mut t,
        "\x1b[1ma\x1b]8;;https://a\x1b\\b\x1b]8;id=x;https://b\x1b\\c\x1b]8;;\x1b\\d",
    );
    let mut raw = RawRows::new();
    t.snapshot_rows(&[0], &mut raw);
    let mut enc = Vec::new();
    encode_rows(&raw, &mut RowBuilder::new(), &mut enc);
    let texts: Vec<&str> = enc[0].runs.iter().map(|run| run.text.as_str()).collect();
    assert_eq!(texts, ["abcd"], "links never split a wire run");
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
fn styles_past_65536_keep_text_and_color() {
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
    // Cell 69_999 (row 233, col 99) is `[1, 17, 111]`; cell 0 is black.
    assert_eq!(
        decoded_row(&t, 233, COLS)[99].style.fg,
        Color::Rgb(1, 17, 111)
    );
    assert_eq!(decoded_row(&t, 0, COLS)[0].style.fg, Color::Rgb(0, 0, 0));
}

#[test]
fn erased_cells_encode_as_spaces_with_background() {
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
fn mode_2027_is_not_honored() {
    // Grapheme clustering (mode 2027) is v2: every emoji takes its own wcwidth cells whether or
    // not a program asks for the mode.
    const FAMILY: &str = "\u{1f468}\u{200d}\u{1f469}\u{200d}\u{1f467}";
    let mut t = TermState::new(20, 3, 100);
    // Each ZWJ joins the cell before.
    feed(&mut t, FAMILY);
    assert_eq!(t.cursor().col, 6);
    let cells = decoded_row(&t, 0, 20);
    assert_eq!(cells[0].text, "\u{1f468}\u{200d}");
    assert_eq!(cells[2].text, "\u{1f469}\u{200d}");
    assert_eq!(cells[4].text, "\u{1f467}");
    feed(&mut t, &format!("\r\n\x1b[?2027h{FAMILY}"));
    assert_eq!(t.cursor().col, 6);
    assert_eq!(decoded_row(&t, 1, 20), cells);
}

#[test]
fn decom_homes_the_cursor_on_set_and_reset() {
    // VT100 and VT510 DECOM, xterm, tmux and Ghostty: setting or resetting origin mode moves the
    // cursor to the home position.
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
fn blank_lines_take_only_the_background() {
    // VT510 DL/ED, xterm ClearCells, tmux and Ghostty: blank lines from deleting, erasing or
    // scrolling take only the current background, never inverse, underline or strike.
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
