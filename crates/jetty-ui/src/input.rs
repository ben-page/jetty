//! Turning egui key events into the portable key events the server's engine encodes, and checking pastes.

use egui::{Key, Modifiers};
use jetty_platform::{KeyMods, KeypadKey};
use jetty_protocol::{KeyCode, KeyEvent, KeyKind, KeyName, MAX_PASTE};

/// The kitty modifier bits egui knows: 1 Shift, 2 Alt, 4 Ctrl. A mouse report carries only these; a key event
/// adds the key tap's Super, Hyper, Meta and lock bits to them (ADR-0033).
#[must_use]
pub fn egui_mod_bits(m: Modifiers) -> u8 {
    u8::from(m.shift) | (u8::from(m.alt) << 1) | (u8::from(m.ctrl) << 2)
}

/// The kitty modifier bits only the key tap knows: Super 8, Hyper 16, Meta 32, Caps Lock 64 and Num Lock 128, of
/// `mods` (none when the platform cannot tell). The tap's Shift, Alt and Ctrl are left out: egui's event has its
/// own (ADR-0033).
#[must_use]
pub(crate) fn platform_mod_bits(mods: Option<KeyMods>) -> u8 {
    const PLATFORM_ONLY: KeyMods = KeyMods::SUPER
        .union(KeyMods::HYPER)
        .union(KeyMods::META)
        .union(KeyMods::CAPS_LOCK)
        .union(KeyMods::NUM_LOCK);
    mods.map_or(0, |m| m.bits() & PLATFORM_ONLY.bits())
}

/// Why a paste was refused.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum PasteError {
    /// The text is larger than the server accepts.
    #[error("paste of {len} bytes is larger than the {max} byte limit")]
    TooLarge {
        /// Size of the text.
        len: usize,
        /// The limit.
        max: usize,
    },
}

/// Refuses a paste the server would refuse.
///
/// # Errors
/// [`PasteError::TooLarge`] if `text` is longer than `MAX_PASTE` bytes.
pub fn check_paste(text: &str) -> Result<(), PasteError> {
    if text.len() > MAX_PASTE {
        return Err(PasteError::TooLarge {
            len: text.len(),
            max: MAX_PASTE,
        });
    }
    Ok(())
}

/// The key event for an egui key.
///
/// `key` is the logical key, `physical` the key's place on the keyboard (when egui knows it) and `text` what the
/// press typed (empty when nothing was). Returns `None` for keys the wire has no name for (browser and launch keys).
///
/// The key's character is the unshifted one: the physical key's for shifted symbols, the typed character's
/// (lowercased) when a non-Latin layout typed one. The shifted character is the typed character when Shift is held
/// and it differs; the base-layout character is the physical key's.
#[must_use]
pub fn key_event(
    key: Key,
    physical: Option<Key>,
    mods: Modifiers,
    kind: KeyKind,
    text: &str,
) -> Option<KeyEvent> {
    let text: String = text.chars().filter(|c| !c.is_control()).collect();
    let typed = single_char(&text);
    let base_layout = physical.and_then(char_of);
    let code = match named_key(key) {
        Some(name) => KeyCode::Named(name),
        None => KeyCode::Char(match typed {
            Some(c) if !c.is_ascii() => lowercase(c),
            _ => char_key(key, physical)?,
        }),
    };
    let shifted = match (code, typed) {
        (KeyCode::Char(k), Some(c)) if mods.shift && c != k => Some(c),
        _ => None,
    };
    let mut event = KeyEvent::new(code, kind);
    event.mods = egui_mod_bits(mods);
    event.text = text;
    event.shifted = shifted;
    event.base_layout = base_layout;
    Some(event)
}

/// The wire's name for a keypad key.
#[must_use]
pub fn keypad_name(k: KeypadKey) -> KeyName {
    use KeypadKey as K;
    match k {
        K::Kp0 => KeyName::Kp0,
        K::Kp1 => KeyName::Kp1,
        K::Kp2 => KeyName::Kp2,
        K::Kp3 => KeyName::Kp3,
        K::Kp4 => KeyName::Kp4,
        K::Kp5 => KeyName::Kp5,
        K::Kp6 => KeyName::Kp6,
        K::Kp7 => KeyName::Kp7,
        K::Kp8 => KeyName::Kp8,
        K::Kp9 => KeyName::Kp9,
        K::Decimal => KeyName::KpDecimal,
        K::Divide => KeyName::KpDivide,
        K::Multiply => KeyName::KpMultiply,
        K::Subtract => KeyName::KpSubtract,
        K::Add => KeyName::KpAdd,
        K::Enter => KeyName::KpEnter,
        K::Equal => KeyName::KpEqual,
        K::Separator => KeyName::KpSeparator,
        K::Left => KeyName::KpLeft,
        K::Right => KeyName::KpRight,
        K::Up => KeyName::KpUp,
        K::Down => KeyName::KpDown,
        K::PageUp => KeyName::KpPageUp,
        K::PageDown => KeyName::KpPageDown,
        K::Home => KeyName::KpHome,
        K::End => KeyName::KpEnd,
        K::Insert => KeyName::KpInsert,
        K::Delete => KeyName::KpDelete,
        K::Begin => KeyName::KpBegin,
    }
}

/// Whether a press of `key` normally types text, so its text follows it as a separate egui event: letters, digits,
/// punctuation and Space.
#[must_use]
pub fn may_type_text(key: Key) -> bool {
    char_of(key).is_some()
}

/// Whether the key is a modifier key.
#[must_use]
pub fn is_modifier(event: &KeyEvent) -> bool {
    matches!(
        event.key,
        KeyCode::Named(
            KeyName::LeftShift
                | KeyName::LeftControl
                | KeyName::LeftAlt
                | KeyName::LeftSuper
                | KeyName::LeftHyper
                | KeyName::LeftMeta
                | KeyName::RightShift
                | KeyName::RightControl
                | KeyName::RightAlt
                | KeyName::RightSuper
                | KeyName::RightHyper
                | KeyName::RightMeta
                | KeyName::IsoLevel3Shift
                | KeyName::IsoLevel5Shift
        )
    )
}

fn single_char(text: &str) -> Option<char> {
    let mut chars = text.chars();
    let first = chars.next()?;
    chars.next().is_none().then_some(first)
}

fn lowercase(c: char) -> char {
    let mut lower = c.to_lowercase();
    match (lower.next(), lower.next()) {
        (Some(one), None) => one,
        _ => c,
    }
}

/// The character a character key stands for: a shifted symbol's logical key takes the physical key's character.
fn char_key(key: Key, physical: Option<Key>) -> Option<char> {
    if is_shifted_symbol(key) {
        physical.and_then(char_of).or_else(|| char_of(key))
    } else {
        char_of(key)
    }
}

fn is_shifted_symbol(key: Key) -> bool {
    matches!(
        key,
        Key::Colon
            | Key::Pipe
            | Key::Questionmark
            | Key::Exclamationmark
            | Key::Plus
            | Key::OpenCurlyBracket
            | Key::CloseCurlyBracket
    )
}

/// The unshifted character of a character key (a shifted symbol's key gives the character on its unshifted
/// neighbour).
fn char_of(key: Key) -> Option<char> {
    let punctuation = match key {
        Key::Space => ' ',
        Key::Colon | Key::Semicolon => ';',
        Key::Comma => ',',
        Key::Backslash | Key::Pipe => '\\',
        Key::Slash | Key::Questionmark => '/',
        Key::Exclamationmark => '1',
        Key::OpenBracket | Key::OpenCurlyBracket => '[',
        Key::CloseBracket | Key::CloseCurlyBracket => ']',
        Key::Backtick => '`',
        Key::Minus => '-',
        Key::Period => '.',
        Key::Plus | Key::Equals => '=',
        Key::Quote => '\'',
        _ => return alphanumeric(key),
    };
    Some(punctuation)
}

fn alphanumeric(key: Key) -> Option<char> {
    match key.name().as_bytes() {
        [c] if c.is_ascii_alphanumeric() => Some(char::from(c.to_ascii_lowercase())),
        _ => None,
    }
}

fn named_key(key: Key) -> Option<KeyName> {
    Some(match key {
        Key::Escape => KeyName::Escape,
        Key::Enter => KeyName::Enter,
        Key::Tab => KeyName::Tab,
        Key::Backspace => KeyName::Backspace,
        Key::Insert => KeyName::Insert,
        Key::Delete => KeyName::Delete,
        Key::ArrowLeft => KeyName::Left,
        Key::ArrowRight => KeyName::Right,
        Key::ArrowUp => KeyName::Up,
        Key::ArrowDown => KeyName::Down,
        Key::PageUp => KeyName::PageUp,
        Key::PageDown => KeyName::PageDown,
        Key::Home => KeyName::Home,
        Key::End => KeyName::End,
        Key::MediaPlayPause => KeyName::MediaPlayPause,
        Key::MediaStop => KeyName::MediaStop,
        Key::MediaTrackNext => KeyName::MediaTrackNext,
        Key::MediaTrackPrevious => KeyName::MediaTrackPrevious,
        Key::AudioVolumeDown => KeyName::LowerVolume,
        Key::AudioVolumeUp => KeyName::RaiseVolume,
        Key::AudioVolumeMute => KeyName::MuteVolume,
        Key::ShiftLeft => KeyName::LeftShift,
        Key::ShiftRight => KeyName::RightShift,
        Key::ControlLeft => KeyName::LeftControl,
        Key::ControlRight => KeyName::RightControl,
        Key::AltLeft => KeyName::LeftAlt,
        Key::AltRight => KeyName::RightAlt,
        Key::SuperLeft => KeyName::LeftSuper,
        Key::SuperRight => KeyName::RightSuper,
        _ => return function_key(key),
    })
}

fn function_key(key: Key) -> Option<KeyName> {
    let number = key.name().strip_prefix('F')?.parse().ok()?;
    Some(KeyName::F(number))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn platform_bits_are_super_hyper_meta_and_the_locks() {
        let every = KeyMods::SHIFT
            .union(KeyMods::ALT)
            .union(KeyMods::CTRL)
            .union(KeyMods::SUPER)
            .union(KeyMods::HYPER)
            .union(KeyMods::META)
            .union(KeyMods::CAPS_LOCK)
            .union(KeyMods::NUM_LOCK);
        assert_eq!(platform_mod_bits(Some(every)), 8 | 16 | 32 | 64 | 128);
        assert_eq!(platform_mod_bits(Some(KeyMods::SUPER)), 8);
        assert_eq!(platform_mod_bits(Some(KeyMods::NUM_LOCK)), 128);
        assert_eq!(
            platform_mod_bits(Some(
                KeyMods::SHIFT.union(KeyMods::ALT).union(KeyMods::CTRL)
            )),
            0,
            "egui's event has its own Shift, Alt and Ctrl"
        );
        assert_eq!(platform_mod_bits(None), 0);
    }

    #[test]
    fn egui_bits_are_shift_alt_and_ctrl() {
        assert_eq!(egui_mod_bits(Modifiers::SHIFT), 1);
        assert_eq!(egui_mod_bits(Modifiers::ALT), 2);
        assert_eq!(egui_mod_bits(Modifiers::CTRL), 4);
        assert_eq!(
            egui_mod_bits(Modifiers::SHIFT | Modifiers::ALT | Modifiers::CTRL),
            7
        );
        assert_eq!(egui_mod_bits(Modifiers::NONE), 0);
    }

    #[test]
    fn every_keypad_key_has_its_own_wire_name() {
        let names: std::collections::HashSet<_> = jetty_platform::KeypadKey::ALL
            .iter()
            .map(|&k| keypad_name(k))
            .collect();
        assert_eq!(names.len(), 29);
        assert_eq!(keypad_name(jetty_platform::KeypadKey::Kp0), KeyName::Kp0);
        assert_eq!(
            keypad_name(jetty_platform::KeypadKey::Begin),
            KeyName::KpBegin
        );
        assert!(names.iter().all(|n| format!("{n:?}").starts_with("Kp")));
    }

    /// The expected press: `ev(key, mods, text, shifted, base_layout)`.
    fn ev(
        key: KeyCode,
        mods: u8,
        text: &str,
        shifted: Option<char>,
        base: Option<char>,
    ) -> KeyEvent {
        let mut e = KeyEvent::new(key, KeyKind::Press);
        e.mods = mods;
        e.text = text.into();
        e.shifted = shifted;
        e.base_layout = base;
        e
    }

    fn press(key: Key, physical: Key, mods: Modifiers, text: &str) -> Option<KeyEvent> {
        key_event(key, Some(physical), mods, KeyKind::Press, text)
    }

    #[test]
    fn letters_are_unshifted_chars() {
        assert_eq!(
            press(Key::A, Key::A, Modifiers::NONE, "a"),
            Some(ev(KeyCode::Char('a'), 0, "a", None, Some('a')))
        );
    }

    #[test]
    fn shift_letter_reports_the_shifted_char() {
        assert_eq!(
            press(Key::A, Key::A, Modifiers::SHIFT, "A"),
            Some(ev(KeyCode::Char('a'), 1, "A", Some('A'), Some('a')))
        );
    }

    #[test]
    fn shift_semicolon_is_semicolon() {
        assert_eq!(
            press(Key::Colon, Key::Semicolon, Modifiers::SHIFT, ":"),
            Some(ev(KeyCode::Char(';'), 1, ":", Some(':'), Some(';')))
        );
    }

    #[test]
    fn a_shifted_symbol_without_a_physical_key_uses_its_unshifted_neighbour() {
        let got = key_event(
            Key::Questionmark,
            None,
            Modifiers::SHIFT,
            KeyKind::Press,
            "?",
        );
        assert_eq!(got, Some(ev(KeyCode::Char('/'), 1, "?", Some('?'), None)));
    }

    #[test]
    fn non_latin_layout_takes_the_char_from_the_text() {
        assert_eq!(
            press(Key::C, Key::C, Modifiers::NONE, "с"),
            Some(ev(KeyCode::Char('с'), 0, "с", None, Some('c')))
        );
        assert_eq!(
            press(Key::C, Key::C, Modifiers::SHIFT, "С"),
            Some(ev(KeyCode::Char('с'), 1, "С", Some('С'), Some('c')))
        );
    }

    #[test]
    fn named_keys_map() {
        let n = Modifiers::NONE;
        assert_eq!(
            press(Key::ArrowUp, Key::ArrowUp, n, ""),
            Some(ev(KeyCode::Named(KeyName::Up), 0, "", None, None))
        );
        assert_eq!(
            press(Key::F12, Key::F12, n, ""),
            Some(ev(KeyCode::Named(KeyName::F(12)), 0, "", None, None))
        );
        assert_eq!(
            press(Key::Enter, Key::Enter, n, ""),
            Some(ev(KeyCode::Named(KeyName::Enter), 0, "", None, None))
        );
    }

    #[test]
    fn ctrl_letter_has_no_text() {
        assert_eq!(
            press(Key::C, Key::C, Modifiers::CTRL, ""),
            Some(ev(KeyCode::Char('c'), 4, "", None, Some('c')))
        );
    }

    #[test]
    fn modifier_keys_are_named() {
        let n = Modifiers::NONE;
        let shift = key_event(Key::ShiftLeft, None, n, KeyKind::Press, "").unwrap();
        assert_eq!(shift.key, KeyCode::Named(KeyName::LeftShift));
        assert!(is_modifier(&shift));
        let ctrl = key_event(Key::ControlRight, None, n, KeyKind::Press, "").unwrap();
        assert_eq!(ctrl.key, KeyCode::Named(KeyName::RightControl));
        let a = key_event(Key::A, None, n, KeyKind::Press, "a").unwrap();
        assert!(!is_modifier(&a));
    }

    #[test]
    fn a_release_keeps_its_key() {
        let got = key_event(Key::A, Some(Key::A), Modifiers::NONE, KeyKind::Release, "");
        let mut want = ev(KeyCode::Char('a'), 0, "", None, Some('a'));
        want.kind = KeyKind::Release;
        assert_eq!(got, Some(want));
    }

    #[test]
    fn control_text_is_dropped() {
        assert_eq!(
            press(Key::Tab, Key::Tab, Modifiers::NONE, "\t"),
            Some(ev(KeyCode::Named(KeyName::Tab), 0, "", None, None))
        );
    }

    #[test]
    fn digits_and_punctuation_are_their_own_chars() {
        let n = Modifiers::NONE;
        assert_eq!(
            press(Key::Num5, Key::Num5, n, "5").map(|e| e.key),
            Some(KeyCode::Char('5'))
        );
        assert_eq!(
            press(Key::Space, Key::Space, n, " ").map(|e| e.key),
            Some(KeyCode::Char(' '))
        );
        assert_eq!(
            press(Key::Minus, Key::Minus, n, "-").map(|e| e.key),
            Some(KeyCode::Char('-'))
        );
    }

    #[test]
    fn keys_the_wire_has_no_name_for_are_none() {
        let n = Modifiers::NONE;
        assert_eq!(press(Key::BrowserBack, Key::BrowserBack, n, ""), None);
        assert!(may_type_text(Key::Space));
        assert!(!may_type_text(Key::ArrowUp));
    }

    #[test]
    fn shifted_is_reported_only_with_shift_held_and_a_different_char() {
        let caps = press(Key::A, Key::A, Modifiers::NONE, "A").unwrap();
        assert_eq!(caps.shifted, None);
        let same = press(Key::A, Key::A, Modifiers::SHIFT, "a").unwrap();
        assert_eq!(same.shifted, None);
    }

    #[test]
    fn a_shifted_symbol_takes_the_physical_key_not_its_own() {
        let got = press(Key::Colon, Key::Period, Modifiers::SHIFT, ":");
        assert_eq!(
            got,
            Some(ev(KeyCode::Char('.'), 1, ":", Some(':'), Some('.')))
        );
    }

    #[test]
    fn exclamation_without_a_physical_key_is_digit_one() {
        let got = key_event(
            Key::Exclamationmark,
            None,
            Modifiers::SHIFT,
            KeyKind::Press,
            "!",
        );
        assert_eq!(got, Some(ev(KeyCode::Char('1'), 1, "!", Some('!'), None)));
    }

    #[test]
    fn volume_keys_map_to_their_own_names() {
        let n = Modifiers::NONE;
        let name = |key| key_event(key, None, n, KeyKind::Press, "").map(|e| e.key);
        assert_eq!(
            name(Key::AudioVolumeUp),
            Some(KeyCode::Named(KeyName::RaiseVolume))
        );
        assert_eq!(
            name(Key::AudioVolumeDown),
            Some(KeyCode::Named(KeyName::LowerVolume))
        );
        assert_eq!(
            name(Key::AudioVolumeMute),
            Some(KeyCode::Named(KeyName::MuteVolume))
        );
    }

    #[test]
    fn every_modifier_name_is_a_modifier_and_no_other_is() {
        for name in [
            KeyName::LeftShift,
            KeyName::LeftControl,
            KeyName::LeftAlt,
            KeyName::LeftSuper,
            KeyName::LeftHyper,
            KeyName::LeftMeta,
            KeyName::RightShift,
            KeyName::RightControl,
            KeyName::RightAlt,
            KeyName::RightSuper,
            KeyName::RightHyper,
            KeyName::RightMeta,
            KeyName::IsoLevel3Shift,
            KeyName::IsoLevel5Shift,
        ] {
            let event = KeyEvent::new(KeyCode::Named(name), KeyKind::Press);
            assert!(is_modifier(&event), "{name:?}");
        }
        for key in [KeyCode::Named(KeyName::Enter), KeyCode::Char('a')] {
            assert!(!is_modifier(&KeyEvent::new(key, KeyKind::Press)));
        }
    }

    #[test]
    fn control_text_is_dropped_but_printable_text_beside_it_stays() {
        let got = press(Key::A, Key::A, Modifiers::NONE, "a\n");
        assert_eq!(got.map(|e| e.text), Some("a".to_owned()));
    }

    #[test]
    fn paste_over_the_cap_is_refused() {
        let big = "x".repeat(MAX_PASTE + 1);
        assert_eq!(
            check_paste(&big),
            Err(PasteError::TooLarge {
                len: MAX_PASTE + 1,
                max: MAX_PASTE
            })
        );
        assert_eq!(check_paste(&"x".repeat(MAX_PASTE)), Ok(()));
    }
}
