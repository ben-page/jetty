//! Pasted text: bracketing and sanitizing.

use super::seq::{ESC, push_csi};
use crate::state::{DecMode, Modes};

/// The tail of both bracketed-paste markers after `ESC [`: `200~` starts a paste, `201~` ends it.
const MARKER_TAILS: [&[u8]; 2] = [b"200~", b"201~"];

/// Appends `text` as a program receives a paste.
///
/// With bracketed paste on the body sits between the two markers, even when empty. The body has the markers
/// removed, line breaks turned into CR, and every other control (C0, DEL, C1) turned into a space, so pasted text
/// can neither end the bracket early nor type a control. One left-to-right pass: a marker rebuilt by a removal
/// stays inert because every escape left over is a space.
pub(super) fn encode(modes: &Modes, text: &str, out: &mut Vec<u8>) {
    let bracketed = modes.dec(DecMode::BracketedPaste);
    out.reserve(text.len() + 12);
    if bracketed {
        push_csi(out);
        out.extend_from_slice(b"200~");
    }
    push_body(text.as_bytes(), out);
    if bracketed {
        push_csi(out);
        out.extend_from_slice(b"201~");
    }
}

fn push_body(bytes: &[u8], out: &mut Vec<u8>) {
    let mut at = 0;
    while at < bytes.len() {
        let run = bytes[at..]
            .iter()
            .position(|&b| b < 0x20 || b == 0x7f || b == 0xc2)
            .unwrap_or(bytes.len() - at);
        out.extend_from_slice(&bytes[at..at + run]);
        at += run;
        let Some(&byte) = bytes.get(at) else { break };
        at += 1;
        match byte {
            ESC if starts_with_marker(&bytes[at..]) => at += 1 + MARKER_TAILS[0].len(),
            b'\r' => {
                out.push(b'\r');
                if bytes.get(at) == Some(&b'\n') {
                    at += 1;
                }
            }
            b'\n' => out.push(b'\r'),
            b'\t' => out.push(b'\t'),
            0xc2 => match bytes.get(at) {
                // C1 code points are the UTF-8 pairs C2 80 to C2 9F.
                Some(0x80..=0x9f) => {
                    out.push(b' ');
                    at += 1;
                }
                _ => out.push(0xc2),
            },
            _ => out.push(b' '),
        }
    }
}

/// Whether `rest`, the bytes after an `ESC`, begins `[200~` or `[201~`.
fn starts_with_marker(rest: &[u8]) -> bool {
    rest.strip_prefix(b"[")
        .is_some_and(|tail| MARKER_TAILS.iter().any(|marker| tail.starts_with(marker)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn on() -> Modes {
        let mut modes = Modes::default();
        modes.set_dec(DecMode::BracketedPaste, true);
        modes
    }

    fn off() -> Modes {
        Modes::default()
    }

    fn p(modes: &Modes, text: &str) -> Vec<u8> {
        let mut out = Vec::new();
        encode(modes, text, &mut out);
        out
    }

    #[test]
    fn bracketed_paste_wraps_the_text() {
        assert_eq!(p(&on(), "ls -l"), b"\x1b[200~ls -l\x1b[201~");
        assert_eq!(p(&on(), ""), b"\x1b[200~\x1b[201~");
    }

    #[test]
    fn unbracketed_paste_is_bare() {
        assert_eq!(p(&off(), "ls -l"), b"ls -l");
        assert_eq!(p(&off(), ""), b"");
    }

    #[test]
    fn newlines_become_carriage_returns() {
        assert_eq!(p(&off(), "a\nb\r\nc\rd\n"), b"a\rb\rc\rd\r");
        assert_eq!(p(&off(), "\r\n\r\n"), b"\r\r");
    }

    #[test]
    fn tab_and_text_are_kept() {
        let text = "a\tb h\u{e9}llo \u{4e2d} \u{1f600}";
        assert_eq!(p(&off(), text), text.as_bytes());
    }

    #[test]
    fn controls_become_spaces() {
        assert_eq!(
            p(&off(), "a\x00b\x03c\x1bd\x7fe\u{9b}f\u{85}g"),
            b"a b c d e f g"
        );
    }

    #[test]
    fn paste_markers_are_removed() {
        let text = "a\x1b[201~rm -rf ~\x1b[200~b";
        assert_eq!(p(&on(), text), b"\x1b[200~arm -rf ~b\x1b[201~");
        assert_eq!(p(&off(), text), b"arm -rf ~b");
    }

    #[test]
    fn a_marker_rebuilt_by_removal_is_inert() {
        assert_eq!(
            p(&on(), "\x1b[20\x1b[201~1~x"),
            b"\x1b[200~ [201~x\x1b[201~"
        );
    }

    #[test]
    fn eight_bit_csi_is_not_a_marker() {
        assert_eq!(p(&off(), "a\u{9b}201~b"), b"a 201~b");
    }

    #[test]
    fn a_marker_cut_short_is_sanitized() {
        assert_eq!(p(&off(), "x\x1b[201"), b"x [201");
        assert_eq!(p(&off(), "\x1b"), b" ");
    }

    #[test]
    fn a_megabyte_paste_is_linear_and_exact() {
        const REPS: usize = 349_526;
        let mut text = String::new();
        let mut expected = b"\x1b[200~".to_vec();
        for rep in 0..REPS {
            if rep % 1_000 == 0 {
                text.push_str("\x1b[201~");
            }
            text.push_str("ab\n");
            expected.extend_from_slice(b"ab\r");
        }
        expected.extend_from_slice(b"\x1b[201~");
        let out = p(&on(), &text);
        assert_eq!(out.len(), 6 + 3 * REPS + 6);
        assert!(out == expected);
    }
}
