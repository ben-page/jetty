//! Replies the engine writes back (and the queries that get none).

use super::{feed, term, writes};
use crate::{TermEvent, TermState};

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
fn kitty_keyboard_query_gets_no_reply() {
    // `TermState::new` builds a terminal without the kitty keyboard protocol, so `CSI ? u` gets no reply.
    let mut t = term();
    let ev = feed(&mut t, "\x1b[?u");
    assert!(writes(&ev).is_empty(), "{ev:?}");
}

#[test]
fn da1_reply_is_jettys_identity() {
    let mut t = term();
    assert_eq!(
        writes(&feed(&mut t, "\x1b[c")),
        vec![b"\x1b[?62;22c".to_vec()]
    );
    assert_eq!(
        writes(&feed(&mut t, "\x1b[0c")),
        vec![b"\x1b[?62;22c".to_vec()]
    );
}

#[test]
fn allowed_replies_follow_the_reply_policy() {
    // Every reply kind the policy allows, with exact bytes.
    let mut t = term();
    let mut one = |q: &str, want: &[u8]| {
        assert_eq!(writes(&feed(&mut t, q)), vec![want.to_vec()], "{q:?}");
    };
    // Ruled by corpus case da2_reports_kind_version_and_zero.
    one("\x1b[>c", b"\x1b[>1;0;0c");
    one("\x1b[5n", b"\x1b[0n");
    one("ab\r\ncd\x1b[6n", b"\x1b[2;3R");
    one("\x1b[?2004h\x1b[?2004$p", b"\x1b[?2004;1$y");
    one("\x1b[4$p", b"\x1b[4;2$y");
    one("\x1b[18t", b"\x1b[8;5;20t");
}

#[test]
fn xtsmgraphics_gets_no_reply() {
    // Jetty shows no images until #56, so graphics attributes are not reported.
    let mut t = term();
    let ev = feed(&mut t, "\x1b[?1;1;0S");
    assert!(writes(&ev).is_empty(), "{ev:?}");
}

#[test]
fn xtgettcap_gets_no_reply() {
    // Terminal capability queries are not answered.
    let mut t = term();
    let ev = feed(&mut t, "\x1bP+q544e\x1b\\");
    assert!(writes(&ev).is_empty(), "{ev:?}");
}

#[test]
fn cell_pixel_size_query_gets_no_reply() {
    // The engine knows no pixel sizes, so `CSI 16 t` is not answered.
    let mut t = term();
    let ev = feed(&mut t, "\x1b[16t");
    assert!(writes(&ev).is_empty(), "{ev:?}");
}

#[test]
fn kitty_graphics_query_gets_no_reply() {
    // Jetty shows no images until #56, so the kitty graphics query gets no reply.
    let mut t = term();
    let ev = feed(&mut t, "\x1b_Gi=31,s=1,v=1,a=q,t=d,f=24;AAAA\x1b\\");
    assert!(writes(&ev).is_empty(), "{ev:?}");
}

#[test]
fn xtversion_gets_no_reply() {
    // XTVERSION is not answered; Jetty will answer as itself later.
    let mut t = term();
    let ev = feed(&mut t, "\x1b[>q");
    assert!(writes(&ev).is_empty(), "{ev:?}");
    // Control: other queries on the same terminal still get replies.
    assert_eq!(
        writes(&feed(&mut t, "\x1b[6n")),
        vec![b"\x1b[1;1R".to_vec()]
    );
}

#[test]
fn kitty_flags_are_not_tracked_with_the_protocol_off() {
    // The protocol is off for `TermState::new`: a program's push is not tracked, and the
    // flags query is not answered.
    let mut t = term();
    let ev = feed(&mut t, "\x1b[>1u\x1b[?u");
    assert!(writes(&ev).is_empty(), "{ev:?}");
}

#[test]
fn kitty_on_answers_the_flags_query_before_da1() {
    let mut t = TermState::with_kitty_keyboard(20, 5, 1000, true);
    // A fresh terminal's flags are 0; the server end-to-end test sees `?1u` because the child pushed 1 first.
    assert_eq!(
        writes(&feed(&mut t, "\x1b[?u\x1b[c")),
        vec![b"\x1b[?0u".to_vec(), b"\x1b[?62;22c".to_vec()]
    );
}

#[test]
fn kitty_off_answers_only_da1() {
    let da1 = vec![b"\x1b[?62;22c".to_vec()];
    let mut off = TermState::with_kitty_keyboard(20, 5, 1000, false);
    assert_eq!(writes(&feed(&mut off, "\x1b[?u\x1b[c")), da1);
    assert_eq!(writes(&feed(&mut term(), "\x1b[?u\x1b[c")), da1);
}
