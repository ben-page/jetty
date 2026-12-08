//! Replies the engine writes back (and the queries that get none).

use super::{feed, term, writes};
use crate::TermEvent;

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
