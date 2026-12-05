//! Spike wire protocol: message types and length-prefixed postcard framing.

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::io::{self, Read, Write};

pub const PROTO_VERSION: u32 = 2;
const MAX_FRAME: usize = 64 * 1024 * 1024;

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Rgb(pub u8, pub u8, pub u8);

pub mod flags {
    pub const BOLD: u16 = 1;
    pub const ITALIC: u16 = 2;
    pub const UNDERLINE: u16 = 4;
    pub const INVERSE: u16 = 8;
    pub const WIDE: u16 = 16;
    pub const WIDE_SPACER: u16 = 32;
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct Cell {
    pub ch: char,
    pub fg: Rgb,
    pub bg: Rgb,
    pub flags: u16,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct Row {
    pub index: u16,
    pub cells: Vec<Cell>,
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Debug)]
pub struct Cursor {
    pub row: u16,
    pub col: u16,
    pub visible: bool,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub enum ServerMsg {
    Snapshot {
        cols: u16,
        rows: u16,
        lines: Vec<Row>,
        cursor: Cursor,
    },
    Update {
        seq: u64,
        cols: u16,
        rows: u16,
        changed: Vec<Row>,
        cursor: Cursor,
        /// Wall-clock microseconds when the server sent it (same-host transit timing only).
        sent_at_us: u64,
    },
    Exited,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub enum ClientMsg {
    Hello { proto: u32 },
    Input(Vec<u8>),
    Resize { cols: u16, rows: u16 },
    Ack { seq: u64 },
}

/// Wall-clock time in microseconds since the Unix epoch (used for same-host transit timing).
pub fn now_us() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_micros() as u64)
}

/// Writes one frame: `u32` little-endian payload length, then postcard bytes.
pub fn write_msg<W: Write, T: Serialize>(w: &mut W, msg: &T) -> io::Result<()> {
    let payload =
        postcard::to_stdvec(msg).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    let len = u32::try_from(payload.len())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "frame too large"))?;
    let mut frame = Vec::with_capacity(4 + payload.len());
    frame.extend_from_slice(&len.to_le_bytes());
    frame.extend_from_slice(&payload);
    w.write_all(&frame)?;
    w.flush()
}

/// Reassembles frames from a byte stream that may split or merge them arbitrarily.
pub struct FrameReader<R> {
    inner: R,
    buf: Vec<u8>,
}

impl<R: Read> FrameReader<R> {
    pub fn new(inner: R) -> Self {
        Self {
            inner,
            buf: Vec::with_capacity(64 * 1024),
        }
    }

    /// The underlying reader.
    pub fn get_ref(&self) -> &R {
        &self.inner
    }

    /// `Ok(None)` on clean EOF at a frame boundary; `Err(UnexpectedEof)` on EOF mid-frame.
    pub fn read_msg<T: DeserializeOwned>(&mut self) -> io::Result<Option<T>> {
        if !self.fill(4)? {
            return Ok(None);
        }
        let len = u32::from_le_bytes([self.buf[0], self.buf[1], self.buf[2], self.buf[3]]) as usize;
        if len > MAX_FRAME {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("frame of {len} bytes exceeds limit"),
            ));
        }
        if !self.fill(4 + len)? {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        let msg = postcard::from_bytes(&self.buf[4..4 + len])
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e));
        self.buf.drain(..4 + len);
        msg.map(Some)
    }

    /// Reads until `buf` holds at least `n` bytes. Returns false on EOF with an empty buffer,
    /// errors with `UnexpectedEof` on EOF with a partial frame.
    fn fill(&mut self, n: usize) -> io::Result<bool> {
        let mut chunk = [0u8; 64 * 1024];
        while self.buf.len() < n {
            let k = match self.inner.read(&mut chunk) {
                Ok(k) => k,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            };
            if k == 0 {
                return if self.buf.is_empty() {
                    Ok(false)
                } else {
                    Err(io::ErrorKind::UnexpectedEof.into())
                };
            }
            self.buf.extend_from_slice(&chunk[..k]);
        }
        Ok(true)
    }
}
