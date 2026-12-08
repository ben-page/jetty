//! The escape language of case bytes: `\e`, `\r`, `\n`, `\t`, `\\` and `\xNN`; everything else is itself.

use std::fmt::Write as _;

/// Decodes the escapes allowed in `bytes`: `\e`, `\r`, `\n`, `\t`, `\\` and `\xNN`.
///
/// # Errors
///
/// Returns a message for any other escape, a truncated `\x`, or a trailing `\`.
pub fn unescape(s: &str) -> Result<Vec<u8>, String> {
    let mut out = Vec::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            let mut buf = [0u8; 4];
            out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
            continue;
        }
        match chars.next() {
            Some('e') => out.push(0x1b),
            Some('r') => out.push(b'\r'),
            Some('n') => out.push(b'\n'),
            Some('t') => out.push(b'\t'),
            Some('\\') => out.push(b'\\'),
            Some('x') => {
                let hex: String = chars.by_ref().take(2).collect();
                let byte = (hex.len() == 2 && hex.chars().all(|h| h.is_ascii_hexdigit()))
                    .then(|| u8::from_str_radix(&hex, 16).ok())
                    .flatten()
                    .ok_or_else(|| format!("bad \\x escape {hex:?}: expected two hex digits"))?;
                out.push(byte);
            }
            Some(other) => return Err(format!("unknown escape \\{other}")),
            None => return Err("trailing backslash".to_owned()),
        }
    }
    Ok(out)
}

/// Encodes `bytes` in the escape language; the inverse of [`unescape`]. Controls and bytes that are not
/// valid UTF-8 become `\e`, `\r`, `\n`, `\t` or `\xNN`.
#[must_use]
pub fn escape(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len());
    for chunk in bytes.utf8_chunks() {
        for c in chunk.valid().chars() {
            match c {
                '\\' => out.push_str("\\\\"),
                c if c.is_control() => {
                    let mut buf = [0u8; 4];
                    for b in c.encode_utf8(&mut buf).bytes() {
                        push_escaped(&mut out, b);
                    }
                }
                c => out.push(c),
            }
        }
        for &b in chunk.invalid() {
            push_escaped(&mut out, b);
        }
    }
    out
}

fn push_escaped(out: &mut String, byte: u8) {
    match byte {
        0x1b => out.push_str("\\e"),
        b'\r' => out.push_str("\\r"),
        b'\n' => out.push_str("\\n"),
        b'\t' => out.push_str("\\t"),
        other => {
            let _ = write!(out, "\\x{other:02x}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unescape_handles_every_escape() {
        assert_eq!(
            unescape(r"a\e[1J\r\n\t\\\x7f").unwrap(),
            b"a\x1b[1J\r\n\t\\\x7f".to_vec()
        );
    }

    #[test]
    fn unknown_escape_is_an_error() {
        assert!(unescape(r"\q").is_err());
        assert!(unescape(r"\x4").is_err());
        assert!(unescape(r"\x+1").is_err());
        assert!(unescape(r"\x-1").is_err());
    }

    #[test]
    fn escape_round_trips() {
        for byte in 0..=255u8 {
            assert_eq!(unescape(&escape(&[byte])).unwrap(), [byte], "{byte:#04x}");
        }
        let all: Vec<u8> = (0..=255).collect();
        assert_eq!(unescape(&escape(&all)).unwrap(), all);
        assert_eq!(escape("a\\é\x1b".as_bytes()), "a\\\\é\\e");
    }
}
