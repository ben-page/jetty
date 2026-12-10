//! OSC 7501 program status and OSC 9/99/777 notifications.

use std::time::Instant;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;

use jetty_core::{
    MAX_NOTIFY_BODY, MAX_NOTIFY_TITLE, NotifySource, Occasion, ReportState, StatusReport,
    TerminalNotification, Urgency,
};

use super::{fed, feed, feed_bytes, screen_text, term, writes};
use crate::TermEvent;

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
        app: Some("claude-code".into()),
        title: Some("fix-auth".into()),
        msg: Some("Allow rm?".into()),
    });
    assert_eq!(feed(&mut t, &osc(&payload)), vec![want.clone()]);
    assert_eq!(feed(&mut t, &format!("\x1b]{payload}\x07")), vec![want]);
}

#[test]
fn kind_and_progress_keys_do_not_change_a_report() {
    let mut t = term();
    let base = format!(
        "7501;state=blocked:app=claude-code:id=a/b:msg={}:title={}",
        b64("Allow rm?"),
        b64("fix-auth")
    );
    let fields = |r: &StatusReport| {
        (
            r.state,
            r.id.clone(),
            r.app.clone(),
            r.title.clone(),
            r.msg.clone(),
        )
    };
    let plain: Vec<_> = statuses(&feed(&mut t, &osc(&base)))
        .iter()
        .map(fields)
        .collect();
    assert_eq!(plain.len(), 1);
    for extra in [
        "kind=permission",
        "progress=40",
        "kind=permission:progress=40",
        "kind=nope",
        "progress=101",
    ] {
        let got: Vec<_> = statuses(&feed(&mut t, &osc(&format!("{base}:{extra}"))))
            .iter()
            .map(fields)
            .collect();
        assert_eq!(got, plain, "{extra}");
    }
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
}

#[test]
fn program_status_measures_every_report_as_if_it_ended_in_st() {
    let mut t = term();
    // `state=done:zzz=` is 15 bytes: 4087 is the longest payload after `7501;`, so 2 (`ESC ]`)
    // + 5 (`7501;`) + 4087 + 2 (`ESC \`) = 4096 bytes, the protocol's cap.
    let longest = format!("7501;state=done:zzz={}", "a".repeat(4072));
    let one_more = format!("7501;state=done:zzz={}", "a".repeat(4073));
    for end in ["\x1b\\", "\x07"] {
        let ev = feed(&mut t, &format!("\x1b]{longest}{end}"));
        assert_eq!(statuses(&ev), vec![report(ReportState::Done)], "{end:?}");
    }
    // Ended by BEL this one is 4096 bytes, within the protocol's cap, but the terminator is not
    // known when the report is parsed, so it is held to the lower limit the protocol permits.
    for end in ["\x1b\\", "\x07"] {
        assert_eq!(
            feed(&mut t, &format!("\x1b]{one_more}{end}")),
            Vec::new(),
            "{end:?}"
        );
    }
}

#[test]
fn program_status_query_gets_reply() {
    let mut t = term();
    assert_eq!(writes(&mut t, &osc("7501;?")), STATUS_REPLY);
    let b = fed(&mut t, b"ab\x1b]7501;?\x07cd", Instant::now());
    assert_eq!((b.events(), b.replies()), (&[][..], STATUS_REPLY));
    // Splitting the parse at the query loses no text.
    assert_eq!(screen_text(&t, 20, 5).lines().next(), Some("abcd"));
}

#[test]
fn program_status_query_reply_precedes_da_reply() {
    let check = |w: &[u8]| {
        let rest = w.strip_prefix(STATUS_REPLY);
        assert!(rest.is_some_and(|r| r.starts_with(b"\x1b[?")), "{w:?}");
    };
    let mut t = term();
    check(&writes(&mut t, "\x1b]7501;?\x1b\\\x1b[c"));

    // Split mid-OSC: the query completes in the second feed.
    let mut t = term();
    let mut w = writes(&mut t, "\x1b]75");
    w.extend(writes(&mut t, "01;?\x1b\\\x1b[c"));
    check(&w);

    // Split inside the terminator.
    let mut t = term();
    let mut w = writes(&mut t, "\x1b]7501;?\x1b");
    w.extend(writes(&mut t, "\\\x1b[c"));
    check(&w);

    // DA first, then the query: replies keep the query order.
    let w = writes(&mut term(), "\x1b[c\x1b]7501;?\x07");
    assert!(
        w.starts_with(b"\x1b[?") && w.ends_with(STATUS_REPLY),
        "{w:?}"
    );
}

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
fn osc99_a_final_chunk_of_an_ignored_type_delivers() {
    let mut t = term();
    feed(&mut t, &osc("99;i=f:d=0:p=title;Title"));
    feed(&mut t, &osc("99;i=f:d=0:p=body;Body"));
    let ev = feed(&mut t, &osc("99;i=f:p=buttons:u=2;OK"));
    let mut want = notification(NotifySource::Osc99, Some("Title"), "Body");
    want.urgency = Some(Urgency::Critical);
    assert_eq!(notifications(&ev), vec![want]);
    // A control chunk neither delivers nor completes.
    feed(&mut t, &osc("99;i=g:d=0;Title"));
    assert_eq!(feed(&mut t, &osc("99;i=g:p=close;")), Vec::new());
    let ev = feed(&mut t, &osc("99;i=g:p=body;B"));
    assert_eq!(
        notifications(&ev),
        vec![notification(NotifySource::Osc99, Some("Title"), "B")]
    );
    // A 1 MiB base64 body on the final chunk is cut to the body cap, not rejected.
    let big = b64(&"z".repeat(700 * 1024));
    let ev = feed(&mut t, &osc(&format!("99;e=1:p=body;{big}")));
    let got = notifications(&ev);
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].body, "z".repeat(jetty_core::MAX_NOTIFY_BODY));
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
