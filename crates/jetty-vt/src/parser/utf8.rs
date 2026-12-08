//! Incremental UTF-8 decoding that substitutes U+FFFD per maximal subpart.

/// What one byte did to the decoder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Utf8Step {
    /// A complete character.
    Char(char),
    /// The byte was accepted; more are needed.
    Pending,
    /// The byte is invalid on its own: emit U+FFFD.
    Invalid,
    /// The byte ended a partial sequence: emit U+FFFD, then push the same byte again.
    InvalidRetry,
}

/// Decodes a byte stream one byte at a time, as in Unicode Core Specification §3.9
/// ("U+FFFD Substitution of Maximal Subparts").
#[derive(Clone, Copy, Debug)]
pub(crate) struct Utf8 {
    code_point: u32,
    /// Continuation bytes still needed; zero when idle.
    needed: u8,
    /// Inclusive range the next continuation byte must fall in.
    next: (u8, u8),
}

const CONTINUATION: (u8, u8) = (0x80, 0xBF);

impl Utf8 {
    #[must_use]
    pub(crate) const fn new() -> Self {
        Self {
            code_point: 0,
            needed: 0,
            next: CONTINUATION,
        }
    }

    /// Whether a sequence has started and is not complete.
    #[must_use]
    pub(crate) const fn is_pending(self) -> bool {
        self.needed > 0
    }

    /// Drops a partial sequence; returns whether there was one (the caller emits one U+FFFD).
    pub(crate) const fn reset(&mut self) -> bool {
        let was = self.is_pending();
        *self = Self::new();
        was
    }

    /// Feeds one byte.
    pub(crate) fn push(&mut self, byte: u8) -> Utf8Step {
        if self.needed == 0 {
            return self.start(byte);
        }
        if byte < self.next.0 || byte > self.next.1 {
            *self = Self::new();
            return Utf8Step::InvalidRetry;
        }
        self.code_point = (self.code_point << 6) | u32::from(byte & 0x3F);
        self.needed -= 1;
        self.next = CONTINUATION;
        if self.needed > 0 {
            return Utf8Step::Pending;
        }
        let c = char::from_u32(self.code_point).unwrap_or(char::REPLACEMENT_CHARACTER);
        self.code_point = 0;
        Utf8Step::Char(c)
    }

    fn start(&mut self, lead: u8) -> Utf8Step {
        let (needed, mask, next) = match lead {
            0x00..=0x7F => return Utf8Step::Char(char::from(lead)),
            0xC2..=0xDF => (1, 0x1F, CONTINUATION),
            0xE0 => (2, 0x0F, (0xA0, 0xBF)),
            0xE1..=0xEC | 0xEE | 0xEF => (2, 0x0F, CONTINUATION),
            0xED => (2, 0x0F, (0x80, 0x9F)),
            0xF0 => (3, 0x07, (0x90, 0xBF)),
            0xF1..=0xF3 => (3, 0x07, CONTINUATION),
            0xF4 => (3, 0x07, (0x80, 0x8F)),
            _ => return Utf8Step::Invalid,
        };
        self.code_point = u32::from(lead & mask);
        self.needed = needed;
        self.next = next;
        Utf8Step::Pending
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decode(bytes: &[u8]) -> String {
        let mut decoder = Utf8::new();
        let mut out = String::new();
        for &byte in bytes {
            let mut step = decoder.push(byte);
            if step == Utf8Step::InvalidRetry {
                out.push(char::REPLACEMENT_CHARACTER);
                step = decoder.push(byte);
            }
            match step {
                Utf8Step::Char(c) => out.push(c),
                Utf8Step::Invalid | Utf8Step::InvalidRetry => out.push(char::REPLACEMENT_CHARACTER),
                Utf8Step::Pending => {}
            }
        }
        out
    }

    fn replacements(n: usize) -> String {
        "\u{FFFD}".repeat(n)
    }

    #[test]
    fn decodes_valid_sequences() {
        assert_eq!(decode("aé中😀".as_bytes()), "aé中😀");
    }

    #[test]
    fn maximal_subparts_unicode_table_3_8() {
        assert_eq!(
            decode(b"\x61\xF1\x80\x80\xE1\x80\xC2\x62\x80\x63\x80\xBF\x64"),
            "a\u{FFFD}\u{FFFD}\u{FFFD}b\u{FFFD}c\u{FFFD}\u{FFFD}d"
        );
    }

    #[test]
    fn surrogates_overlongs_and_out_of_range_are_invalid() {
        assert_eq!(decode(b"\xED\xA0\x80"), replacements(3));
        assert_eq!(decode(b"\xC0\x80"), replacements(2));
        assert_eq!(decode(b"\xE0\x80\x80"), replacements(3));
        assert_eq!(decode(b"\xF4\x90\x80\x80"), replacements(4));
        assert_eq!(decode(b"\xF5"), replacements(1));
    }

    #[test]
    fn a_split_sequence_waits() {
        let mut decoder = Utf8::new();
        assert_eq!(decoder.push(0xE4), Utf8Step::Pending);
        assert_eq!(decoder.push(0xB8), Utf8Step::Pending);
        assert!(decoder.is_pending());
        assert_eq!(decoder.push(0xAD), Utf8Step::Char('中'));
        assert!(!decoder.is_pending());
    }

    #[test]
    fn reset_reports_a_dropped_partial() {
        let mut decoder = Utf8::new();
        decoder.push(0xE4);
        assert!(decoder.reset());
        assert!(!decoder.reset());
        assert_eq!(decoder.push(b'a'), Utf8Step::Char('a'));
    }
}
