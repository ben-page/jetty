//! Opening a connection: connecting to an address, SASL EXTERNAL, `Hello`, and reading frames off the stream.

use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;

use super::{bus_method, reply_result};
use crate::message::frame_length;
use crate::{BusAddress, DbusError, MAX_MESSAGE, Message, SaslClient, SaslStep, Value};

/// The specification's largest message (128 MiB). A frame over [`MAX_MESSAGE`] but within this is read and
/// discarded; a larger one is a broken stream.
const MAX_FRAME: u64 = 1 << 27;
/// The longest SASL line, `\r\n` included (matches `auth.rs`).
const MAX_LINE: u64 = 512;
/// How many unrelated frames may precede the `Hello` reply.
const MAX_FRAMES_BEFORE_HELLO: usize = 64;

pub(super) fn connect(address: &BusAddress) -> io::Result<UnixStream> {
    match address {
        BusAddress::UnixPath(path) => UnixStream::connect(path),
        BusAddress::UnixAbstract(name) => connect_abstract(name),
    }
}

#[cfg(any(target_os = "linux", target_os = "android"))]
fn connect_abstract(name: &[u8]) -> io::Result<UnixStream> {
    use std::os::linux::net::SocketAddrExt;
    let address = std::os::unix::net::SocketAddr::from_abstract_name(name)?;
    UnixStream::connect_addr(&address)
}

#[cfg(not(any(target_os = "linux", target_os = "android")))]
fn connect_abstract(_name: &[u8]) -> io::Result<UnixStream> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "abstract unix sockets exist only on Linux",
    ))
}

/// A read timeout during the handshake is the bus being silent.
pub(super) fn handshake_error(e: DbusError) -> DbusError {
    match e {
        DbusError::Io(io)
            if matches!(
                io.kind(),
                io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
            ) =>
        {
            DbusError::Timeout("the bus handshake".to_owned())
        }
        other => other,
    }
}

/// SASL EXTERNAL as `uid`.
pub(super) fn authenticate(
    reader: &mut BufReader<UnixStream>,
    writer: &mut UnixStream,
    uid: u32,
) -> Result<(), DbusError> {
    let mut sasl = SaslClient::new(uid);
    writer.write_all(&sasl.start())?;
    let mut line = Vec::new();
    loop {
        line.clear();
        // One more byte than the longest line, so an over-long one is refused by `feed` rather than cut.
        let n = reader
            .by_ref()
            .take(MAX_LINE + 1)
            .read_until(b'\n', &mut line)?;
        if n == 0 {
            return Err(DbusError::Disconnected);
        }
        match sasl.feed(&line)? {
            SaslStep::Send(bytes) => writer.write_all(&bytes)?,
            SaslStep::Done(bytes) => {
                writer.write_all(&bytes)?;
                return Ok(());
            }
        }
    }
}

/// Says `Hello` (serial 1) and returns the unique name from its reply. Anything else before the reply is
/// skipped; what follows it stays buffered in `reader` for the reader thread.
pub(super) fn hello(
    reader: &mut BufReader<UnixStream>,
    writer: &mut UnixStream,
) -> Result<String, DbusError> {
    let mut msg = bus_method("Hello", Vec::new());
    msg.serial = 1;
    writer.write_all(&msg.encode()?)?;
    for _ in 0..MAX_FRAMES_BEFORE_HELLO {
        let Frame::Message(bytes) = read_frame(reader)? else {
            continue;
        };
        let reply = match Message::decode(&bytes) {
            Ok((m, _)) => m,
            Err(e) => {
                tracing::debug!(error = %e, "skipping an undecodable frame before the Hello reply");
                continue;
            }
        };
        if reply.reply_serial != Some(1) {
            continue;
        }
        let reply = reply_result(reply)?;
        return match reply.body.first() {
            Some(Value::Str(name)) if name.starts_with(':') => Ok(name.clone()),
            _ => Err(DbusError::Malformed("a Hello reply without a unique name")),
        };
    }
    Err(DbusError::Malformed("no Hello reply"))
}

/// One frame from the stream.
pub(super) enum Frame {
    /// A whole message's bytes, at most [`MAX_MESSAGE`].
    Message(Vec<u8>),
    /// A frame over [`MAX_MESSAGE`], read and discarded without being stored.
    Skipped(u64),
}

/// Reads one frame. An error means the stream cannot continue: EOF, a socket error, or a prefix that does not
/// start a frame (after which nothing can be trusted to).
pub(super) fn read_frame(reader: &mut impl Read) -> Result<Frame, DbusError> {
    let mut prefix = [0u8; 16];
    match reader.read_exact(&mut prefix) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Err(DbusError::Disconnected),
        Err(e) => return Err(e.into()),
    }
    let total = frame_length(&prefix)?;
    if total > MAX_FRAME {
        return Err(DbusError::TooLarge {
            what: "frame length",
            len: total,
            cap: MAX_FRAME,
        });
    }
    let Ok(total) = usize::try_from(total) else {
        return Err(DbusError::Malformed("a frame length past usize"));
    };
    let rest = total.saturating_sub(prefix.len());
    if total > MAX_MESSAGE {
        let wanted = rest as u64;
        let skipped = io::copy(&mut reader.by_ref().take(wanted), &mut io::sink())?;
        if skipped != wanted {
            return Err(DbusError::Disconnected);
        }
        return Ok(Frame::Skipped(total as u64));
    }
    // `total` is at most MAX_MESSAGE here: the only allocation sized from the peer is capped.
    let mut bytes = vec![0u8; total];
    bytes[..prefix.len()].copy_from_slice(&prefix);
    match reader.read_exact(&mut bytes[prefix.len()..]) {
        Ok(()) => Ok(Frame::Message(bytes)),
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => Err(DbusError::Disconnected),
        Err(e) => Err(e.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_over_the_cap_are_discarded_and_garbage_is_an_error() {
        let mut m = Message::signal("/a", "org.example.I", "M");
        m.serial = 1;
        let small = m.encode().unwrap();
        // A frame claiming MAX_MESSAGE + 8 bytes of body, then the small one.
        let mut big = small.clone();
        let body = u32::try_from(MAX_MESSAGE + 8).unwrap();
        big[4..8].copy_from_slice(&body.to_le_bytes());
        big.resize(small.len() + MAX_MESSAGE + 8, 0);
        let mut stream = big.clone();
        stream.extend(&small);
        let mut reader = stream.as_slice();
        assert!(matches!(read_frame(&mut reader), Ok(Frame::Skipped(n)) if n == big.len() as u64));
        assert!(matches!(read_frame(&mut reader), Ok(Frame::Message(b)) if b == small));
        assert!(matches!(
            read_frame(&mut reader),
            Err(DbusError::Disconnected)
        ));

        // Over the specification's largest message: the stream is broken.
        let mut huge = small.clone();
        huge[4..8].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(matches!(
            read_frame(&mut huge.as_slice()),
            Err(DbusError::TooLarge { .. })
        ));
        let mut garbage = small.clone();
        garbage[0] = b'x';
        assert!(matches!(
            read_frame(&mut garbage.as_slice()),
            Err(DbusError::Malformed(_))
        ));
        // A frame cut short is the stream ending.
        assert!(matches!(
            read_frame(&mut &small[..20]),
            Err(DbusError::Disconnected)
        ));
    }
}
