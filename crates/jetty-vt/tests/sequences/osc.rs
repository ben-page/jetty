//! OSC sequences that report to the host (cwd, notifications, progress, shell marks, program status) and OSC 8
//! hyperlinks.

use jetty_vt::{
    Config, CursorShape, Event, MarkKinds, MarkProtocol, Notification, NotifySource, Point,
    ProgressReport, ProgressState, ShellMark, Size, Terminal,
};

use crate::support::{feed, reply, screen_row_text, terminal, terminal_with};

fn cwd(payload: &[u8]) -> Event {
    Event::Cwd(payload.to_vec())
}

fn notification(source: NotifySource, title: &[u8], body: &[u8]) -> Event {
    Event::Notification(Notification {
        source,
        title: title.to_vec(),
        body: body.to_vec(),
    })
}

fn progress(state: ProgressState, percent: Option<u8>) -> Event {
    Event::Progress(ProgressReport { state, percent })
}

fn kitty(metadata: &[u8], payload: &[u8]) -> Event {
    Event::KittyNotification {
        metadata: metadata.to_vec(),
        payload: payload.to_vec(),
    }
}

fn mark(protocol: MarkProtocol, kind: u8, fields: &[&[u8]]) -> Event {
    Event::ShellMark(ShellMark {
        protocol,
        kind,
        fields: fields.iter().map(|field| field.to_vec()).collect(),
    })
}

fn osc(number_and_payload: &str) -> Vec<u8> {
    format!("\x1b]{number_and_payload}\x07").into_bytes()
}

#[test]
fn osc7_reports_the_payload_raw() {
    let mut t = terminal(10, 1);
    assert_eq!(
        feed(&mut t, b"\x1b]7;file://h/a%20b\x07"),
        [cwd(b"file://h/a%20b")]
    );
    assert_eq!(feed(&mut t, b"\x1b]7;\xff\x07"), [cwd(&[0xff])]);
}

#[test]
fn osc9_text_is_a_notification() {
    let mut t = terminal(10, 1);
    assert_eq!(
        feed(&mut t, &osc("9;build done")),
        [notification(NotifySource::Osc9, b"", b"build done")]
    );
    assert_eq!(
        feed(&mut t, &osc("9;1 file")),
        [notification(NotifySource::Osc9, b"", b"1 file")]
    );
}

#[test]
fn osc9_numeric_commands_are_not_notifications() {
    let mut t = terminal(10, 1);
    for payload in ["1;100", "2;x", "9;C:\\", "12", "5"] {
        assert_eq!(feed(&mut t, &osc(&format!("9;{payload}"))), [], "{payload}");
    }
}

#[test]
fn osc9_4_reports_progress() {
    let mut t = terminal(10, 1);
    let cases = [
        ("4;1;42", ProgressState::Set, Some(42)),
        ("4;3", ProgressState::Indeterminate, None),
        ("4;2;100", ProgressState::Error, Some(100)),
        ("4;4;7", ProgressState::Paused, Some(7)),
        ("4;0", ProgressState::Remove, None),
        ("4;0;50", ProgressState::Remove, None),
        ("4;2", ProgressState::Error, None),
    ];
    for (payload, state, percent) in cases {
        assert_eq!(
            feed(&mut t, &osc(&format!("9;{payload}"))),
            [progress(state, percent)],
            "{payload}"
        );
    }
}

#[test]
fn osc9_4_drops_malformed_reports() {
    let mut t = terminal(10, 1);
    for payload in ["4", "4;5;10", "4;x"] {
        assert_eq!(feed(&mut t, &osc(&format!("9;{payload}"))), [], "{payload}");
    }
    assert_eq!(
        feed(&mut t, &osc("9;4;1;x")),
        [progress(ProgressState::Set, None)]
    );
    assert_eq!(
        feed(&mut t, &osc("9;4;1;250")),
        [progress(ProgressState::Set, Some(100))]
    );
}

#[test]
fn osc50_sets_the_cursor_shape_only() {
    let mut t = terminal(10, 1);
    let style = |t: &mut jetty_vt::Terminal, bytes: &[u8]| {
        assert_eq!(feed(t, bytes), []);
        let cursor = t.cursor();
        (cursor.shape, cursor.blink)
    };
    assert_eq!(
        style(&mut t, b"\x1b[1 q\x1b]50;CursorShape=1\x07"),
        (CursorShape::Bar, true)
    );
    assert_eq!(
        style(&mut t, b"\x1b]50;CursorShape=2\x07"),
        (CursorShape::Underline, true)
    );
    assert_eq!(
        style(&mut t, b"\x1b]50;CursorShape=0\x07"),
        (CursorShape::Block, true)
    );
    assert_eq!(
        style(&mut t, b"\x1b]50;CursorShape=3\x07"),
        (CursorShape::Block, true)
    );
    assert_eq!(
        style(&mut t, b"\x1b]50;fixed\x07"),
        (CursorShape::Block, true)
    );
}

#[test]
fn osc99_reports_each_chunk_raw() {
    let mut t = terminal(10, 1);
    assert_eq!(
        feed(
            &mut t,
            b"\x1b]99;i=1:d=0;Hello\x1b\\\x1b]99;i=1:p=body;Wor;ld\x1b\\\x1b]99;i=2\x1b\\"
        ),
        [
            kitty(b"i=1:d=0", b"Hello"),
            kitty(b"i=1:p=body", b"Wor;ld"),
            kitty(b"i=2", b"")
        ]
    );
}

#[test]
fn shell_marks_are_reported_with_raw_fields() {
    let mut t = terminal(10, 1);
    assert_eq!(
        feed(
            &mut t,
            b"\x1b]133;A;aid=7;cl=m\x07\x1b]133;D;0\x07\x1b]633;E;ls\\x3b;n0nce\x07"
        ),
        [
            mark(MarkProtocol::Osc133, b'A', &[b"aid=7", b"cl=m"]),
            mark(MarkProtocol::Osc133, b'D', &[b"0"]),
            mark(MarkProtocol::Osc633, b'E', &[b"ls\\x3b", b"n0nce"]),
        ]
    );
}

#[test]
fn a_megabyte_of_separators_marks_nothing() {
    let mut t = terminal(10, 1);
    let mut input = b"\x1b]133;A".to_vec();
    input.extend(std::iter::repeat_n(b';', 1_000_000));
    input.push(0x07);
    let events = feed(&mut t, &input);
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, Event::ShellMark(_))),
        "{} events",
        events.len()
    );
    assert_eq!(t.grid().rows()[0].marks(), MarkKinds::empty());
    assert_eq!(
        feed(&mut t, b"\x1b]133;A\x07"),
        [mark(MarkProtocol::Osc133, b'A', &[])]
    );
    assert_eq!(t.grid().rows()[0].marks(), MarkKinds::PROMPT);
}

#[test]
fn osc777_notify_is_a_notification_and_other_verbs_are_ignored() {
    let mut t = terminal(10, 1);
    assert_eq!(
        feed(&mut t, &osc("777;notify;Build;done; 3 warnings")),
        [notification(
            NotifySource::Osc777,
            b"Build",
            b"done; 3 warnings"
        )]
    );
    assert_eq!(
        feed(&mut t, &osc("777;notify")),
        [notification(NotifySource::Osc777, b"", b"")]
    );
    assert_eq!(feed(&mut t, &osc("777;preexec")), []);
}

#[test]
fn osc7501_report_and_query() {
    let mut t = terminal(10, 1);
    assert_eq!(
        feed(&mut t, &osc("7501;state=working:app=x")),
        [Event::ProgramStatus(b"state=working:app=x".to_vec())]
    );
    assert_eq!(feed(&mut t, &osc("7501;?")), [Event::ProgramStatusQuery]);
    assert_eq!(
        feed(&mut t, &osc("7501;?x")),
        [Event::ProgramStatus(b"?x".to_vec())]
    );
}

#[test]
fn events_and_replies_keep_byte_order() {
    let mut t = terminal(10, 1);
    assert_eq!(
        feed(
            &mut t,
            b"\x1b]7;a\x07\x1b[5n\x1b]9;n\x07\x07\x1b]7501;?\x07\x1b[c"
        ),
        [
            cwd(b"a"),
            reply("\x1b[0n"),
            notification(NotifySource::Osc9, b"", b"n"),
            Event::Bell,
            Event::ProgramStatusQuery,
            reply("\x1b[?62;22c"),
        ]
    );
}

type Cells = ((i64, u16), (i64, u16));

/// The link at (`row`, `col`): its URI and the (row, column) ends of its ranges.
#[allow(
    clippy::expect_used,
    reason = "a helper of the tests: a point off the grid or a stale position fails the test"
)]
fn link(t: &Terminal, row: i64, col: u16) -> Option<(String, Vec<Cells>)> {
    let at = t
        .position_at(Point { row, col })
        .expect("the point is on the grid");
    let found = t.link_at(at).expect("the position is held")?;
    let end = |position| {
        let point = t.locate(position).expect("a range end is held");
        (point.row, point.col)
    };
    let ranges = found
        .ranges
        .iter()
        .map(|range| (end(range.start), end(range.end)))
        .collect();
    Some((found.uri.to_owned(), ranges))
}

fn uri(t: &Terminal, row: i64, col: u16) -> Option<String> {
    link(t, row, col).map(|(uri, _)| uri)
}

fn linked(uri: &str, ranges: &[Cells]) -> (String, Vec<Cells>) {
    (uri.to_owned(), ranges.to_vec())
}

fn with_scrollback(cols: u16, rows: u16, scrollback: usize) -> Terminal {
    let mut config = Config::new(Size::new(cols, rows));
    config.scrollback = scrollback;
    terminal_with(config)
}

#[test]
fn osc8_links_written_cells() {
    let mut t = terminal(10, 1);
    assert_eq!(
        feed(&mut t, b"\x1b]8;;https://a\x1b\\ab\x1b]8;;\x1b\\c"),
        []
    );
    let expected = Some(linked("https://a", &[((0, 0), (0, 1))]));
    assert_eq!(link(&t, 0, 0), expected);
    assert_eq!(link(&t, 0, 1), expected);
    assert_eq!(link(&t, 0, 2), None);
    assert_eq!(link(&t, 0, 5), None, "a blank is not linked");
}

#[test]
fn osc8_keeps_only_the_id_parameter() {
    let mut t = terminal(10, 1);
    feed(
        &mut t,
        b"\x1b]8;foo=bar:id=x:baz;u\x1b\\ab\x1b]8;;\x1b\\-\x1b]8;id=x;u\x1b\\c",
    );
    assert_eq!(
        link(&t, 0, 0),
        Some(linked("u", &[((0, 0), (0, 1)), ((0, 3), (0, 3))])),
        "foo and baz are ignored, so both runs carry id x"
    );
}

#[test]
fn osc8_link_survives_a_uri_with_semicolons() {
    let mut t = terminal(10, 1);
    feed(&mut t, b"\x1b]8;;http://h/a;b\x1b\\a");
    assert_eq!(uri(&t, 0, 0).as_deref(), Some("http://h/a;b"));
}

#[test]
fn sgr0_keeps_the_link() {
    let mut t = terminal(10, 1);
    feed(&mut t, b"\x1b]8;;u\x1b\\\x1b[1ma\x1b[0mb\x1b[31;4mc");
    assert_eq!(link(&t, 0, 1), Some(linked("u", &[((0, 0), (0, 2))])));
}

#[test]
fn decsc_decrc_restore_the_link() {
    let mut t = terminal(10, 2);
    feed(
        &mut t,
        b"\x1b]8;;u\x1b\\\x1b7\x1b]8;;\x1b\\\x1b[2;1Ha\x1b8b",
    );
    assert_eq!(screen_row_text(&t, 1), "a");
    assert_eq!(uri(&t, 1, 0), None, "the link ended before a");
    assert_eq!(screen_row_text(&t, 0), "b");
    assert_eq!(uri(&t, 0, 0).as_deref(), Some("u"), "DECRC restored it");
}

#[test]
fn ris_ends_the_link() {
    let mut t = terminal(10, 1);
    feed(&mut t, b"\x1b]8;;u\x1b\\\x1bcab");
    assert_eq!(screen_row_text(&t, 0), "ab");
    assert_eq!(uri(&t, 0, 0), None);
}

#[test]
fn decstr_ends_the_link() {
    let mut t = terminal(10, 1);
    feed(&mut t, b"\x1b]8;;u\x1b\\a\x1b[!pb");
    assert_eq!(uri(&t, 0, 0).as_deref(), Some("u"));
    assert_eq!(uri(&t, 0, 1), None);
}

#[test]
fn erase_does_not_spread_the_link() {
    let mut t = terminal(10, 2);
    feed(&mut t, b"\x1b]8;;u\x1b\\abcd\x1b[3D\x1b[K\x1b[2J");
    assert_eq!(uri(&t, 0, 0), None, "ED 2 left blanks without the link");
    feed(&mut t, b"\x1b[Habcd\x1b[3D\x1b[K");
    assert_eq!(uri(&t, 0, 0).as_deref(), Some("u"));
    for col in 1..10 {
        assert_eq!(uri(&t, 0, col), None, "EL left col {col} unlinked");
    }
    feed(&mut t, b"\n\x1b[L");
    assert_eq!(uri(&t, 1, 0), None, "IL inserted unlinked blanks");
}

#[test]
fn a_wrapped_link_is_one_range() {
    let mut t = terminal(4, 3);
    feed(&mut t, b"\x1b]8;;u\x1b\\abcdef");
    let expected = Some(linked("u", &[((0, 0), (1, 1))]));
    assert_eq!(link(&t, 0, 0), expected);
    assert_eq!(link(&t, 1, 1), expected);
    assert_eq!(link(&t, 1, 2), None);
}

#[test]
fn a_hard_break_ends_the_range() {
    let mut t = terminal(4, 3);
    feed(&mut t, b"\x1b]8;;u\x1b\\ab\r\ncd");
    assert_eq!(link(&t, 1, 0), Some(linked("u", &[((1, 0), (1, 1))])));
}

#[test]
fn a_wide_character_is_covered_by_its_range() {
    let mut t = terminal(4, 2);
    feed(
        &mut t,
        "\x1b]8;;u\x1b\\a\u{4e16}\u{754c}\x1b]8;;\x1b\\b".as_bytes(),
    );
    assert_eq!(screen_row_text(&t, 0), "a\u{4e16}");
    let expected = Some(linked("u", &[((0, 0), (1, 1))]));
    assert_eq!(
        link(&t, 0, 2),
        expected,
        "the spacer answers for its character, and the leading spacer at col 3 does not break the run"
    );
    assert_eq!(link(&t, 1, 1), expected);
    assert_eq!(link(&t, 1, 2), None);
}

#[test]
fn same_id_runs_light_together() {
    let mut t = terminal(20, 2);
    feed(
        &mut t,
        b"\x1b]8;id=x;u\x1b\\ab\x1b]8;;\x1b\\--\x1b]8;id=x;u\x1b\\cd\x1b]8;;\x1b\\\r\n",
    );
    let both = Some(linked("u", &[((0, 0), (0, 1)), ((0, 4), (0, 5))]));
    assert_eq!(link(&t, 0, 0), both);
    assert_eq!(link(&t, 0, 5), both);
    feed(
        &mut t,
        b"\x1b]8;;u\x1b\\ab\x1b]8;;\x1b\\--\x1b]8;;u\x1b\\cd",
    );
    assert_eq!(link(&t, 1, 0), Some(linked("u", &[((1, 0), (1, 1))])));
    assert_eq!(link(&t, 1, 5), Some(linked("u", &[((1, 4), (1, 5))])));
}

#[test]
fn another_id_or_uri_is_another_link() {
    let mut t = terminal(20, 1);
    feed(
        &mut t,
        b"\x1b]8;id=x;u\x1b\\a\x1b]8;id=y;u\x1b\\b\x1b]8;id=x;v\x1b\\c\x1b]8;;\x1b\\-\x1b]8;id=x;u\x1b\\d",
    );
    assert_eq!(
        link(&t, 0, 0),
        Some(linked("u", &[((0, 0), (0, 0)), ((0, 4), (0, 4))]))
    );
    assert_eq!(link(&t, 0, 1), Some(linked("u", &[((0, 1), (0, 1))])));
    assert_eq!(link(&t, 0, 2), Some(linked("v", &[((0, 2), (0, 2))])));
}

#[test]
fn a_uri_over_4096_bytes_is_dropped() {
    let mut t = terminal(10, 3);
    let long = "u".repeat(4097);
    feed(
        &mut t,
        format!("\x1b]8;;first\x1b\\a\x1b]8;;{long}\x1b\\b").as_bytes(),
    );
    assert_eq!(screen_row_text(&t, 0), "ab", "the text still prints");
    assert_eq!(uri(&t, 0, 0).as_deref(), Some("first"));
    assert_eq!(
        uri(&t, 0, 1),
        None,
        "the long URI ended the link and started none"
    );
    let longest = "u".repeat(4096);
    feed(&mut t, format!("\r\n\x1b]8;;{longest}\x1b\\c").as_bytes());
    assert_eq!(uri(&t, 1, 0), Some(longest), "4096 bytes is accepted");
    feed(&mut t, b"\r\n\x1b]8;;\xff\xfe\x1b\\d");
    assert_eq!(uri(&t, 2, 0), None, "a URI that is not UTF-8 ends the link");
}

#[test]
fn distinct_links_are_collected() {
    const COLS: u16 = 80;
    const ROWS: u16 = 24;
    const SCROLLBACK: usize = 1_000;
    let mut t = with_scrollback(COLS, ROWS, SCROLLBACK);
    let mut chunk = Vec::new();
    for batch in 0..100 {
        chunk.clear();
        for line in 0..1_000 {
            let n = batch * 1_000 + line;
            chunk.extend_from_slice(
                format!("\x1b]8;;https://example.com/{n}\x1b\\line {n}\x1b]8;;\x1b\\\r\n")
                    .as_bytes(),
            );
        }
        feed(&mut t, &chunk);
    }
    // Bound: every live style is referenced by a held cell or by a pen (each screen's pen and erase style, live
    // and saved: 8), plus the default. A collection runs at the latest when the table passes its trigger, so the
    // table never holds more than the cells it could need: (scrollback + screen rows) * cols + pens + 1. Without
    // collection it would hold all 100 000 links' styles.
    let cells = (SCROLLBACK + usize::from(ROWS)) * usize::from(COLS);
    let bound = cells + 8 + 1;
    let held = t.styles().len();
    assert!(held <= bound, "{held} styles held, bound {bound}");
    assert!(
        held < 100_000,
        "{held} styles held: links were not collected"
    );
    let oldest = -i64::try_from(t.grid().history().len()).unwrap_or(0);
    let text: String = t
        .grid()
        .history()
        .get(0)
        .expect("history is full")
        .cells()
        .iter()
        .map(|c| c.ch())
        .collect();
    let n = text.trim().strip_prefix("line ").expect("a line of output");
    assert_eq!(
        uri(&t, oldest, 0),
        Some(format!("https://example.com/{n}")),
        "the oldest held row keeps its link"
    );
    assert_eq!(
        uri(&t, i64::from(ROWS) - 2, 0).as_deref(),
        Some("https://example.com/99999")
    );
}

#[test]
fn link_ids_have_no_16_bit_cap() {
    const COLS: u16 = 1_000;
    const ROWS: u16 = 70;
    let mut t = with_scrollback(COLS, ROWS, 0);
    let mut bytes = Vec::new();
    for n in 0..70_000 {
        bytes.extend_from_slice(format!("\x1b]8;;u{n}\x1b\\x").as_bytes());
    }
    feed(&mut t, &bytes);
    assert!(t.styles().len() > 70_000, "every link is live at once");
    for n in 0..70_000u32 {
        let row = i64::from(n / u32::from(COLS));
        let col = u16::try_from(n % u32::from(COLS)).unwrap_or(0);
        assert_eq!(uri(&t, row, col), Some(format!("u{n}")), "cell {n}");
    }
}

#[test]
fn links_survive_reflow() {
    let mut t = with_scrollback(10, 3, 100);
    feed(&mut t, b"\x1b]8;;u\x1b\\abcdefgh\x1b]8;;\x1b\\");
    t.resize(Size::new(4, 3));
    assert_eq!(screen_row_text(&t, 0), "abcd");
    assert_eq!(link(&t, 0, 0), Some(linked("u", &[((0, 0), (1, 3))])));
    assert_eq!(link(&t, 1, 3), Some(linked("u", &[((0, 0), (1, 3))])));
}

#[test]
fn a_truncated_osc8_ends_the_link() {
    let mut t = terminal(10, 1);
    let mut bytes = b"\x1b]8;;first\x1b\\a\x1b]8;;".to_vec();
    // Past the parser's OSC cap (1 MiB), so the string reaches dispatch truncated.
    bytes.resize(bytes.len() + (1 << 20) + 16, b'u');
    bytes.extend_from_slice(b"\x1b\\b");
    feed(&mut t, &bytes);
    assert_eq!(screen_row_text(&t, 0), "ab", "the text still prints");
    assert_eq!(uri(&t, 0, 0).as_deref(), Some("first"));
    assert_eq!(uri(&t, 0, 1), None, "the truncated OSC 8 ended the link");
}

#[test]
fn a_long_wrapped_link_is_capped_around_the_query() {
    let mut t = terminal(10, 120);
    let mut bytes = b"\x1b]8;id=x;u\x1b\\".to_vec();
    bytes.resize(bytes.len() + 1_000, b'x');
    feed(&mut t, &bytes);
    assert_eq!(
        screen_row_text(&t, 99),
        "xxxxxxxxxx",
        "the link wraps over rows 0 to 99"
    );
    assert_eq!(
        link(&t, 50, 3),
        Some(linked("u", &[((34, 0), (66, 9))])),
        "the run is walked at most 16 rows before and after the queried row"
    );
    assert_eq!(link(&t, 5, 0), Some(linked("u", &[((0, 0), (21, 9))])));
}
