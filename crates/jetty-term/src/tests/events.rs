//! OSC 7, shell marks (133/633), titles and the bell.

use jetty_core::{MAX_COMMAND_LEN, MarkKind, ShellMark};
use jetty_protocol::MAX_TITLE;

use super::{feed, feed_bytes, term};
use crate::{TermEvent, sanitize_title};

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
