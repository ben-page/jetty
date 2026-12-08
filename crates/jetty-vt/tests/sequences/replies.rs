//! Device attributes, status reports and mode reports.

use jetty_vt::{Config, DecMode, ReplyKind, ReplyKinds, Size};

use crate::support::{feed, reply, terminal, terminal_with};

#[test]
fn da1_reply_uses_the_identity() {
    let mut t = terminal(10, 1);
    assert_eq!(
        feed(&mut t, b"\x1b[c\x1b[0c"),
        [reply("\x1b[?62;22c"), reply("\x1b[?62;22c")]
    );

    let mut config = Config::new(Size::new(10, 1));
    config.identity.da1 = vec![62, 4, 22];
    let mut t = terminal_with(config);
    assert_eq!(feed(&mut t, b"\x1b[c"), [reply("\x1b[?62;4;22c")]);
}

#[test]
fn da1_with_a_nonzero_parameter_is_ignored() {
    let mut t = terminal(10, 1);
    assert_eq!(feed(&mut t, b"\x1b[c\x1b[1c"), [reply("\x1b[?62;22c")]);
}

#[test]
fn decid_replies_like_da1() {
    let mut t = terminal(10, 1);
    assert_eq!(feed(&mut t, b"\x1bZ"), [reply("\x1b[?62;22c")]);
}

#[test]
fn da2_reply_uses_the_identity() {
    let mut t = terminal(10, 1);
    assert_eq!(
        feed(&mut t, b"\x1b[>c\x1b[>0c\x1b[>1c"),
        [reply("\x1b[>1;0;0c"), reply("\x1b[>1;0;0c")]
    );

    let mut config = Config::new(Size::new(10, 1));
    config.identity.da2_kind = 41;
    config.identity.da2_version = 377;
    let mut t = terminal_with(config);
    assert_eq!(feed(&mut t, b"\x1b[>c"), [reply("\x1b[>41;377;0c")]);
}

#[test]
fn dsr_reports_status_and_cursor_position() {
    let mut t = terminal(10, 3);
    assert_eq!(feed(&mut t, b"\x1b[5n"), [reply("\x1b[0n")]);
    assert_eq!(feed(&mut t, b"ab\r\ncde\x1b[6n"), [reply("\x1b[2;4R")]);
}

#[test]
fn dsr_cursor_position_with_a_pending_wrap_is_the_last_column() {
    let mut t = terminal(5, 2);
    assert_eq!(feed(&mut t, b"abcde\x1b[6n"), [reply("\x1b[1;5R")]);
}

#[test]
fn dsr_unknown_codes_are_ignored() {
    let mut t = terminal(10, 1);
    assert_eq!(
        feed(&mut t, b"\x1b[0n\x1b[4n\x1b[7n\x1b[5n"),
        [reply("\x1b[0n")]
    );
}

#[test]
fn decrqm_reports_the_default_of_every_v1_dec_mode() {
    let mut t = terminal(10, 1);
    for mode in DecMode::ALL {
        let n = mode.number();
        let value = match mode {
            DecMode::AutoWrap | DecMode::ShowCursor | DecMode::AlternateScroll => 1,
            _ => 2,
        };
        assert_eq!(
            feed(&mut t, format!("\x1b[?{n}$p").as_bytes()),
            [reply(&format!("\x1b[?{n};{value}$y"))],
            "?{n}"
        );
    }
}

#[test]
fn decrqm_reports_set_dec_modes() {
    let mut t = terminal(10, 1);
    feed(&mut t, b"\x1b[?1;2004;2026h\x1b[?1002h\x1b[?1006h");
    for n in [1, 2004, 2026, 1002, 1006] {
        assert_eq!(
            feed(&mut t, format!("\x1b[?{n}$p").as_bytes()),
            [reply(&format!("\x1b[?{n};1$y"))],
            "?{n}"
        );
    }
    for n in [1000, 1003, 9, 1005] {
        assert_eq!(
            feed(&mut t, format!("\x1b[?{n}$p").as_bytes()),
            [reply(&format!("\x1b[?{n};2$y"))],
            "?{n}"
        );
    }
}

#[test]
fn decrqm_reports_ansi_modes() {
    let mut t = terminal(10, 1);
    assert_eq!(
        feed(&mut t, b"\x1b[4h\x1b[4$p\x1b[20$p"),
        [reply("\x1b[4;1$y"), reply("\x1b[20;2$y")]
    );
}

#[test]
fn decrqm_reports_permanent_and_unknown_modes() {
    let mut t = terminal(10, 1);
    for n in [1, 5, 7, 10, 11, 13, 14, 15, 16, 17, 18, 19] {
        assert_eq!(
            feed(&mut t, format!("\x1b[{n}$p").as_bytes()),
            [reply(&format!("\x1b[{n};4$y"))],
            "{n}"
        );
    }
    assert_eq!(feed(&mut t, b"\x1b[?8$p"), [reply("\x1b[?8;4$y")]);
    assert_eq!(feed(&mut t, b"\x1b[2$p"), [reply("\x1b[2;0$y")]);
    assert_eq!(feed(&mut t, b"\x1b[9999$p"), [reply("\x1b[9999;0$y")]);
    assert_eq!(feed(&mut t, b"\x1b[?9999$p"), [reply("\x1b[?9999;0$y")]);
    assert_eq!(feed(&mut t, b"\x1b[?2027$p"), [reply("\x1b[?2027;0$y")]);
    assert_eq!(feed(&mut t, b"\x1b[$p"), [reply("\x1b[0;0$y")]);
}

#[test]
fn replies_respect_the_reply_policy() {
    let query = b"\x1b[c\x1bZ\x1b[>c\x1b[5n\x1b[6n\x1b[4$p\x1b[?1$p";
    let mut config = Config::new(Size::new(10, 1));
    config.replies = ReplyKinds::NONE;
    let mut t = terminal_with(config);
    assert_eq!(feed(&mut t, query), []);

    let mut config = Config::new(Size::new(10, 1));
    config.replies = ReplyKinds::V1_DEFAULT.without(ReplyKind::Status);
    let mut t = terminal_with(config);
    assert_eq!(feed(&mut t, b"\x1b[5n\x1b[6n"), [reply("\x1b[1;1R")]);
}
