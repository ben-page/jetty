//! OSC 7 (working directory) and OSC 133/633 (shell marks) sniffing, and title sanitising.
//!
//! `alacritty_terminal` does not surface these, so [`OscScanner`] watches the raw byte stream.
//! It is a tiny state machine that survives sequences split across `feed` calls.

use jetty_core::{MAX_COMMAND_LEN, MarkKind, ShellMark};
use jetty_protocol::MAX_TITLE;
use memchr::memmem::Finder;

/// Longest OSC payload buffered; longer sequences are dropped. A command line escapes to at
/// most four bytes per byte (`\xHH`), plus room for the mark's other fields.
const MAX_OSC_LEN: usize = 4 * MAX_COMMAND_LEN + 1024;

const ESC: u8 = 0x1b;
const BEL: u8 = 0x07;
const CAN: u8 = 0x18;
const SUB: u8 = 0x1a;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    /// Outside any escape sequence.
    Ground,
    /// Saw ESC.
    Esc,
    /// Inside an OSC string, buffering its payload.
    Osc,
    /// Saw ESC inside an OSC string (possible ST).
    OscEsc,
}

/// Something the scanner found in the byte stream.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum OscEvent {
    /// OSC 7 working-directory report.
    Cwd(String),
    /// OSC 133/633 shell mark.
    Shell(ShellMark),
}

/// Extracts OSC 7 working-directory reports and OSC 133/633 shell marks from a byte stream.
#[derive(Debug)]
pub(crate) struct OscScanner {
    state: State,
    buf: Vec<u8>,
    overflow: bool,
    /// Finds `ESC ]`, the only way out of [`State::Ground`] that matters.
    osc_start: Finder<'static>,
}

impl OscScanner {
    pub(crate) fn new() -> Self {
        Self {
            state: State::Ground,
            buf: Vec::new(),
            overflow: false,
            osc_start: Finder::new(&[ESC, b']']),
        }
    }

    /// Scans `bytes`, calling `on_event` with each valid OSC 7 path or shell mark found.
    // Arms are kept separate per state so the transition table reads like the spec.
    #[allow(clippy::match_same_arms)]
    pub(crate) fn scan(&mut self, bytes: &[u8], mut on_event: impl FnMut(OscEvent)) {
        let mut i = 0;
        while i < bytes.len() {
            if self.state == State::Ground {
                // Fast path: text and other escape sequences (SGR, cursor
                // moves) are frequent and irrelevant; skip straight to the
                // next `ESC ]`. A final ESC may begin one in the next feed.
                let Some(off) = self.osc_start.find(&bytes[i..]) else {
                    if bytes.last() == Some(&ESC) {
                        self.state = State::Esc;
                    }
                    return;
                };
                i += off + 2;
                self.state = self.begin_osc();
                continue;
            }
            let b = bytes[i];
            i += 1;
            self.state = match (self.state, b) {
                (State::Ground | State::Esc, ESC) => State::Esc,
                (State::Esc, b']') => self.begin_osc(),
                (State::Ground | State::Esc, _) => State::Ground,
                (State::Osc, BEL) => self.finish(&mut on_event),
                (State::Osc, ESC) => State::OscEsc,
                (State::Osc, CAN | SUB) => State::Ground,
                (State::Osc, _) => {
                    self.push(b);
                    State::Osc
                }
                (State::OscEsc, b'\\') => self.finish(&mut on_event),
                (State::OscEsc, b']') => self.begin_osc(),
                (State::OscEsc, ESC) => State::OscEsc,
                (State::OscEsc, _) => State::Ground,
            };
        }
    }

    fn begin_osc(&mut self) -> State {
        self.buf.clear();
        self.overflow = false;
        State::Osc
    }

    fn push(&mut self, b: u8) {
        if self.buf.len() < MAX_OSC_LEN {
            self.buf.push(b);
        } else {
            self.overflow = true;
        }
    }

    fn finish(&mut self, on_event: &mut impl FnMut(OscEvent)) -> State {
        if !self.overflow {
            if let Some(url) = self.buf.strip_prefix(b"7;") {
                if let Some(path) = parse_file_url(url) {
                    on_event(OscEvent::Cwd(path));
                }
            } else if let Some(rest) = self
                .buf
                .strip_prefix(b"133;")
                .or_else(|| self.buf.strip_prefix(b"633;"))
            {
                parse_shell_mark(rest, on_event);
            }
        }
        self.buf.clear();
        State::Ground
    }
}

/// Parses what follows `133;` or `633;`: a kind letter, then `;`-separated params.
fn parse_shell_mark(rest: &[u8], on_event: &mut impl FnMut(OscEvent)) {
    let mut fields = rest.split(|&b| b == b';');
    let kind = fields.next().unwrap_or_default();
    let mut send =
        |kind, nonce: Option<String>| on_event(OscEvent::Shell(ShellMark { kind, nonce }));
    if kind == b"E" {
        // `E;<escaped>[;<nonce>]`; the escaping hides `;` so the split is safe.
        let Some(text) = fields.next().and_then(unescape_command) else {
            return;
        };
        let nonce = fields.next().and_then(|n| str::from_utf8(n).ok());
        send(MarkKind::CommandLine(text), nonce.map(str::to_owned));
        return;
    }
    let mut exit = None;
    let mut nonce = None;
    let mut cmdline = None;
    for (i, param) in fields.enumerate() {
        if let Some(eq) = param.iter().position(|&b| b == b'=') {
            let (k, v) = (&param[..eq], &param[eq + 1..]);
            match k {
                b"jetty" => nonce = str::from_utf8(v).ok().map(str::to_owned),
                b"cmdline_url" => cmdline = Some(v),
                _ => {}
            }
        } else if i == 0 {
            exit = str::from_utf8(param)
                .ok()
                .and_then(|p| p.parse::<i32>().ok());
        }
    }
    match kind {
        b"A" => send(MarkKind::PromptStart, nonce),
        b"B" => send(MarkKind::PromptEnd, nonce),
        b"C" => {
            if let Some(text) = cmdline.and_then(cmdline_url) {
                send(MarkKind::CommandLine(text), nonce.clone());
            }
            send(MarkKind::CommandStart, nonce);
        }
        b"D" => send(MarkKind::CommandEnd { exit }, nonce),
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

/// Accepts `file://<host>/<percent-encoded absolute path>`; the host is ignored.
fn parse_file_url(url: &[u8]) -> Option<String> {
    let rest = url.strip_prefix(b"file://")?;
    let slash = rest.iter().position(|&b| b == b'/')?;
    let encoded = &rest[slash..];
    let out = percent_decode(encoded)?;
    let path = String::from_utf8(out).ok()?;
    (!path.chars().any(char::is_control)).then_some(path)
}

/// Decodes `%HH` escapes; `None` on a truncated or non-hex escape.
fn percent_decode(encoded: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(encoded.len());
    let mut it = encoded.iter().copied();
    while let Some(b) = it.next() {
        if b == b'%' {
            let hi = hex(it.next()?)?;
            let lo = hex(it.next()?)?;
            out.push(hi << 4 | lo);
        } else {
            out.push(b);
        }
    }
    Some(out)
}

fn hex(b: u8) -> Option<u8> {
    char::from(b)
        .to_digit(16)
        .and_then(|d| u8::try_from(d).ok())
}

/// Strips C0 (including ESC and DEL) and C1 control characters and caps the title at
/// [`MAX_TITLE`] characters.
#[must_use]
pub fn sanitize_title(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_control())
        .take(MAX_TITLE)
        .collect()
}
