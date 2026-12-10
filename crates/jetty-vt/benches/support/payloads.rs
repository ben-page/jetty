//! The parse payloads, about 1 MiB each, shared by `jetty-term`'s `pipeline` bench and `vt-diff`
//! (both include this file by path). They follow the vtebench scripts after the tty's ONLCR
//! (`\n` becomes `\r\n`). Bench ids and bytes are compared across plans: change neither.
//!
//! Each includer uses some of these, so the includer allows `dead_code` on the module.

/// Payload size (about).
pub const PAYLOAD_BYTES: usize = 1 << 20;

/// `y` and a newline, over and over.
pub fn scrolling() -> Vec<u8> {
    let mut out = Vec::new();
    while out.len() < PAYLOAD_BYTES {
        out.extend_from_slice(b"y\r\n");
    }
    out
}

/// Full lines of each letter A to Z in turn.
pub fn scrolling_fullscreen(cols: usize) -> Vec<u8> {
    let mut out = Vec::new();
    while out.len() < PAYLOAD_BYTES {
        for letter in b'A'..=b'Z' {
            out.extend(std::iter::repeat_n(letter, cols));
            out.extend_from_slice(b"\r\n");
        }
    }
    out
}

/// The vtebench `dense_cells` script: per frame, `ESC[H` then every cell with a 256-colour fg and
/// bg plus bold, italic and underline, then the frame's letter (A..Z). No newlines: the cursor
/// wraps. The script's bg formula reaches 355 at its extremes; it is kept verbatim.
#[allow(clippy::cast_possible_truncation)] // `% 26` fits u8
pub fn dense_cells(cols: usize, rows: usize) -> Vec<u8> {
    let mut out = Vec::new();
    let mut offset = 0usize;
    while out.len() < PAYLOAD_BYTES {
        let letter = char::from(b'A' + (offset % 26) as u8);
        out.extend_from_slice(b"\x1b[H");
        for line in 1..=rows {
            for column in 1..=cols {
                let index = line + column + offset;
                let fg = index % 156 + 100;
                let bg = 255 - index % 156 + 100;
                out.extend_from_slice(
                    format!("\x1b[38;5;{fg};48;5;{bg};1;3;4m{letter}").as_bytes(),
                );
            }
        }
        offset += 1;
    }
    out
}

/// Lines of 80 lowercase letters, each line shifted one letter.
#[allow(clippy::cast_possible_truncation)] // `% 26` fits u8
pub fn text() -> Vec<u8> {
    let mut out = Vec::new();
    let mut line = 0usize;
    while out.len() < PAYLOAD_BYTES {
        out.extend((0..80).map(|i| b'a' + ((line + i) % 26) as u8));
        out.extend_from_slice(b"\r\n");
        line += 1;
    }
    out
}

/// Accented, CJK, emoji and math text, one line over and over.
pub fn unicode() -> Vec<u8> {
    let mut out = Vec::new();
    while out.len() < PAYLOAD_BYTES {
        out.extend_from_slice("héllo wörld 中文字符 😀 ∑∫√ ".as_bytes());
        out.extend_from_slice(b"\r\n");
    }
    out
}
