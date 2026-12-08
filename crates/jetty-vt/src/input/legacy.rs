//! The xterm key encoding: named keys, keypad modes, text keys, Ctrl and Alt.

use super::keymap::{self, KeyClass, LegacyForm};
use super::seq::{ESC, push_csi, push_decimal, push_ss3};
use super::{Key, KeyEvent, Modifiers};
use crate::state::{DecMode, Keypad, Modes};

/// Encodes a press or repeat with no kitty flags and no modifyOtherKeys report.
pub(super) fn encode(modes: &Modes, event: &KeyEvent, out: &mut Vec<u8>) {
    match event.key {
        Key::Named(key) => {
            if let Some(spec) = keymap::named(key) {
                named_key(modes, event.mods, spec.class, spec.legacy, out);
            }
        }
        Key::Char(_) => text_key(event, out),
    }
}

/// xterm's modifier parameter: 1 + (SHIFT 1 | ALT 2 | CTRL 4); `None` when none of the three is held.
pub(super) fn modifier_param(mods: Modifiers) -> Option<u32> {
    let held = mods.bits() & (Modifiers::SHIFT | Modifiers::ALT | Modifiers::CTRL).bits();
    (held != 0).then(|| 1 + u32::from(held))
}

/// The control byte Ctrl makes of `c` (kitty's table, a superset of VT100 Table 3-5, letters of either case);
/// `None` when Ctrl leaves `c` unchanged.
pub(super) fn ctrl_byte(c: char) -> Option<u8> {
    match c {
        'a'..='z' => Some(c as u8 - b'a' + 1),
        'A'..='Z' => Some(c as u8 - b'A' + 1),
        ' ' | '2' | '@' => Some(0x00),
        '[' | '3' => Some(0x1b),
        '\\' | '4' => Some(0x1c),
        ']' | '5' => Some(0x1d),
        '^' | '~' | '6' => Some(0x1e),
        '_' | '/' | '7' => Some(0x1f),
        '?' | '8' => Some(0x7f),
        _ => None,
    }
}

/// The character Ctrl and Alt act on: `typed_char`, or `base_layout` when the typed character is not ASCII and
/// the base layout key is.
pub(super) fn chord_char(event: &KeyEvent) -> Option<char> {
    let typed = event.typed_char()?;
    match event.base_layout {
        Some(base) if !typed.is_ascii() && base.is_ascii() => Some(base),
        _ => Some(typed),
    }
}

fn named_key(modes: &Modes, held: Modifiers, class: KeyClass, form: LegacyForm, out: &mut Vec<u8>) {
    let param = modifier_param(held);
    match form {
        LegacyForm::Cursor(letter) => match param {
            Some(p) => write_modified_letter(out, p, letter),
            None if modes.dec(DecMode::CursorKeys) => write_ss3(out, letter),
            None => write_csi_letter(out, letter),
        },
        LegacyForm::Pf(letter) => match param {
            Some(p) => write_modified_letter(out, p, letter),
            None => write_ss3(out, letter),
        },
        LegacyForm::Tilde(n) => write_tilde(out, u32::from(n), param),
        LegacyForm::Keypad { app, text } => {
            if modes.keypad() == Keypad::Application && !held.contains(Modifiers::NUM_LOCK) {
                push_ss3(out);
                if let Some(p) = param {
                    push_decimal(out, p);
                }
                out.push(app);
            } else {
                out.push(text);
            }
        }
        LegacyForm::Own => own_key(class, held, out),
        LegacyForm::None => {}
    }
}

/// `Escape`, `Enter`, `Tab` and `Backspace`: Alt prefixes `ESC`, other modifiers change only the byte.
fn own_key(class: KeyClass, mods: Modifiers, out: &mut Vec<u8>) {
    if mods.contains(Modifiers::ALT) {
        out.push(ESC);
    }
    let shift = mods.contains(Modifiers::SHIFT);
    let ctrl = mods.contains(Modifiers::CTRL);
    match class {
        KeyClass::Escape => out.push(ESC),
        KeyClass::Enter => out.push(b'\r'),
        KeyClass::Tab if shift => write_csi_letter(out, b'Z'),
        KeyClass::Tab => out.push(b'\t'),
        KeyClass::Backspace if ctrl => out.push(0x08),
        KeyClass::Backspace => out.push(0x7f),
        KeyClass::Functional | KeyClass::Keypad | KeyClass::Modifier(_) | KeyClass::Lock => {}
    }
}

fn text_key(event: &KeyEvent, out: &mut Vec<u8>) {
    let mods = event.mods;
    let ctrl = mods.contains(Modifiers::CTRL);
    let alt = mods.contains(Modifiers::ALT);
    if !ctrl && !alt {
        match event.printable_text() {
            Some(text) => out.extend_from_slice(text.as_bytes()),
            None => push_char(out, event.typed_char()),
        }
        return;
    }
    let Some(c) = chord_char(event) else {
        return;
    };
    if alt {
        out.push(ESC);
    }
    match ctrl.then(|| ctrl_byte(c)).flatten() {
        Some(byte) => out.push(byte),
        None => push_char(out, Some(c)),
    }
}

fn push_char(out: &mut Vec<u8>, c: Option<char>) {
    if let Some(c) = c {
        let mut buf = [0u8; 4];
        out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
    }
}

fn write_csi_letter(out: &mut Vec<u8>, letter: u8) {
    push_csi(out);
    out.push(letter);
}

fn write_ss3(out: &mut Vec<u8>, letter: u8) {
    push_ss3(out);
    out.push(letter);
}

/// `CSI 1 ; p X`.
fn write_modified_letter(out: &mut Vec<u8>, param: u32, letter: u8) {
    push_csi(out);
    out.extend_from_slice(b"1;");
    push_decimal(out, param);
    out.push(letter);
}

/// `CSI n ~`, or `CSI n ; p ~`.
fn write_tilde(out: &mut Vec<u8>, n: u32, param: Option<u32>) {
    push_csi(out);
    push_decimal(out, n);
    if let Some(p) = param {
        out.push(b';');
        push_decimal(out, p);
    }
    out.push(b'~');
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::{KeyKind, NamedKey};

    #[derive(Clone, Copy)]
    enum Mode {
        Default,
        Ckm,
        Kpam,
    }

    fn modes(mode: Mode) -> Modes {
        let mut modes = Modes::default();
        match mode {
            Mode::Default => {}
            Mode::Ckm => modes.set_dec(DecMode::CursorKeys, true),
            Mode::Kpam => modes.set_keypad(Keypad::Application),
        }
        modes
    }

    fn named(key: NamedKey, mods: &str) -> KeyEvent {
        KeyEvent::press(Key::Named(key)).mods(mods)
    }

    fn ch(c: char, mods: &str) -> KeyEvent {
        KeyEvent::press(Key::Char(c)).mods(mods)
    }

    fn check(mode: Mode, vectors: Vec<(KeyEvent, &str)>) {
        for (event, expected) in vectors {
            let mut out = Vec::new();
            encode(&modes(mode), &event, &mut out);
            assert_eq!(
                String::from_utf8_lossy(&out),
                expected,
                "{event:?} -> {expected:?}"
            );
        }
    }

    #[test]
    fn cursor_keys() {
        use NamedKey as K;
        check(
            Mode::Default,
            vec![
                (named(K::Up, ""), "\x1b[A"),
                (named(K::Down, ""), "\x1b[B"),
                (named(K::Right, ""), "\x1b[C"),
                (named(K::Left, ""), "\x1b[D"),
                (named(K::Home, ""), "\x1b[H"),
                (named(K::End, ""), "\x1b[F"),
                (named(K::Up, "S"), "\x1b[1;2A"),
                (named(K::Up, "A"), "\x1b[1;3A"),
                (named(K::Up, "C"), "\x1b[1;5A"),
                (named(K::Up, "SAC"), "\x1b[1;8A"),
                (named(K::End, "SA"), "\x1b[1;4F"),
                (named(K::Up, "U"), "\x1b[A"),
                (named(K::Up, "K"), "\x1b[A"),
                (named(K::Up, "N"), "\x1b[A"),
            ],
        );
        check(
            Mode::Ckm,
            vec![
                (named(K::Up, ""), "\x1bOA"),
                (named(K::Home, ""), "\x1bOH"),
                (named(K::End, ""), "\x1bOF"),
                (named(K::Up, "S"), "\x1b[1;2A"),
            ],
        );
    }

    #[test]
    fn function_and_editing_keys() {
        use NamedKey as K;
        let f = |n, mods| named(K::F(n), mods);
        check(
            Mode::Default,
            vec![
                (f(1, ""), "\x1bOP"),
                (f(2, ""), "\x1bOQ"),
                (f(3, ""), "\x1bOR"),
                (f(4, ""), "\x1bOS"),
                (f(1, "S"), "\x1b[1;2P"),
                (f(4, "C"), "\x1b[1;5S"),
                (f(5, ""), "\x1b[15~"),
                (f(6, ""), "\x1b[17~"),
                (f(10, ""), "\x1b[21~"),
                (f(11, ""), "\x1b[23~"),
                (f(12, ""), "\x1b[24~"),
                (f(5, "S"), "\x1b[15;2~"),
                (f(13, ""), "\x1b[25~"),
                (f(14, ""), "\x1b[26~"),
                (f(15, ""), "\x1b[28~"),
                (f(16, ""), "\x1b[29~"),
                (f(17, ""), "\x1b[31~"),
                (f(20, ""), "\x1b[34~"),
                (f(21, ""), "\x1b[42~"),
                (f(35, ""), "\x1b[56~"),
                (f(36, ""), ""),
                (named(K::Insert, ""), "\x1b[2~"),
                (named(K::Delete, ""), "\x1b[3~"),
                (named(K::PageUp, ""), "\x1b[5~"),
                (named(K::PageDown, ""), "\x1b[6~"),
                (named(K::PageDown, "C"), "\x1b[6;5~"),
                (named(K::Delete, "S"), "\x1b[3;2~"),
                (named(K::Menu, ""), "\x1b[29~"),
            ],
        );
    }

    #[test]
    fn escape_enter_tab_backspace() {
        use NamedKey as K;
        check(
            Mode::Default,
            vec![
                (named(K::Escape, ""), "\x1b"),
                (named(K::Escape, "A"), "\x1b\x1b"),
                (named(K::Escape, "C"), "\x1b"),
                (named(K::Escape, "S"), "\x1b"),
                (named(K::Enter, ""), "\r"),
                (named(K::Enter, "A"), "\x1b\r"),
                (named(K::Enter, "S"), "\r"),
                (named(K::Enter, "C"), "\r"),
                (named(K::Tab, ""), "\t"),
                (named(K::Tab, "S"), "\x1b[Z"),
                (named(K::Tab, "A"), "\x1b\t"),
                (named(K::Tab, "SA"), "\x1b\x1b[Z"),
                (named(K::Tab, "C"), "\t"),
                (named(K::Tab, "SC"), "\x1b[Z"),
                (named(K::Backspace, ""), "\x7f"),
                (named(K::Backspace, "C"), "\x08"),
                (named(K::Backspace, "A"), "\x1b\x7f"),
                (named(K::Backspace, "AC"), "\x1b\x08"),
                (named(K::Backspace, "S"), "\x7f"),
            ],
        );
    }

    #[test]
    fn text_keys() {
        check(
            Mode::Default,
            vec![
                (ch('a', "").text("a"), "a"),
                (ch('a', ""), "a"),
                (ch('a', "S").text("A").shifted('A'), "A"),
                (ch('a', "S"), "A"),
                (ch('a', "K").text("A"), "A"),
                (ch(' ', "").text(" "), " "),
                (ch('é', "").text("é"), "é"),
                (ch('a', "U").text("a"), "a"),
                (ch('a', "M").text("a"), "a"),
                (ch('с', "").text("с"), "с"),
                (ch('1', "S").text("!").shifted('!'), "!"),
                (ch('a', "").text("ab"), "ab"),
            ],
        );
    }

    #[test]
    fn ctrl_on_text_keys() {
        check(
            Mode::Default,
            vec![
                (ch('a', "C"), "\x01"),
                (ch('a', "SC").shifted('A'), "\x01"),
                (ch('z', "C"), "\x1a"),
                (ch(' ', "C"), "\x00"),
                (ch(' ', "SC"), "\x00"),
                (ch('2', "C"), "\x00"),
                (ch('2', "SC").shifted('@'), "\x00"),
                (ch('3', "C"), "\x1b"),
                (ch('4', "C"), "\x1c"),
                (ch('5', "C"), "\x1d"),
                (ch('6', "C"), "\x1e"),
                (ch('6', "SC").shifted('^'), "\x1e"),
                (ch('7', "C"), "\x1f"),
                (ch('8', "C"), "\x7f"),
                (ch('/', "C"), "\x1f"),
                (ch('[', "C"), "\x1b"),
                (ch('\\', "C"), "\x1c"),
                (ch(']', "C"), "\x1d"),
                (ch('~', "C"), "\x1e"),
                (ch('?', "C"), "\x7f"),
                (ch('i', "C"), "\t"),
                (ch('1', "C"), "1"),
                (ch(';', "C"), ";"),
                (ch('9', "C"), "9"),
                (ch('é', "C"), "é"),
            ],
        );
    }

    #[test]
    fn alt_on_text_keys() {
        check(
            Mode::Default,
            vec![
                (ch('a', "A").text("a"), "\x1ba"),
                (ch('a', "SA").text("A").shifted('A'), "\x1bA"),
                (ch('a', "AC"), "\x1b\x01"),
                (ch(' ', "A"), "\x1b "),
                (ch(' ', "AC"), "\x1b\x00"),
                (ch('1', "SA").shifted('!'), "\x1b!"),
                (ch('a', "A").text("å"), "\x1ba"),
            ],
        );
    }

    #[test]
    fn ctrl_on_a_non_latin_layout_uses_the_base_key() {
        check(
            Mode::Default,
            vec![
                (ch('с', "C").base('c'), "\x03"),
                (ch('с', "A").text("с").base('c'), "\x1bc"),
                (ch('с', "C"), "с"),
                (ch('é', "C").base('2'), "\x00"),
            ],
        );
    }

    #[test]
    fn text_with_controls_is_not_sent() {
        check(
            Mode::Default,
            vec![
                (ch('a', "").text("\r"), "a"),
                (ch('m', "").text("\x0d"), "m"),
                (ch('a', "").text("a\x1b[31m"), "a"),
            ],
        );
    }

    #[test]
    fn keypad_keys() {
        use NamedKey as K;
        check(
            Mode::Default,
            vec![
                (named(K::Kp5, ""), "5"),
                (named(K::Kp0, ""), "0"),
                (named(K::KpDecimal, ""), "."),
                (named(K::KpDivide, ""), "/"),
                (named(K::KpMultiply, ""), "*"),
                (named(K::KpSubtract, ""), "-"),
                (named(K::KpAdd, ""), "+"),
                (named(K::KpEnter, ""), "\r"),
                (named(K::KpEqual, ""), "="),
                (named(K::KpSeparator, ""), ","),
                (named(K::Kp5, "C"), "5"),
            ],
        );
        check(
            Mode::Kpam,
            vec![
                (named(K::Kp0, ""), "\x1bOp"),
                (named(K::Kp5, ""), "\x1bOu"),
                (named(K::Kp9, ""), "\x1bOy"),
                (named(K::KpDecimal, ""), "\x1bOn"),
                (named(K::KpDivide, ""), "\x1bOo"),
                (named(K::KpMultiply, ""), "\x1bOj"),
                (named(K::KpSubtract, ""), "\x1bOm"),
                (named(K::KpAdd, ""), "\x1bOk"),
                (named(K::KpEnter, ""), "\x1bOM"),
                (named(K::KpEqual, ""), "\x1bOX"),
                (named(K::KpSeparator, ""), "\x1bOl"),
                (named(K::KpMultiply, "C"), "\x1bO5j"),
                (named(K::Kp5, "N"), "5"),
                (named(K::KpEnter, "N"), "\r"),
                (named(K::KpMultiply, "NC"), "*"),
            ],
        );
    }

    #[test]
    fn keypad_navigation_keys_act_as_cursor_keys() {
        use NamedKey as K;
        check(
            Mode::Default,
            vec![
                (named(K::KpUp, ""), "\x1b[A"),
                (named(K::KpHome, ""), "\x1b[H"),
                (named(K::KpEnd, ""), "\x1b[F"),
                (named(K::KpBegin, ""), "\x1b[E"),
                (named(K::KpInsert, ""), "\x1b[2~"),
                (named(K::KpDelete, ""), "\x1b[3~"),
                (named(K::KpPageUp, ""), "\x1b[5~"),
                (named(K::KpPageDown, "C"), "\x1b[6;5~"),
                (named(K::KpLeft, "S"), "\x1b[1;2D"),
            ],
        );
        check(
            Mode::Ckm,
            vec![
                (named(K::KpUp, ""), "\x1bOA"),
                (named(K::KpBegin, ""), "\x1bOE"),
            ],
        );
        check(Mode::Kpam, vec![(named(K::KpUp, ""), "\x1b[A")]);
    }

    #[test]
    fn keys_without_a_legacy_form_send_nothing() {
        use NamedKey as K;
        check(
            Mode::Default,
            vec![
                (named(K::CapsLock, ""), ""),
                (named(K::ScrollLock, ""), ""),
                (named(K::NumLock, ""), ""),
                (named(K::PrintScreen, ""), ""),
                (named(K::Pause, ""), ""),
                (named(K::MediaPlay, ""), ""),
                (named(K::MediaPlayPause, ""), ""),
                (named(K::LowerVolume, ""), ""),
                (named(K::MuteVolume, ""), ""),
                (named(K::LeftShift, "S"), ""),
                (named(K::RightControl, "C"), ""),
                (named(K::LeftSuper, ""), ""),
                (named(K::IsoLevel3Shift, ""), ""),
                (named(K::F(36), ""), ""),
            ],
        );
    }

    #[test]
    fn releases_send_nothing() {
        use crate::input::encode_key;
        use crate::state::KittyFlags;

        let encoded = |event: KeyEvent| {
            let mut out = Vec::new();
            encode_key(&Modes::default(), KittyFlags::empty(), &event, &mut out);
            out
        };
        let release = |key| KeyEvent::press(key).kind(KeyKind::Release);
        assert_eq!(encoded(release(Key::Char('a')).text("a")), Vec::<u8>::new());
        assert_eq!(encoded(release(Key::Named(NamedKey::Up))), Vec::<u8>::new());
        assert_eq!(
            encoded(release(Key::Named(NamedKey::Enter))),
            Vec::<u8>::new()
        );
        assert_eq!(
            encoded(KeyEvent::press(Key::Named(NamedKey::Up)).kind(KeyKind::Repeat)),
            b"\x1b[A"
        );
    }
}
