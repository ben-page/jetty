//! Random tokens from the OS random number generator.

use std::fmt::Write as _;

use rustix::io::Errno;
use rustix::rand::{GetRandomFlags, getrandom};

use crate::PlatformError;

/// Bytes of randomness in a nonce.
const NONCE_BYTES: usize = 16;

/// A fresh shell-integration nonce: 16 bytes from the OS random number
/// generator (`getrandom(2)`), as 32 lowercase hex characters.
///
/// # Errors
/// [`PlatformError::Random`] if the OS cannot supply random bytes.
pub fn random_nonce() -> Result<String, PlatformError> {
    let mut buf = [0u8; NONCE_BYTES];
    let mut filled = 0;
    while filled < buf.len() {
        match getrandom(&mut buf[filled..], GetRandomFlags::empty()) {
            Ok(n) => filled += n,
            Err(Errno::INTR) => {}
            Err(e) => return Err(PlatformError::Random(e.into())),
        }
    }
    Ok(buf
        .iter()
        .fold(String::with_capacity(2 * NONCE_BYTES), |mut s, b| {
            // Writing to a String cannot fail.
            let _ = write!(s, "{b:02x}");
            s
        }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn is_nonce(s: &str) -> bool {
        s.len() == 32 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    }

    #[test]
    fn random_nonce_is_32_hex_and_varies() {
        let a = random_nonce().unwrap();
        let b = random_nonce().unwrap();
        assert!(is_nonce(&a), "{a:?}");
        assert!(is_nonce(&b), "{b:?}");
        assert_ne!(a, b);
    }
}
