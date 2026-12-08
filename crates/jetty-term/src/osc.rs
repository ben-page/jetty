//! OSC 7 (working directory), OSC 133/633 (shell marks), OSC 7501 (program status), OSC 9, 99
//! and 777 (notifications) sniffing, and title sanitising.
//!
//! `alacritty_terminal` does not surface these, so [`OscScanner`] watches the raw byte stream.
//! It is a tiny state machine that survives sequences split across `feed` calls.

use jetty_core::{MAX_COMMAND_LEN, ShellMark, StatusReport, TerminalNotification};
use jetty_vt::{MarkProtocol, ShellMark as EngineMark};
use memchr::memmem::Finder;

use crate::events::cwd;
use crate::marks::push_shell_marks;
use crate::notify::{Osc99, parse_osc9, parse_osc777};
use crate::program_status::parse_program_status;
use crate::term::TermEvent;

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
    /// OSC 7501 program status report.
    Status(StatusReport),
    /// OSC 7501 capability query; `end` is the offset just past its terminator in the bytes
    /// being scanned.
    StatusQuery {
        /// Offset just past the query's terminator.
        end: usize,
    },
    /// A complete OSC 9, 99 or 777 notification.
    Notification(TerminalNotification),
}

/// Extracts the OSC sequences Jetty acts on (see [`OscEvent`]) from a byte stream.
#[derive(Debug)]
pub(crate) struct OscScanner {
    state: State,
    buf: Vec<u8>,
    overflow: bool,
    /// Finds `ESC ]`, the only way out of [`State::Ground`] that matters.
    osc_start: Finder<'static>,
    /// OSC 99 chunks still being assembled.
    osc99: Osc99,
}

impl OscScanner {
    pub(crate) fn new() -> Self {
        Self {
            state: State::Ground,
            buf: Vec::new(),
            overflow: false,
            osc_start: Finder::new(&[ESC, b']']),
            osc99: Osc99::default(),
        }
    }

    /// Scans `bytes`, calling `on_event` with each event found, in byte order.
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
                (State::Osc, BEL) => self.finish(i, &mut on_event),
                (State::Osc, ESC) => State::OscEsc,
                (State::Osc, CAN | SUB) => State::Ground,
                (State::Osc, _) => {
                    self.push(b);
                    State::Osc
                }
                (State::OscEsc, b'\\') => self.finish(i, &mut on_event),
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

    /// Handles a complete OSC; `end` is the offset just past its terminator.
    fn finish(&mut self, end: usize, on_event: &mut impl FnMut(OscEvent)) -> State {
        if !self.overflow {
            let (number, rest) = match self.buf.iter().position(|&b| b == b';') {
                Some(semi) => (&self.buf[..semi], &self.buf[semi + 1..]),
                None => (&self.buf[..], &[][..]),
            };
            match number {
                b"7" => {
                    if let Some(path) = cwd(rest) {
                        on_event(OscEvent::Cwd(path));
                    }
                }
                b"133" | b"633" => parse_shell_mark(rest, on_event),
                b"7501" if rest == b"?" => on_event(OscEvent::StatusQuery { end }),
                b"7501" => {
                    if let Some(report) = parse_program_status(rest) {
                        on_event(OscEvent::Status(report));
                    }
                }
                b"9" | b"99" | b"777" => {
                    let n = match number {
                        b"9" => parse_osc9(rest),
                        b"99" => rest
                            .iter()
                            .position(|&b| b == b';')
                            .and_then(|sep| self.osc99.feed(&rest[..sep], &rest[sep + 1..])),
                        _ => parse_osc777(rest),
                    };
                    if let Some(n) = n {
                        on_event(OscEvent::Notification(n));
                    }
                }
                _ => {}
            }
        }
        self.buf.clear();
        State::Ground
    }
}

/// Parses what follows `133;` or `633;`: a kind byte, then `;`-separated fields.
fn parse_shell_mark(rest: &[u8], on_event: &mut impl FnMut(OscEvent)) {
    let mut fields = rest.split(|&b| b == b';');
    let &[kind] = fields.next().unwrap_or_default() else {
        return;
    };
    let mark = EngineMark {
        protocol: MarkProtocol::Osc133,
        kind,
        fields: fields.map(<[u8]>::to_vec).collect(),
    };
    let mut marks = Vec::new();
    push_shell_marks(&mark, &mut marks);
    for event in marks {
        if let TermEvent::Shell(mark) = event {
            on_event(OscEvent::Shell(mark));
        }
    }
}
