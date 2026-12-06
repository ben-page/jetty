//! OSC 7 (working directory) sniffing and title sanitising.
//!
//! `alacritty_terminal` does not surface OSC 7, so [`OscScanner`] watches the raw byte stream.
//! It is a tiny state machine that survives sequences split across `feed` calls.

use jetty_protocol::MAX_TITLE;
use memchr::memmem::Finder;

/// Longest OSC payload buffered; longer sequences are dropped.
const MAX_OSC_LEN: usize = 4096;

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

/// Extracts OSC 7 working-directory reports from a byte stream.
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

    /// Scans `bytes`, calling `on_cwd` with each valid OSC 7 path found.
    // Arms are kept separate per state so the transition table reads like the spec.
    #[allow(clippy::match_same_arms)]
    pub(crate) fn scan(&mut self, bytes: &[u8], mut on_cwd: impl FnMut(String)) {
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
                (State::Osc, BEL) => self.finish(&mut on_cwd),
                (State::Osc, ESC) => State::OscEsc,
                (State::Osc, CAN | SUB) => State::Ground,
                (State::Osc, _) => {
                    self.push(b);
                    State::Osc
                }
                (State::OscEsc, b'\\') => self.finish(&mut on_cwd),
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

    fn finish(&mut self, on_cwd: &mut impl FnMut(String)) -> State {
        if !self.overflow
            && let Some(url) = self.buf.strip_prefix(b"7;")
            && let Some(path) = parse_file_url(url)
        {
            on_cwd(path);
        }
        self.buf.clear();
        State::Ground
    }
}

/// Accepts `file://<host>/<percent-encoded absolute path>`; the host is ignored.
fn parse_file_url(url: &[u8]) -> Option<String> {
    let rest = url.strip_prefix(b"file://")?;
    let slash = rest.iter().position(|&b| b == b'/')?;
    let encoded = &rest[slash..];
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
    let path = String::from_utf8(out).ok()?;
    (!path.chars().any(char::is_control)).then_some(path)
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
