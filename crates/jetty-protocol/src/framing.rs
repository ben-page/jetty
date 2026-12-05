//! Length-prefixed postcard framing: a 4-byte little-endian body length, then the body.
//!
//! Errors are reported as [`io::Error`]: `InvalidData` for oversized frames and undecodable
//! bodies (the postcard error is kept as the source), `UnexpectedEof` for a stream that ends
//! inside a frame.

use crate::caps::MAX_FRAME;
use serde::{Serialize, de::DeserializeOwned};
use std::io::{self, Read, Write};

const HEADER: usize = 4;
/// Initial read buffer size.
const INITIAL_CAP: usize = 64 * 1024;
/// Buffers larger than this are shrunk back once drained.
const SHRINK_ABOVE: usize = 1024 * 1024;

fn invalid(msg: impl Into<Box<dyn std::error::Error + Send + Sync>>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg)
}

/// Writes one frame (length prefix + postcard body) with a single `write_all`, then flushes.
///
/// # Errors
/// `InvalidData` if the message cannot be encoded or its body exceeds `MAX_FRAME`; otherwise
/// any error from the writer.
pub fn write_msg<W: Write, T: Serialize>(w: &mut W, msg: &T) -> io::Result<()> {
    let mut frame = postcard::to_extend(msg, vec![0u8; HEADER]).map_err(invalid)?;
    let body = frame.len() - HEADER;
    if body > MAX_FRAME {
        return Err(invalid(format!("frame of {body} bytes exceeds limit")));
    }
    // `body <= MAX_FRAME` (64 MiB), so it always fits in a u32.
    let len = u32::try_from(body).map_err(|_| invalid("frame too large"))?;
    frame[..HEADER].copy_from_slice(&len.to_le_bytes());
    w.write_all(&frame)?;
    w.flush()
}

/// Reassembles frames from a byte stream that may split or merge them arbitrarily.
///
/// The internal buffer is reused across frames and grows only to the largest frame seen.
#[derive(Debug)]
pub struct FrameReader<R> {
    inner: R,
    buf: Vec<u8>,
    /// Start of unconsumed bytes in `buf`.
    pos: usize,
    /// End of valid bytes in `buf`.
    filled: usize,
}

impl<R: Read> FrameReader<R> {
    /// Wraps `inner`.
    pub fn new(inner: R) -> Self {
        Self {
            inner,
            buf: vec![0; INITIAL_CAP],
            pos: 0,
            filled: 0,
        }
    }

    /// The underlying reader.
    pub fn get_ref(&self) -> &R {
        &self.inner
    }

    /// Reads the next message. `Ok(None)` on clean EOF at a frame boundary.
    ///
    /// # Errors
    /// `UnexpectedEof` on EOF mid-frame; `InvalidData` if the length prefix exceeds
    /// `MAX_FRAME` (checked before any allocation) or the body does not decode as `T`;
    /// otherwise any error from the reader.
    pub fn read_msg<T: DeserializeOwned>(&mut self) -> io::Result<Option<T>> {
        if !self.fill(HEADER)? {
            return Ok(None);
        }
        let h = &self.buf[self.pos..self.pos + HEADER];
        let len = u32::from_le_bytes([h[0], h[1], h[2], h[3]]) as usize;
        if len > MAX_FRAME {
            return Err(invalid(format!("frame of {len} bytes exceeds limit")));
        }
        if !self.fill(HEADER + len)? {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        let body = &self.buf[self.pos + HEADER..self.pos + HEADER + len];
        let msg = match postcard::take_from_bytes::<T>(body) {
            Ok((msg, [])) => Ok(msg),
            Ok(_) => Err(invalid("trailing bytes after message")),
            Err(e) => Err(invalid(e)),
        };
        self.pos += HEADER + len;
        if self.pos == self.filled {
            self.pos = 0;
            self.filled = 0;
            if self.buf.len() > SHRINK_ABOVE {
                self.buf = vec![0; INITIAL_CAP];
            }
        }
        msg.map(Some)
    }

    /// Reads until at least `n` unconsumed bytes are buffered. Returns `false` on EOF with
    /// nothing buffered; `UnexpectedEof` on EOF with a partial frame.
    fn fill(&mut self, n: usize) -> io::Result<bool> {
        while self.filled - self.pos < n {
            if self.pos + n > self.buf.len() {
                self.buf.copy_within(self.pos..self.filled, 0);
                self.filled -= self.pos;
                self.pos = 0;
                if n > self.buf.len() {
                    self.buf.resize(n, 0);
                }
            }
            match self.inner.read(&mut self.buf[self.filled..]) {
                Ok(0) if self.filled == self.pos => return Ok(false),
                Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
                Ok(k) => self.filled += k,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::messages::ClientMsg;

    /// Returns at most `chunk` bytes per read.
    struct Chunked {
        data: Vec<u8>,
        at: usize,
        chunk: usize,
    }

    impl Read for Chunked {
        fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
            let k = self.chunk.min(out.len()).min(self.data.len() - self.at);
            out[..k].copy_from_slice(&self.data[self.at..self.at + k]);
            self.at += k;
            Ok(k)
        }
    }

    fn reader(data: Vec<u8>, chunk: usize) -> FrameReader<Chunked> {
        FrameReader::new(Chunked { data, at: 0, chunk })
    }

    fn input(n: u8) -> ClientMsg {
        ClientMsg::Input {
            term: crate::TerminalId(7),
            bytes: vec![n; 300],
        }
    }

    fn framed(msgs: &[ClientMsg]) -> Vec<u8> {
        let mut out = Vec::new();
        for m in msgs {
            write_msg(&mut out, m).unwrap();
        }
        out
    }

    #[test]
    fn reads_frames_split_across_reads() {
        let mut r = reader(framed(&[input(1), input(2)]), 1);
        assert_eq!(r.read_msg::<ClientMsg>().unwrap(), Some(input(1)));
        assert_eq!(r.read_msg::<ClientMsg>().unwrap(), Some(input(2)));
        assert_eq!(r.read_msg::<ClientMsg>().unwrap(), None);
    }

    #[test]
    fn two_frames_in_one_read_both_returned() {
        let mut r = reader(framed(&[input(1), input(2)]), usize::MAX);
        assert_eq!(r.read_msg::<ClientMsg>().unwrap(), Some(input(1)));
        assert_eq!(r.read_msg::<ClientMsg>().unwrap(), Some(input(2)));
        assert_eq!(r.read_msg::<ClientMsg>().unwrap(), None);
    }

    #[test]
    fn eof_mid_frame_is_error() {
        let mut data = framed(&[input(1)]);
        data.truncate(data.len() - 1);
        let err = reader(data, 16).read_msg::<ClientMsg>().unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::UnexpectedEof);
        // Also mid-header.
        let err = reader(vec![1, 0], 16).read_msg::<ClientMsg>().unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::UnexpectedEof);
    }

    #[test]
    fn oversized_length_rejected() {
        let len = u32::try_from(MAX_FRAME + 1).unwrap();
        let mut r = reader(len.to_le_bytes().to_vec(), 16);
        let err = r.read_msg::<ClientMsg>().unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
        assert!(
            r.buf.len() <= INITIAL_CAP,
            "must not allocate for the claimed size"
        );
    }

    #[test]
    fn frame_larger_than_initial_buffer_roundtrips() {
        let big = ClientMsg::Input {
            term: crate::TerminalId(1),
            bytes: vec![9; 3 * INITIAL_CAP],
        };
        let mut r = reader(framed(&[big.clone(), input(1)]), 1000);
        assert_eq!(r.read_msg::<ClientMsg>().unwrap(), Some(big));
        assert_eq!(r.read_msg::<ClientMsg>().unwrap(), Some(input(1)));
    }

    #[test]
    fn undecodable_body_is_invalid_data() {
        let mut data = 1u32.to_le_bytes().to_vec();
        data.push(0xff);
        let err = reader(data, 16).read_msg::<ClientMsg>().unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    }

    #[test]
    fn write_rejects_oversized_body() {
        let big = ClientMsg::Paste {
            term: crate::TerminalId(1),
            text: "x".repeat(MAX_FRAME + 1),
        };
        let err = write_msg(&mut Vec::new(), &big).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    }
}
