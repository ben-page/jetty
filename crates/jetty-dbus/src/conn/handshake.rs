//! Opening a connection: connecting to an address, SASL EXTERNAL, `Hello`, and reading frames off the stream.

use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;

use super::threads::{Frame, read_frame};
use super::{bus_method, reply_result};
use crate::auth::MAX_LINE;
use crate::{BusAddress, DbusError, Message, SaslClient, SaslStep, Value};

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
            .take(MAX_LINE as u64 + 1)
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
