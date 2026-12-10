//! The client side of the D-Bus SASL handshake, EXTERNAL mechanism only: a line-based state machine with no I/O.
//!
//! The caller writes [`SaslClient::start`]'s bytes, then feeds each line the bus sends to [`SaslClient::feed`] and
//! writes what each [`SaslStep`] carries. After [`SaslStep::Done`] the stream speaks the binary message protocol.

use crate::DbusError;

/// The longest line accepted from the bus, `\r\n` included.
pub(crate) const MAX_LINE: usize = 512;

/// What to do after feeding a line.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum SaslStep {
    /// Write these bytes and read the next line.
    Send(Vec<u8>),
    /// Authenticated: write these bytes (`BEGIN\r\n`); binary messages follow.
    Done(Vec<u8>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    NotStarted,
    AwaitingOk { data_answered: bool },
    Done,
}

/// The client half of SASL EXTERNAL: authenticates as `uid`, which the bus checks against the socket's credentials.
#[derive(Debug)]
pub struct SaslClient {
    uid: u32,
    state: State,
    guid: Option<String>,
}

impl SaslClient {
    /// A client that will authenticate as `uid`.
    pub fn new(uid: u32) -> Self {
        Self {
            uid,
            state: State::NotStarted,
            guid: None,
        }
    }

    /// The first bytes to write: the credentials NUL byte, then `AUTH EXTERNAL <hex of the decimal uid>\r\n`.
    pub fn start(&mut self) -> Vec<u8> {
        self.state = State::AwaitingOk {
            data_answered: false,
        };
        self.guid = None;
        let mut out = b"\0AUTH EXTERNAL ".to_vec();
        for digit in self.uid.to_string().bytes() {
            out.extend(format!("{digit:02x}").bytes());
        }
        out.extend(b"\r\n");
        out
    }

    /// Feeds one line from the bus (with or without its trailing `\r\n`).
    ///
    /// # Errors
    /// [`DbusError::Auth`] for `REJECTED`, `ERROR`, a line longer than 512 bytes, anything unparseable, or a line
    /// before [`start`](Self::start) or after [`SaslStep::Done`].
    pub fn feed(&mut self, line: &[u8]) -> Result<SaslStep, DbusError> {
        if line.len() > MAX_LINE {
            return Err(DbusError::Auth("a line longer than 512 bytes"));
        }
        let State::AwaitingOk { data_answered } = self.state else {
            return Err(DbusError::Auth("a line when none was expected"));
        };
        let line = line.strip_suffix(b"\r\n").unwrap_or(line);
        if !line.iter().all(|&b| b == b' ' || b.is_ascii_graphic()) {
            return Err(DbusError::Auth("a line that is not printable ASCII"));
        }
        // Printable ASCII is UTF-8, so this cannot fail.
        let text =
            std::str::from_utf8(line).map_err(|_| DbusError::Auth("a line that is not ASCII"))?;
        let (command, argument) = text.split_once(' ').unwrap_or((text, ""));
        match command {
            "OK" => {
                if argument.is_empty() || !argument.bytes().all(|b| b.is_ascii_hexdigit()) {
                    return Err(DbusError::Auth("OK without a hex GUID"));
                }
                self.state = State::Done;
                self.guid = Some(argument.to_owned());
                Ok(SaslStep::Done(b"BEGIN\r\n".to_vec()))
            }
            // EXTERNAL needs no data beyond the initial response: answer one challenge with empty data.
            "DATA" if !data_answered => {
                self.state = State::AwaitingOk {
                    data_answered: true,
                };
                Ok(SaslStep::Send(b"DATA\r\n".to_vec()))
            }
            "REJECTED" => Err(DbusError::Auth("the bus rejected EXTERNAL")),
            "ERROR" => Err(DbusError::Auth("the bus replied ERROR")),
            _ => Err(DbusError::Auth("an unexpected reply")),
        }
    }

    /// The server's GUID from its `OK` line, once authenticated.
    pub fn guid(&self) -> Option<&str> {
        self.guid.as_deref()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn external_handshake() {
        let mut c = SaslClient::new(1000);
        // "1000" is the ASCII bytes 0x31 0x30 0x30 0x30.
        assert_eq!(c.start(), b"\0AUTH EXTERNAL 31303030\r\n");
        assert_eq!(
            c.feed(b"OK 1234abcd\r\n").unwrap(),
            SaslStep::Done(b"BEGIN\r\n".to_vec())
        );
        assert_eq!(c.guid(), Some("1234abcd"));
        assert!(
            matches!(c.feed(b"OK 1234abcd"), Err(DbusError::Auth(_))),
            "nothing after Done"
        );
    }

    #[test]
    fn uid_zero_and_data_challenge() {
        let mut c = SaslClient::new(0);
        assert_eq!(c.start(), b"\0AUTH EXTERNAL 30\r\n");
        assert_eq!(
            c.feed(b"DATA").unwrap(),
            SaslStep::Send(b"DATA\r\n".to_vec())
        );
        assert!(
            matches!(c.feed(b"DATA"), Err(DbusError::Auth(_))),
            "one empty answer only"
        );
    }

    #[test]
    fn rejected_is_an_error() {
        let mut c = SaslClient::new(1000);
        c.start();
        assert!(matches!(
            c.feed(b"REJECTED EXTERNAL DBUS_COOKIE_SHA1\r\n"),
            Err(DbusError::Auth(_))
        ));
        let mut c = SaslClient::new(1000);
        c.start();
        assert!(matches!(
            c.feed(b"ERROR \"no\"\r\n"),
            Err(DbusError::Auth(_))
        ));
    }

    #[test]
    fn garbage_line_is_an_error() {
        for line in [
            &b"HELLO\r\n"[..],
            b"OK\r\n",
            b"OK not-hex\r\n",
            b"OK 12\xff34\r\n",
            b"OK 1234\n\r\n",
            b"",
        ] {
            let mut c = SaslClient::new(1000);
            c.start();
            assert!(matches!(c.feed(line), Err(DbusError::Auth(_))), "{line:?}");
        }
        let mut c = SaslClient::new(1000);
        assert!(
            matches!(c.feed(b"OK 1234abcd\r\n"), Err(DbusError::Auth(_))),
            "a line before start"
        );
    }

    #[test]
    fn overlong_line_is_an_error() {
        let mut c = SaslClient::new(1000);
        c.start();
        let mut line = b"OK ".to_vec();
        line.resize(MAX_LINE + 1, b'a');
        assert!(matches!(c.feed(&line), Err(DbusError::Auth(_))));
    }
}
