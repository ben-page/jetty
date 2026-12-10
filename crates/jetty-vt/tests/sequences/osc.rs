//! OSC sequences that report to the host: cwd, notifications, progress, shell marks and program status.

use jetty_vt::{
    CursorShape, Event, MarkKinds, MarkProtocol, Notification, NotifySource, ProgressReport,
    ProgressState, ShellMark,
};

use crate::support::{feed, reply, terminal};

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
