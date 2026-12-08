//! The OSC string buffer.

use super::MAX_OSC_BYTES;

/// A buffer whose capacity above this is returned to [`RELEASED_CAPACITY`] after each string.
const RELEASE_ABOVE: usize = 64 * 1024;
const RELEASED_CAPACITY: usize = 4 * 1024;

/// The bytes of one OSC string, capped at [`MAX_OSC_BYTES`]; later bytes are counted out, not stored.
#[derive(Debug, Default)]
pub(super) struct OscBuffer {
    bytes: Vec<u8>,
    truncated: bool,
}

impl OscBuffer {
    pub(super) const fn new() -> Self {
        Self {
            bytes: Vec::new(),
            truncated: false,
        }
    }

    pub(super) fn clear(&mut self) {
        self.bytes.clear();
        self.truncated = false;
    }

    pub(super) fn push(&mut self, byte: u8) {
        if self.bytes.len() < MAX_OSC_BYTES {
            self.bytes.push(byte);
        } else {
            self.truncated = true;
        }
    }

    pub(super) fn data(&self) -> &[u8] {
        &self.bytes
    }

    pub(super) const fn is_truncated(&self) -> bool {
        self.truncated
    }

    /// Empties the buffer after a string ended, giving back memory a huge string grew.
    pub(super) fn finish(&mut self) {
        self.clear();
        if self.bytes.capacity() > RELEASE_ABOVE {
            self.bytes.shrink_to(RELEASED_CAPACITY);
        }
    }

    #[cfg(test)]
    pub(super) fn capacity(&self) -> usize {
        self.bytes.capacity()
    }
}
