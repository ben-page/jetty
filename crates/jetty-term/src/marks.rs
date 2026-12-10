//! OSC 133 and 633 shell marks: the engine's raw mark read as Jetty's [`TermEvent::Shell`]s.

use jetty_core::{MAX_COMMAND_LEN, MarkKind, ShellMark};
use jetty_vt::ShellMark as EngineMark;

use crate::decode::{hex, percent_decode};
use crate::term::TermEvent;

/// The most field bytes one mark may carry; a command line escapes to at most four bytes per
/// byte (`\xHH`), plus room for the mark's other fields. A larger mark is dropped.
const MAX_MARK_BYTES: usize = 4 * MAX_COMMAND_LEN + 1024;

/// Gives `push` the [`TermEvent::Shell`]s `mark` stands for: none for an unknown kind, a
/// malformed `E` or an oversized mark. A `C` with a decodable `cmdline_url` gives the command
/// line first. The protocol is ignored: 633 aliases 133.
pub(crate) fn push_shell_marks(mark: &EngineMark, mut push: impl FnMut(TermEvent)) {
    let size: usize = mark.fields.iter().map(Vec::len).sum();
    if size > MAX_MARK_BYTES {
        return;
    }
    let mut send = |kind, nonce: Option<String>| push(TermEvent::Shell(ShellMark { kind, nonce }));
    if mark.kind == b'E' {
        // `E;<escaped>[;<nonce>]`; the escaping hides `;` so the split is safe.
        let Some(text) = mark.fields.first().and_then(|f| unescape_command(f)) else {
            return;
        };
        let nonce = mark.fields.get(1).and_then(|n| str::from_utf8(n).ok());
        send(MarkKind::CommandLine(text), nonce.map(str::to_owned));
        return;
    }
    let mut exit = None;
    let mut nonce = None;
    let mut cmdline = None;
    for (i, field) in mark.fields.iter().enumerate() {
        if let Some(eq) = field.iter().position(|&b| b == b'=') {
            let (key, value) = (&field[..eq], &field[eq + 1..]);
            match key {
                b"jetty" => nonce = str::from_utf8(value).ok().map(str::to_owned),
                b"cmdline_url" => cmdline = Some(value),
                _ => {}
            }
        } else if i == 0 {
            exit = str::from_utf8(field)
                .ok()
                .and_then(|p| p.parse::<i32>().ok());
        }
    }
    match mark.kind {
        b'A' => send(MarkKind::PromptStart, nonce),
        b'B' => send(MarkKind::PromptEnd, nonce),
        b'C' => {
            if let Some(text) = cmdline.and_then(cmdline_url) {
                send(MarkKind::CommandLine(text), nonce.clone());
            }
            send(MarkKind::CommandStart, nonce);
        }
        b'D' => send(MarkKind::CommandEnd { exit }, nonce),
        _ => {}
    }
}

/// Undoes the `E` escaping: `\\` is a backslash and `\xHH` a byte. Anything else after a
/// backslash, invalid UTF-8, or more than [`MAX_COMMAND_LEN`] bytes yields `None`.
fn unescape_command(escaped: &[u8]) -> Option<String> {
    let mut out = Vec::with_capacity(escaped.len());
    let mut it = escaped.iter().copied();
    while let Some(b) = it.next() {
        if b != b'\\' {
            out.push(b);
            continue;
        }
        match it.next()? {
            b'\\' => out.push(b'\\'),
            b'x' => {
                let hi = hex(it.next()?)?;
                let lo = hex(it.next()?)?;
                out.push(hi << 4 | lo);
            }
            _ => return None,
        }
    }
    (out.len() <= MAX_COMMAND_LEN)
        .then(|| String::from_utf8(out).ok())
        .flatten()
}

/// Decodes kitty's percent-encoded `cmdline_url` value, subject to the same cap.
fn cmdline_url(encoded: &[u8]) -> Option<String> {
    let out = percent_decode(encoded)?;
    (out.len() <= MAX_COMMAND_LEN)
        .then(|| String::from_utf8(out).ok())
        .flatten()
}

#[cfg(test)]
mod tests {
    use jetty_core::{MAX_COMMAND_LEN, MarkKind, ShellMark};
    use jetty_vt::{MarkProtocol, ShellMark as EngineMark};

    use super::{MAX_MARK_BYTES, push_shell_marks};
    use crate::TermEvent;

    fn m(protocol: MarkProtocol, kind: u8, fields: &[&str]) -> EngineMark {
        EngineMark {
            protocol,
            kind,
            fields: fields.iter().map(|f| f.as_bytes().to_vec()).collect(),
        }
    }

    fn marks(mark: &EngineMark) -> Vec<TermEvent> {
        let mut out = Vec::new();
        push_shell_marks(mark, |e| out.push(e));
        out
    }

    fn shell(kind: MarkKind, nonce: Option<&str>) -> TermEvent {
        TermEvent::Shell(ShellMark {
            kind,
            nonce: nonce.map(str::to_owned),
        })
    }

    #[test]
    fn prompt_command_and_end_marks_carry_the_nonce() {
        let p = MarkProtocol::Osc133;
        assert_eq!(
            marks(&m(p, b'A', &["jetty=n"])),
            [shell(MarkKind::PromptStart, Some("n"))]
        );
        assert_eq!(
            marks(&m(p, b'B', &["jetty=n"])),
            [shell(MarkKind::PromptEnd, Some("n"))]
        );
        assert_eq!(
            marks(&m(p, b'C', &["jetty=n"])),
            [shell(MarkKind::CommandStart, Some("n"))]
        );
        assert_eq!(
            marks(&m(p, b'D', &["2", "jetty=n"])),
            [shell(MarkKind::CommandEnd { exit: Some(2) }, Some("n"))]
        );
        assert_eq!(
            marks(&m(p, b'D', &[])),
            [shell(MarkKind::CommandEnd { exit: None }, None)]
        );
    }

    #[test]
    fn cmdline_url_gives_the_untrusted_line_before_the_start() {
        assert_eq!(
            marks(&m(
                MarkProtocol::Osc133,
                b'C',
                &["cmdline_url=git%20status"]
            )),
            [
                shell(MarkKind::CommandLine("git status".into()), None),
                shell(MarkKind::CommandStart, None),
            ]
        );
    }

    #[test]
    fn e_unescapes_and_takes_the_positional_nonce() {
        let p = MarkProtocol::Osc633;
        assert_eq!(
            marks(&m(p, b'E', &["echo a\\x3bb \\\\ c\\x0a", "n"])),
            [shell(
                MarkKind::CommandLine("echo a;b \\ c\n".into()),
                Some("n")
            )]
        );
        assert_eq!(marks(&m(p, b'E', &["bad\\q", "n"])), []);
        let long = "\\x41".repeat(MAX_COMMAND_LEN + 1);
        assert_eq!(marks(&m(p, b'E', &[&long, "n"])), []);
    }

    #[test]
    fn unknown_kinds_and_oversized_marks_push_nothing() {
        let p = MarkProtocol::Osc133;
        assert_eq!(marks(&m(p, b'P', &["k=i"])), []);
        assert_eq!(marks(&m(p, b'L', &[])), []);
        assert_eq!(marks(&m(p, b'Z', &[])), []);
        let big = "x".repeat(MAX_MARK_BYTES + 1);
        assert_eq!(marks(&m(p, b'A', &[&big])), []);
    }

    #[test]
    fn osc633_aliases_osc133() {
        let p = MarkProtocol::Osc633;
        assert_eq!(
            marks(&m(p, b'A', &[])),
            [shell(MarkKind::PromptStart, None)]
        );
        assert_eq!(
            marks(&m(p, b'D', &["0"])),
            [shell(MarkKind::CommandEnd { exit: Some(0) }, None)]
        );
    }
}
