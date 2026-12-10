//! OSC 7, shell marks (133/633), titles and the bell.

use std::fmt::Write as _;
use std::time::Instant;

use jetty_core::{MAX_COMMAND_LEN, MarkKind, ShellMark};
use jetty_protocol::MAX_TITLE;

use super::{fed, feed, feed_bytes, term};
use crate::{
    EventBatch, MAX_BATCH_NOTIFICATIONS, MAX_BATCH_REPLY_BYTES, MAX_BATCH_SHELL_MARKS,
    MAX_BATCH_STATUS_REPORTS, TermEvent, TermState, sanitize_title,
};

fn cwd_of(host: &str, path: &str) -> TermEvent {
    TermEvent::Cwd {
        host: host.into(),
        path: path.into(),
    }
}

#[test]
fn osc7_sets_cwd() {
    let mut t = term();
    let ev = feed(&mut t, "\x1b]7;file://host/home/u/my%20dir\x07");
    assert_eq!(ev, vec![cwd_of("host", "/home/u/my dir")]);
    let ev = feed(&mut t, "\x1b]7;file:///tmp/a\x1b\\");
    assert_eq!(ev, vec![cwd_of("", "/tmp/a")]);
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
    assert_eq!(ev, vec![cwd_of("host", "/home/u/my d")]);
}

#[test]
fn osc7_among_csi_and_split_after_esc() {
    let mut t = term();
    // SGR noise, then an OSC 7 whose introducer is split between ESC and ']'.
    assert_eq!(feed(&mut t, "\x1b[31mred\x1b[0m \x1b"), Vec::new());
    // One batch keeps only its latest cwd, so the two OSC 7s come in two feeds.
    let ev = feed(&mut t, "]7;file:///a\x07\x1b[1mb\x1b");
    assert_eq!(ev, vec![cwd_of("", "/a")]);
    let ev = feed(&mut t, "\x1b]7;file:///b\x07");
    assert_eq!(ev, vec![cwd_of("", "/b")]);
    // The same `ESC ESC ]7` in one feed: the second ESC starts the OSC.
    let ev = feed(&mut t, "\x1b[1mb\x1b\x1b]7;file:///e\x07");
    assert_eq!(ev, vec![cwd_of("", "/e")]);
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
    assert_eq!(ev, vec![cwd_of("", "/ok")]);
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
    let raw = format!("{}\u{7f}\u{85}x{}", "a\x01".repeat(100), "b".repeat(50));
    let ev = feed(&mut t, &format!("\x1b]2;{raw}\x07"));
    let [TermEvent::Title(title)] = ev.as_slice() else {
        panic!("expected one title event, got {ev:?}");
    };
    assert!(!title.chars().any(char::is_control));
    assert!(title.starts_with("aaaa"));
    assert!(title.ends_with(&format!("x{}", "b".repeat(50))));
    assert_eq!(sanitize_title(&"t".repeat(1000)).chars().count(), MAX_TITLE);
    assert_eq!(sanitize_title("a\x1b[31mb\u{9b}c"), "a[31mbc");
}

#[test]
fn long_titles_are_truncated_not_dropped() {
    let mut t = term();
    let ev = feed(&mut t, &format!("\x1b]2;{}\x07", "b".repeat(300)));
    let [TermEvent::Title(title)] = ev.as_slice() else {
        panic!("expected one title event, got {ev:?}");
    };
    assert!(!title.is_empty() && title.chars().all(|c| c == 'b'));
    assert!(title.chars().count() <= MAX_TITLE);
    assert_eq!(
        feed_bytes(&mut t, b"\x1b]2;a\xffb\x07"),
        vec![TermEvent::Title("a\u{FFFD}b".into())]
    );
}

#[test]
fn reset_title_and_bell() {
    let mut t = term();
    let ev = feed(&mut t, "\x07");
    assert_eq!(ev, vec![TermEvent::Bell]);
    feed(&mut t, "\x1b]2;one\x07\x1b[22;2t\x1b]2;two\x07");
    let ev = feed(&mut t, "\x1b[23;2t");
    assert_eq!(ev, vec![TermEvent::Title("one".into())]);
    // An empty title resets to the default.
    assert_eq!(feed(&mut t, "\x1b]2;\x07"), vec![TermEvent::ResetTitle]);
    // A full reset keeps the title (ruled by corpus case ris_keeps_the_title_stack).
    feed(&mut t, "\x1b]2;three\x07");
    assert!(!feed(&mut t, "\x1bc").contains(&TermEvent::ResetTitle));
}

/// Input with every policy OSC, the events it gives and its reply bytes.
fn policy_oscs() -> (String, Vec<TermEvent>, Vec<u8>) {
    use jetty_core::{NotifySource, ReportState, StatusReport, TerminalNotification};

    use crate::program_status::CAPABILITY_REPLY;

    let notification = |source| {
        TermEvent::Notification(
            TerminalNotification::new(source, Some("T"), "B", None, None)
                .expect("a plain title and body make a notification"),
        )
    };
    let input = "\x1b]7;file://h/a\x1b\\\
                 \x1b]133;C;cmdline_url=ls;jetty=n\x07\
                 \x1b]633;E;x\\x3by;n\x07\
                 \x1b]7501;state=idle\x1b\\\
                 \x1b]7501;?\x1b\\\x1b[c\
                 \x1b]99;i=1:d=0;T\x1b\\\x1b]99;i=1:p=body;B\x1b\\\
                 \x1b]777;notify;T;B\x07";
    let events = vec![
        cwd_of("h", "/a"),
        mark(MarkKind::CommandLine("ls".into()), Some("n")),
        mark(MarkKind::CommandStart, Some("n")),
        mark(MarkKind::CommandLine("x;y".into()), Some("n")),
        TermEvent::ProgramStatus(StatusReport {
            state: ReportState::Idle,
            id: None,
            app: None,
            title: None,
            msg: None,
        }),
        notification(NotifySource::Osc99),
        notification(NotifySource::Osc777),
    ];
    let replies = [CAPABILITY_REPLY, b"\x1b[?62;22c"].concat();
    (input.to_owned(), events, replies)
}

/// The events and replies of feeding `parts` one batch each, concatenated.
fn feed_parts(t: &mut TermState, parts: &[&str]) -> (Vec<TermEvent>, Vec<u8>) {
    let mut events = Vec::new();
    let mut replies = Vec::new();
    for part in parts {
        let b = fed(t, part.as_bytes(), Instant::now());
        events.extend_from_slice(b.events());
        replies.extend_from_slice(b.replies());
    }
    (events, replies)
}

#[test]
fn every_policy_osc_survives_a_split_at_every_offset() {
    let (full, events, replies) = policy_oscs();
    let want = (events, replies);
    assert_eq!(feed_parts(&mut term(), &[&full]), want, "one feed");
    for at in 0..=full.len() {
        let got = feed_parts(&mut term(), &[&full[..at], &full[at..]]);
        assert_eq!(got, want, "split at {at}");
    }
}

#[test]
fn osc_events_come_in_byte_order_with_replies() {
    // Events keep the byte order among themselves, and replies keep the order of their queries.
    let b = fed(
        &mut term(),
        b"\x1b]7;file:///a\x1b\\\x1b[5n\x1b]133;A\x07\x1b[c\x1b]2;t\x07\x1b[6n",
        Instant::now(),
    );
    assert_eq!(
        b.events(),
        [
            cwd_of("", "/a"),
            mark(MarkKind::PromptStart, None),
            TermEvent::Title("t".into()),
        ]
    );
    assert_eq!(b.replies(), b"\x1b[0n\x1b[?62;22c\x1b[1;1R");
}

/// One batch of `input`.
fn batch_of(input: &[u8]) -> EventBatch {
    fed(&mut term(), input, Instant::now())
}

#[test]
fn a_megabyte_of_bells_is_one_bell() {
    let b = batch_of(&vec![0x07; 1024 * 1024]);
    assert_eq!(
        (b.events().len(), b.events().first()),
        (1, Some(&TermEvent::Bell)),
        "events"
    );
    assert_eq!(b.dropped(), 1024 * 1024 - 1);
}

#[test]
fn only_the_latest_title_and_cwd_survive() {
    let b = batch_of(
        b"\x1b]2;one\x07\x1b]7;file:///a\x07\x1b]133;A\x07\x1b]2;two\x07\
          \x1b]7;file:///b\x07\x07\x1b]2;three\x07",
    );
    assert_eq!(
        b.events(),
        [
            mark(MarkKind::PromptStart, None),
            cwd_of("", "/b"),
            TermEvent::Bell,
            TermEvent::Title("three".into()),
        ]
    );
    assert_eq!(b.dropped(), 3);
    // A title followed by a reset leaves only the reset, and the other way round.
    let reset = batch_of(b"\x1b]2;x\x07\x1b]2;\x07");
    assert_eq!(reset.events(), [TermEvent::ResetTitle]);
    let title = batch_of(b"\x1b]2;\x07\x1b]2;y\x07");
    assert_eq!(title.events(), [TermEvent::Title("y".into())]);
}

fn report(n: u8) -> TermEvent {
    TermEvent::ProgramStatus(jetty_core::StatusReport {
        state: jetty_core::ReportState::Working,
        id: Some(format!("r{n}")),
        app: None,
        title: None,
        msg: None,
    })
}

fn osc9(body: &str) -> TermEvent {
    TermEvent::Notification(
        jetty_core::TerminalNotification::new(
            jetty_core::NotifySource::Osc9,
            None,
            body,
            None,
            None,
        )
        .expect("a plain body makes a notification"),
    )
}

#[test]
fn marks_reports_and_notifications_keep_the_newest() {
    let mut input = String::new();
    let mut all = Vec::new();
    for i in 0..100u8 {
        write!(
            input,
            "\x1b]133;D;{i}\x07\x1b]7501;state=working:id=r{i}\x07"
        )
        .expect("a String takes any text");
        all.push(mark(
            MarkKind::CommandEnd {
                exit: Some(i32::from(i)),
            },
            None,
        ));
        all.push(report(i));
        if i < 30 {
            write!(input, "\x1b]9;n{i}\x07").expect("a String takes any text");
            all.push(osc9(&format!("n{i}")));
        }
    }
    let b = batch_of(input.as_bytes());
    // The newest of each kind, in the byte order of what caused them.
    let mut marks = 0;
    let mut reports = 0;
    let mut notes = 0;
    let mut want: Vec<TermEvent> = all
        .into_iter()
        .rev()
        .filter(|e| {
            let (seen, cap) = match e {
                TermEvent::Shell(_) => (&mut marks, MAX_BATCH_SHELL_MARKS),
                TermEvent::ProgramStatus(_) => (&mut reports, MAX_BATCH_STATUS_REPORTS),
                _ => (&mut notes, MAX_BATCH_NOTIFICATIONS),
            };
            *seen += 1;
            *seen <= cap
        })
        .collect();
    want.reverse();
    assert_eq!(
        (
            MAX_BATCH_SHELL_MARKS,
            MAX_BATCH_STATUS_REPORTS,
            MAX_BATCH_NOTIFICATIONS
        ),
        (64, 64, 16)
    );
    assert_eq!(b.events().len(), 64 + 64 + 16);
    assert_eq!(b.events(), want);
    assert_eq!(b.dropped(), 36 + 36 + 14);
}

#[test]
fn command_lines_at_the_cap_in_every_mark_keep_the_newest_marks() {
    let line = |i: usize| format!("{i:04}{}", "A".repeat(MAX_COMMAND_LEN - 4));
    let mut input = String::new();
    for i in 0..70 {
        write!(input, "\x1b]633;E;{};n\x07", line(i)).expect("a String takes any text");
    }
    let b = batch_of(input.as_bytes());
    let want: Vec<TermEvent> = (6..70)
        .map(|i| mark(MarkKind::CommandLine(line(i)), Some("n")))
        .collect();
    assert_eq!(b.events(), want);
}

const DA1: &[u8] = b"\x1b[?62;22c";

#[test]
fn replies_stop_at_the_budget_and_are_never_cut() {
    assert_eq!(MAX_BATCH_REPLY_BYTES, 16 * 1024);
    // 2000 answers of 9 bytes: 1820 fit (16380 bytes), the rest are dropped whole.
    let b = batch_of(&b"\x1b[c".repeat(2000));
    assert_eq!(b.replies().len(), 1820 * DA1.len());
    assert_eq!(b.replies(), DA1.repeat(1820));
    assert_eq!(b.dropped(), 180);

    // Exactly the budget is kept.
    let exact = [b"\x1b[c".repeat(1816), b"\x1b[5n".repeat(10)].concat();
    let b = batch_of(&exact);
    assert_eq!(b.replies().len(), MAX_BATCH_REPLY_BYTES);
    assert_eq!(b.dropped(), 0);

    // An answer that would cross the budget by one byte is dropped, and so is every later
    // one, even one that would still fit.
    let full = [b"\x1b[c".repeat(1816), b"\x1b[5n".repeat(8)].concat();
    assert_eq!(1816 * 9 + 8 * 4 + DA1.len(), MAX_BATCH_REPLY_BYTES + 1);
    let b = batch_of(&[full.as_slice(), b"\x1b[c\x1b[5n"].concat());
    assert_eq!(b.replies().len(), MAX_BATCH_REPLY_BYTES - DA1.len() + 1);
    assert!(b.replies().ends_with(b"\x1b[0n"));
    assert_eq!(b.dropped(), 2);
}

#[test]
fn the_status_query_answer_counts_as_a_reply() {
    use crate::program_status::CAPABILITY_REPLY;

    // 1820 answers leave 4 bytes, too few for the status answer.
    let b = batch_of(&[b"\x1b[c".repeat(1820).as_slice(), b"\x1b]7501;?\x07"].concat());
    assert!(CAPABILITY_REPLY.len() > MAX_BATCH_REPLY_BYTES - 1820 * DA1.len());
    assert_eq!(b.replies(), DA1.repeat(1820));
    assert_eq!(b.dropped(), 1);
}

#[test]
fn clearing_the_batch_restores_the_budgets() {
    let mut t = term();
    let mut b = EventBatch::new();
    let flood = [
        b"\x07\x07".as_slice(),
        &b"\x1b]133;A\x07".repeat(40),
        &b"\x1b[c".repeat(1000),
    ]
    .concat();
    // The bounds hold across every feed into one batch.
    for _ in 0..2 {
        t.feed(&flood, Instant::now(), &mut b);
    }
    assert_eq!(b.events().len(), 1 + MAX_BATCH_SHELL_MARKS);
    assert_eq!(b.replies().len(), 1820 * DA1.len());
    assert!(b.dropped() > 0);

    b.clear();
    assert_eq!(
        (b.events(), b.replies(), b.dropped()),
        (&[][..], &[][..], 0)
    );
    t.feed(&flood, Instant::now(), &mut b);
    assert_eq!(b.events().len(), 1 + 40);
    assert_eq!(b.replies(), DA1.repeat(1000));
    assert_eq!(b.dropped(), 1);
}
