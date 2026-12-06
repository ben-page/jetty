//! Encoding of key presses and pastes as the bytes a terminal program expects.

use egui::{Key, Modifiers};
use jetty_protocol::{MAX_PASTE, Modes};

/// Why a paste was refused.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum PasteError {
    /// The text, once framed, is larger than the server accepts.
    #[error("paste of {len} bytes is larger than the {max} byte limit")]
    TooLarge {
        /// Size of the framed paste.
        len: usize,
        /// The limit.
        max: usize,
    },
}

/// Bytes for a key press, in xterm's encoding.
///
/// Covers keys that never produce text (arrows, F-keys, Enter, ...) and
/// Ctrl or Alt chords. A plain printable key returns `None`: its text arrives
/// as an egui `Text` event. Ctrl+Shift+letter also returns `None`: it is
/// shortcut territory, and a terminal cannot tell it from Ctrl+letter.
///
/// Alt prefixes the sequence with ESC, except on keys whose xterm encoding
/// carries the modifier as a parameter (arrows, `Home`/`End`, F-keys, `PageUp`,
/// `PageDown`, `Insert`, `Delete`).
///
/// Alt plus punctuation also returns `None` here: `KeyRouter` prefixes the
/// following `Text` with ESC, so the layout's character is sent.
#[must_use]
pub fn key_to_bytes(key: Key, mods: Modifiers, term: &Modes) -> Option<Vec<u8>> {
    if let Some(seq) = parametrized(key, mods, *term) {
        return Some(seq);
    }
    let base = base_bytes(key, mods)?;
    if mods.alt {
        let mut out = Vec::with_capacity(base.len() + 1);
        out.push(ESC);
        out.extend_from_slice(&base);
        Some(out)
    } else {
        Some(base)
    }
}

const ESC: u8 = 0x1b;

/// The xterm modifier parameter: 1 + shift(1) + alt(2) + ctrl(4).
fn mod_param(mods: Modifiers) -> u8 {
    1 + u8::from(mods.shift) + 2 * u8::from(mods.alt) + 4 * u8::from(mods.ctrl)
}

fn any_mod(mods: Modifiers) -> bool {
    mods.shift || mods.alt || mods.ctrl
}

/// Keys whose sequence carries the modifiers as a parameter.
fn parametrized(key: Key, mods: Modifiers, term: Modes) -> Option<Vec<u8>> {
    /// `ESC [ 1 ; m X` / `ESC [ X` / `ESC O X` final-letter keys.
    fn letter(mods: Modifiers, ss3: bool, final_byte: char) -> Vec<u8> {
        if any_mod(mods) {
            format!("\x1b[1;{}{final_byte}", mod_param(mods)).into_bytes()
        } else if ss3 {
            format!("\x1bO{final_byte}").into_bytes()
        } else {
            format!("\x1b[{final_byte}").into_bytes()
        }
    }
    /// `ESC [ n ; m ~` keys.
    fn tilde(mods: Modifiers, n: u8) -> Vec<u8> {
        if any_mod(mods) {
            format!("\x1b[{n};{}~", mod_param(mods)).into_bytes()
        } else {
            format!("\x1b[{n}~").into_bytes()
        }
    }
    let app = term.app_cursor;
    Some(match key {
        Key::ArrowUp => letter(mods, app, 'A'),
        Key::ArrowDown => letter(mods, app, 'B'),
        Key::ArrowRight => letter(mods, app, 'C'),
        Key::ArrowLeft => letter(mods, app, 'D'),
        Key::Home => letter(mods, app, 'H'),
        Key::End => letter(mods, app, 'F'),
        // F1-F4 always use SS3 when unmodified, regardless of cursor mode.
        Key::F1 => letter(mods, true, 'P'),
        Key::F2 => letter(mods, true, 'Q'),
        Key::F3 => letter(mods, true, 'R'),
        Key::F4 => letter(mods, true, 'S'),
        Key::Insert => tilde(mods, 2),
        Key::Delete => tilde(mods, 3),
        Key::PageUp => tilde(mods, 5),
        Key::PageDown => tilde(mods, 6),
        Key::F5 => tilde(mods, 15),
        Key::F6 => tilde(mods, 17),
        Key::F7 => tilde(mods, 18),
        Key::F8 => tilde(mods, 19),
        Key::F9 => tilde(mods, 20),
        Key::F10 => tilde(mods, 21),
        Key::F11 => tilde(mods, 23),
        Key::F12 => tilde(mods, 24),
        _ => return None,
    })
}

/// Control and printable keys, before any Alt prefix.
fn base_bytes(key: Key, mods: Modifiers) -> Option<Vec<u8>> {
    match key {
        Key::Enter => return Some(b"\r".to_vec()),
        // Ctrl+Backspace is BS, so programs can tell it from Backspace
        // (shells bind it to delete a word).
        Key::Backspace if mods.ctrl => return Some(vec![0x08]),
        Key::Backspace => return Some(vec![0x7f]),
        Key::Escape => return Some(vec![ESC]),
        Key::Tab if mods.ctrl => return None,
        Key::Tab if mods.shift => return Some(b"\x1b[Z".to_vec()),
        Key::Tab => return Some(b"\t".to_vec()),
        _ => {}
    }
    if mods.ctrl {
        return ctrl_byte(key, mods.shift).map(|b| vec![b]);
    }
    // Alt+key: the key's own character; plain and Shift+key come from text events.
    if mods.alt {
        return printable(key, mods.shift).map(|b| vec![b]);
    }
    None
}

/// The control character for Ctrl+`key`, as xterm sends it (none for
/// Ctrl+Shift+letter). Ctrl+2..8 are the VT220 digit aliases: 2 is NUL,
/// 3..7 are ESC to US (0x1b..0x1f), 8 is DEL. Ctrl+- (also US in xterm)
/// is the font-size shortcut and never reaches here.
fn ctrl_byte(key: Key, shift: bool) -> Option<u8> {
    match key {
        Key::Space | Key::Num2 => Some(0x00),
        Key::OpenBracket | Key::Num3 => Some(0x1b),
        Key::Backslash | Key::Num4 => Some(0x1c),
        Key::CloseBracket | Key::Num5 => Some(0x1d),
        Key::Num6 => Some(0x1e),
        Key::Slash | Key::Num7 => Some(0x1f),
        Key::Num8 => Some(0x7f),
        _ if shift => None,
        _ => letter_of(key).map(|c| c - b'a' + 1),
    }
}

/// The lowercase ASCII letter of a letter key.
fn letter_of(key: Key) -> Option<u8> {
    let name = key.name();
    match name.as_bytes() {
        [c] if c.is_ascii_alphabetic() => Some(c.to_ascii_lowercase()),
        _ => None,
    }
}

/// The ASCII character of a letter, digit or space key.
fn printable(key: Key, shift: bool) -> Option<u8> {
    if let Some(c) = letter_of(key) {
        return Some(if shift { c.to_ascii_uppercase() } else { c });
    }
    match key {
        Key::Space => Some(b' '),
        Key::Num0 => Some(b'0'),
        Key::Num1 => Some(b'1'),
        Key::Num2 => Some(b'2'),
        Key::Num3 => Some(b'3'),
        Key::Num4 => Some(b'4'),
        Key::Num5 => Some(b'5'),
        Key::Num6 => Some(b'6'),
        Key::Num7 => Some(b'7'),
        Key::Num8 => Some(b'8'),
        Key::Num9 => Some(b'9'),
        _ => None,
    }
}

const PASTE_START: &[u8] = b"\x1b[200~";
const PASTE_END: &[u8] = b"\x1b[201~";

/// Bytes to send for pasting `text`: line endings become `\r` (what Enter
/// sends), and with bracketed paste on, the text is wrapped in the paste
/// markers after any marker inside it is removed, so pasted text cannot end
/// the bracket early and run as typed commands.
///
/// # Errors
/// [`PasteError::TooLarge`] if the result exceeds `MAX_PASTE` bytes (the limit
/// the server enforces).
pub fn paste_bytes(text: &str, term: &Modes) -> Result<Vec<u8>, PasteError> {
    let mut body = normalize_newlines(text.as_bytes());
    if term.bracketed_paste {
        // Removing one marker can join the pieces around it into another
        // marker, so repeat until neither is left.
        while contains(&body, PASTE_START) || contains(&body, PASTE_END) {
            strip_all(&mut body, PASTE_START);
            strip_all(&mut body, PASTE_END);
        }
    }
    let framed_len = body.len()
        + if term.bracketed_paste {
            PASTE_START.len() + PASTE_END.len()
        } else {
            0
        };
    if framed_len > MAX_PASTE {
        return Err(PasteError::TooLarge {
            len: framed_len,
            max: MAX_PASTE,
        });
    }
    if !term.bracketed_paste {
        return Ok(body);
    }
    let mut out = Vec::with_capacity(framed_len);
    out.extend_from_slice(PASTE_START);
    out.extend_from_slice(&body);
    out.extend_from_slice(PASTE_END);
    Ok(out)
}

/// `\r\n` and `\n` become `\r`; a lone `\r` is kept.
fn normalize_newlines(src: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(src.len());
    let mut i = 0;
    while i < src.len() {
        match src[i] {
            b'\r' if src.get(i + 1) == Some(&b'\n') => {
                out.push(b'\r');
                i += 2;
            }
            b'\n' => {
                out.push(b'\r');
                i += 1;
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    out
}

fn contains(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}

/// Removes every occurrence of `needle` from `buf` in one pass.
fn strip_all(buf: &mut Vec<u8>, needle: &[u8]) {
    let mut out = Vec::with_capacity(buf.len());
    let mut i = 0;
    while i < buf.len() {
        if buf[i..].starts_with(needle) {
            i += needle.len();
        } else {
            out.push(buf[i]);
            i += 1;
        }
    }
    *buf = out;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app_cursor() -> Modes {
        let mut m = Modes::default();
        m.app_cursor = true;
        m
    }

    fn bracketed() -> Modes {
        let mut m = Modes::default();
        m.bracketed_paste = true;
        m
    }

    fn enc(key: Key, mods: Modifiers) -> Option<Vec<u8>> {
        key_to_bytes(key, mods, &Modes::default())
    }

    const CTRL_ALT: Modifiers = Modifiers {
        ctrl: true,
        alt: true,
        command: true,
        ..Modifiers::NONE
    };

    #[test]
    fn arrows_use_csi_by_default() {
        let n = Modifiers::NONE;
        assert_eq!(enc(Key::ArrowUp, n).unwrap(), b"\x1b[A");
        assert_eq!(enc(Key::ArrowDown, n).unwrap(), b"\x1b[B");
        assert_eq!(enc(Key::ArrowRight, n).unwrap(), b"\x1b[C");
        assert_eq!(enc(Key::ArrowLeft, n).unwrap(), b"\x1b[D");
        assert_eq!(enc(Key::Home, n).unwrap(), b"\x1b[H");
        assert_eq!(enc(Key::End, n).unwrap(), b"\x1b[F");
    }

    #[test]
    fn arrows_use_ss3_in_app_cursor_mode() {
        let m = app_cursor();
        let n = Modifiers::NONE;
        assert_eq!(key_to_bytes(Key::ArrowUp, n, &m).unwrap(), b"\x1bOA");
        assert_eq!(key_to_bytes(Key::ArrowLeft, n, &m).unwrap(), b"\x1bOD");
        assert_eq!(key_to_bytes(Key::Home, n, &m).unwrap(), b"\x1bOH");
        assert_eq!(key_to_bytes(Key::End, n, &m).unwrap(), b"\x1bOF");
        // Modified arrows always use CSI.
        assert_eq!(
            key_to_bytes(Key::ArrowUp, Modifiers::CTRL, &m).unwrap(),
            b"\x1b[1;5A"
        );
    }

    #[test]
    fn modified_arrows_carry_the_xterm_modifier_parameter() {
        assert_eq!(
            enc(Key::ArrowRight, Modifiers::SHIFT).unwrap(),
            b"\x1b[1;2C"
        );
        assert_eq!(enc(Key::ArrowRight, Modifiers::ALT).unwrap(), b"\x1b[1;3C");
        assert_eq!(enc(Key::ArrowRight, Modifiers::CTRL).unwrap(), b"\x1b[1;5C");
        assert_eq!(
            enc(Key::ArrowLeft, Modifiers::CTRL | Modifiers::SHIFT).unwrap(),
            b"\x1b[1;6D"
        );
        assert_eq!(enc(Key::End, Modifiers::CTRL).unwrap(), b"\x1b[1;5F");
    }

    #[test]
    fn alt_letter_prefixes_escape() {
        assert_eq!(enc(Key::B, Modifiers::ALT).unwrap(), b"\x1bb");
        assert_eq!(
            enc(Key::F, Modifiers::ALT | Modifiers::SHIFT).unwrap(),
            b"\x1bF"
        );
        assert_eq!(enc(Key::Num3, Modifiers::ALT).unwrap(), b"\x1b3");
        assert_eq!(enc(Key::Backspace, Modifiers::ALT).unwrap(), b"\x1b\x7f");
        assert_eq!(enc(Key::Enter, Modifiers::ALT).unwrap(), b"\x1b\r");
        assert_eq!(enc(CTRL_ALT_KEY, CTRL_ALT).unwrap(), b"\x1b\x03");
    }

    const CTRL_ALT_KEY: Key = Key::C;

    #[test]
    fn ctrl_letters() {
        assert_eq!(enc(Key::A, Modifiers::CTRL).unwrap(), [0x01]);
        assert_eq!(enc(Key::C, Modifiers::CTRL).unwrap(), [0x03]);
        assert_eq!(enc(Key::Z, Modifiers::CTRL).unwrap(), [0x1a]);
        assert_eq!(enc(Key::Space, Modifiers::CTRL).unwrap(), [0x00]);
        assert_eq!(enc(Key::OpenBracket, Modifiers::CTRL).unwrap(), [0x1b]);
        assert_eq!(enc(Key::Backslash, Modifiers::CTRL).unwrap(), [0x1c]);
        assert_eq!(enc(Key::CloseBracket, Modifiers::CTRL).unwrap(), [0x1d]);
    }

    #[test]
    fn ctrl_digits_symbols_and_backspace_follow_xterm() {
        let c = Modifiers::CTRL;
        assert_eq!(enc(Key::Slash, c).unwrap(), [0x1f]);
        assert_eq!(enc(Key::Space, c).unwrap(), [0x00]);
        assert_eq!(enc(Key::Num2, c).unwrap(), [0x00]);
        assert_eq!(enc(Key::Num3, c).unwrap(), [0x1b]);
        assert_eq!(enc(Key::Num4, c).unwrap(), [0x1c]);
        assert_eq!(enc(Key::Num5, c).unwrap(), [0x1d]);
        assert_eq!(enc(Key::Num6, c).unwrap(), [0x1e]);
        assert_eq!(enc(Key::Num7, c).unwrap(), [0x1f]);
        assert_eq!(enc(Key::Num8, c).unwrap(), [0x7f]);
        assert_eq!(enc(Key::Backspace, c).unwrap(), [0x08]);
        assert_eq!(enc(Key::Backspace, Modifiers::NONE).unwrap(), [0x7f]);
        // Ctrl+1 and Ctrl+9 have no control character in xterm.
        assert_eq!(enc(Key::Num1, c), None);
        assert_eq!(enc(Key::Num9, c), None);
    }

    #[test]
    fn ctrl_shift_letter_is_not_encoded() {
        assert_eq!(enc(Key::T, Modifiers::CTRL | Modifiers::SHIFT), None);
        assert_eq!(enc(Key::C, Modifiers::CTRL | Modifiers::SHIFT), None);
    }

    #[test]
    fn plain_printable_keys_come_from_text_events() {
        assert_eq!(enc(Key::A, Modifiers::NONE), None);
        assert_eq!(enc(Key::A, Modifiers::SHIFT), None);
        assert_eq!(enc(Key::Num5, Modifiers::NONE), None);
        assert_eq!(enc(Key::Space, Modifiers::NONE), None);
        assert_eq!(enc(Key::Minus, Modifiers::NONE), None);
    }

    #[test]
    fn f_keys() {
        let n = Modifiers::NONE;
        assert_eq!(enc(Key::F1, n).unwrap(), b"\x1bOP");
        assert_eq!(enc(Key::F2, n).unwrap(), b"\x1bOQ");
        assert_eq!(enc(Key::F3, n).unwrap(), b"\x1bOR");
        assert_eq!(enc(Key::F4, n).unwrap(), b"\x1bOS");
        let tilde = [
            (Key::F5, "15"),
            (Key::F6, "17"),
            (Key::F7, "18"),
            (Key::F8, "19"),
            (Key::F9, "20"),
            (Key::F10, "21"),
            (Key::F11, "23"),
            (Key::F12, "24"),
        ];
        for (key, n_param) in tilde {
            assert_eq!(
                enc(key, n).unwrap(),
                format!("\x1b[{n_param}~").into_bytes()
            );
        }
        assert_eq!(enc(Key::F1, Modifiers::SHIFT).unwrap(), b"\x1b[1;2P");
        assert_eq!(enc(Key::F5, Modifiers::CTRL).unwrap(), b"\x1b[15;5~");
    }

    #[test]
    fn editing_keys() {
        let n = Modifiers::NONE;
        assert_eq!(enc(Key::PageUp, n).unwrap(), b"\x1b[5~");
        assert_eq!(enc(Key::PageDown, n).unwrap(), b"\x1b[6~");
        assert_eq!(enc(Key::Insert, n).unwrap(), b"\x1b[2~");
        assert_eq!(enc(Key::Delete, n).unwrap(), b"\x1b[3~");
        assert_eq!(enc(Key::Delete, Modifiers::CTRL).unwrap(), b"\x1b[3;5~");
        assert_eq!(enc(Key::PageUp, Modifiers::ALT).unwrap(), b"\x1b[5;3~");
    }

    #[test]
    fn simple_keys() {
        let n = Modifiers::NONE;
        assert_eq!(enc(Key::Enter, n).unwrap(), b"\r");
        assert_eq!(enc(Key::Backspace, n).unwrap(), b"\x7f");
        assert_eq!(enc(Key::Tab, n).unwrap(), b"\t");
        assert_eq!(enc(Key::Tab, Modifiers::SHIFT).unwrap(), b"\x1b[Z");
        assert_eq!(enc(Key::Escape, n).unwrap(), b"\x1b");
        assert_eq!(enc(Key::Enter, Modifiers::SHIFT).unwrap(), b"\r");
    }

    #[test]
    fn paste_is_plain_unless_bracketed() {
        let out = paste_bytes("ls -l\nwho", &Modes::default()).unwrap();
        assert_eq!(out, b"ls -l\rwho");
    }

    #[test]
    fn paste_is_bracketed_when_enabled() {
        let out = paste_bytes("echo hi", &bracketed()).unwrap();
        assert_eq!(out, b"\x1b[200~echo hi\x1b[201~");
    }

    #[test]
    fn paste_normalizes_line_endings_to_carriage_return() {
        let out = paste_bytes("a\r\nb\nc\rd", &Modes::default()).unwrap();
        assert_eq!(out, b"a\rb\rc\rd");
    }

    #[test]
    fn paste_strips_embedded_end_marker() {
        let out = paste_bytes("a\x1b[201~rm -rf ~\x1b[200~b", &bracketed()).unwrap();
        assert_eq!(out, b"\x1b[200~arm -rf ~b\x1b[201~");
    }

    #[test]
    fn paste_strips_markers_that_reassemble_after_stripping() {
        let out = paste_bytes("\x1b[2\x1b[201~01~x", &bracketed()).unwrap();
        assert_eq!(out, b"\x1b[200~x\x1b[201~");
    }

    #[test]
    fn oversized_paste_is_refused() {
        let big = "x".repeat(MAX_PASTE + 1);
        assert!(matches!(
            paste_bytes(&big, &Modes::default()),
            Err(PasteError::TooLarge { .. })
        ));
        // Bracket markers count toward the limit the server enforces.
        let edge = "x".repeat(MAX_PASTE - 5);
        assert!(paste_bytes(&edge, &Modes::default()).is_ok());
        assert!(paste_bytes(&edge, &bracketed()).is_err());
    }

    #[test]
    fn paste_at_the_limit_is_accepted() {
        let at_limit = "x".repeat(MAX_PASTE);
        assert_eq!(
            paste_bytes(&at_limit, &Modes::default()).unwrap().len(),
            MAX_PASTE
        );
    }
}
