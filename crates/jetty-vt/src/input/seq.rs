//! Byte writers shared by the input encoders.

/// The escape byte.
pub(super) const ESC: u8 = 0x1b;

/// Appends the control sequence introducer, `ESC [`.
pub(super) fn push_csi(out: &mut Vec<u8>) {
    out.extend_from_slice(&[ESC, b'[']);
}

/// Appends the single shift 3 introducer, `ESC O`.
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "read by Task 2 (mouse reports)")
)]
pub(super) fn push_ss3(out: &mut Vec<u8>) {
    out.extend_from_slice(&[ESC, b'O']);
}

/// Appends `n` in ASCII decimal with no leading zeros.
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "read by Task 2 (mouse reports)")
)]
pub(super) fn push_decimal(out: &mut Vec<u8>, n: u32) {
    let mut digits = [0u8; 10];
    let mut start = digits.len();
    let mut rest = n;
    loop {
        start -= 1;
        digits[start] = b'0' + (rest % 10) as u8;
        rest /= 10;
        if rest == 0 {
            break;
        }
    }
    out.extend_from_slice(&digits[start..]);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decimal(n: u32) -> String {
        let mut out = Vec::new();
        push_decimal(&mut out, n);
        String::from_utf8(out).unwrap()
    }

    #[test]
    fn decimals() {
        assert_eq!(decimal(0), "0");
        assert_eq!(decimal(7), "7");
        assert_eq!(decimal(10), "10");
        assert_eq!(decimal(65_536), "65536");
        assert_eq!(decimal(u32::MAX), "4294967295");
    }

    #[test]
    fn introducers() {
        let mut out = Vec::new();
        push_csi(&mut out);
        assert_eq!(out, b"\x1b[");
        out.clear();
        push_ss3(&mut out);
        assert_eq!(out, b"\x1bO");
    }
}
