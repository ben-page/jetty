//! Matching key presses against the configured shortcut bindings.

use egui::{Key, Modifiers};
use jetty_config::{Action, Chord};

/// How a press's key is compared with a chord's key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum KeyMatch {
    /// A digit chord against the key's position (egui's `physical_key`): Ctrl+Shift+1 is the
    /// key that types 1 on a US layout, whatever this layout prints on it (`!` on US with
    /// Shift, `&` or `-` on AZERTY), as Ghostty and Windows Terminal match digits.
    Physical,
    /// Any chord against the key the layout types (egui's `key`).
    Logical,
}

/// The matching passes, in order: a chord matched by position wins over one matched by the
/// key the layout types.
const KEY_MATCH_ORDER: [KeyMatch; 2] = [KeyMatch::Physical, KeyMatch::Logical];

/// The first of `bindings` this key press fires: digit chords by position first, then every
/// chord by the logical key (see [`chord_matches`]).
pub(crate) fn match_binding<T: Copy>(
    bindings: &[(Chord, T)],
    key: Key,
    physical: Option<Key>,
    mods: Modifiers,
) -> Option<T> {
    KEY_MATCH_ORDER.iter().find_map(|&by| {
        bindings
            .iter()
            .find(|(chord, _)| chord_matches_by(chord, key, physical, mods, by))
            .map(|(_, t)| *t)
    })
}

/// The action bound to this key press, if any.
///
/// Modifiers must match exactly, except for `plus` chords (see
/// `chord_matches`): they match egui's `Plus` key with or without Shift, and
/// its `Equals` key ignoring Shift only when the chord itself has none (so
/// Ctrl+= grows the font, but Alt+= is not Alt+Shift+plus). Ctrl is `mods.ctrl`; on Linux and
/// Windows egui's `command` is the same key, and the Mac Command key is not
/// used for bindings. A digit chord matches the key's position first (`physical`), then the
/// key the layout types.
#[must_use]
pub fn match_action(
    bindings: &[(Chord, Action)],
    key: Key,
    physical: Option<Key>,
    mods: Modifiers,
) -> Option<Action> {
    match_binding(bindings, key, physical, mods)
}

/// Whether this key press fires `chord`, by position (digit chords) or by the logical key.
///
/// A "plus" chord matches the plus key whatever the shift state (it needs
/// shift on some layouts, not on others or the keypad), and the `=` key (plus
/// unshifted on a US layout): ignoring shift there too when the chord has no
/// shift (Ctrl+= is Ctrl+plus), requiring it when the chord does (Alt+= is
/// not Alt+Shift+plus). Every other chord matches its shift state exactly.
pub(crate) fn chord_matches(
    chord: &Chord,
    key: Key,
    physical: Option<Key>,
    mods: Modifiers,
) -> bool {
    KEY_MATCH_ORDER
        .iter()
        .any(|&by| chord_matches_by(chord, key, physical, mods, by))
}

fn chord_matches_by(
    chord: &Chord,
    key: Key,
    physical: Option<Key>,
    mods: Modifiers,
    by: KeyMatch,
) -> bool {
    let key_ok = match by {
        KeyMatch::Physical => {
            is_digit(&chord.key)
                && physical.and_then(key_name) == Some(chord.key.as_str())
                && chord.shift == mods.shift
        }
        KeyMatch::Logical if chord.key == "plus" => match key {
            Key::Plus => true,
            Key::Equals => !chord.shift || mods.shift,
            _ => false,
        },
        KeyMatch::Logical => key_name(key) == Some(chord.key.as_str()) && chord.shift == mods.shift,
    };
    key_ok && chord.ctrl == mods.ctrl && chord.alt == mods.alt
}

/// Whether a chord's key is one of `0` to `9`.
fn is_digit(name: &str) -> bool {
    matches!(name.as_bytes(), [b'0'..=b'9'])
}

/// The config name of a key, for the keys a binding can name.
fn key_name(key: Key) -> Option<&'static str> {
    Some(match key {
        Key::A => "a",
        Key::B => "b",
        Key::C => "c",
        Key::D => "d",
        Key::E => "e",
        Key::F => "f",
        Key::G => "g",
        Key::H => "h",
        Key::I => "i",
        Key::J => "j",
        Key::K => "k",
        Key::L => "l",
        Key::M => "m",
        Key::N => "n",
        Key::O => "o",
        Key::P => "p",
        Key::Q => "q",
        Key::R => "r",
        Key::S => "s",
        Key::T => "t",
        Key::U => "u",
        Key::V => "v",
        Key::W => "w",
        Key::X => "x",
        Key::Y => "y",
        Key::Z => "z",
        Key::Num0 => "0",
        Key::Num1 => "1",
        Key::Num2 => "2",
        Key::Num3 => "3",
        Key::Num4 => "4",
        Key::Num5 => "5",
        Key::Num6 => "6",
        Key::Num7 => "7",
        Key::Num8 => "8",
        Key::Num9 => "9",
        Key::F1 => "f1",
        Key::F2 => "f2",
        Key::F3 => "f3",
        Key::F4 => "f4",
        Key::F5 => "f5",
        Key::F6 => "f6",
        Key::F7 => "f7",
        Key::F8 => "f8",
        Key::F9 => "f9",
        Key::F10 => "f10",
        Key::F11 => "f11",
        Key::F12 => "f12",
        Key::Plus => "plus",
        Key::Equals => "equals",
        Key::Minus => "minus",
        Key::Comma => "comma",
        Key::Tab => "tab",
        Key::PageUp => "pageup",
        Key::PageDown => "pagedown",
        Key::Home => "home",
        Key::End => "end",
        Key::Insert => "insert",
        Key::Delete => "delete",
        Key::ArrowLeft => "left",
        Key::ArrowRight => "right",
        Key::ArrowUp => "up",
        Key::ArrowDown => "down",
        Key::Space => "space",
        Key::Enter => "enter",
        Key::Escape => "escape",
        Key::Backspace => "backspace",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use jetty_config::default_bindings;

    /// No physical key: the logical key alone decides.
    const LOGICAL: Option<Key> = None;

    const CTRL_SHIFT: Modifiers = Modifiers {
        ctrl: true,
        shift: true,
        command: true,
        ..Modifiers::NONE
    };

    #[test]
    fn shortcuts_match_defaults() {
        let b = default_bindings();
        assert_eq!(
            match_action(&b, Key::T, LOGICAL, CTRL_SHIFT),
            Some(Action::NewTab)
        );
        // Plain Ctrl+T belongs to the shell.
        assert_eq!(match_action(&b, Key::T, LOGICAL, Modifiers::CTRL), None);
        assert_eq!(
            match_action(&b, Key::Tab, LOGICAL, Modifiers::CTRL),
            Some(Action::NextTab)
        );
        assert_eq!(
            match_action(&b, Key::Tab, LOGICAL, CTRL_SHIFT),
            Some(Action::PrevTab)
        );
        assert_eq!(
            match_action(&b, Key::PageUp, LOGICAL, Modifiers::SHIFT),
            Some(Action::ScrollPageUp)
        );
        assert_eq!(
            match_action(&b, Key::ArrowLeft, LOGICAL, Modifiers::ALT),
            Some(Action::FocusLeft)
        );
        assert_eq!(
            match_action(&b, Key::Num0, LOGICAL, Modifiers::CTRL),
            Some(Action::FontReset)
        );
        // Alt+Shift+arrow splits that way; the arrow means the same direction
        // as Alt+arrow focus.
        let alt_shift = Modifiers::ALT | Modifiers::SHIFT;
        assert_eq!(
            match_action(&b, Key::ArrowRight, LOGICAL, alt_shift),
            Some(Action::SplitRight)
        );
        assert_eq!(
            match_action(&b, Key::ArrowDown, LOGICAL, alt_shift),
            Some(Action::SplitDown)
        );
        // Left and up have no split (new panes open right or below).
        assert_eq!(match_action(&b, Key::ArrowLeft, LOGICAL, alt_shift), None);
        assert_eq!(match_action(&b, Key::ArrowUp, LOGICAL, alt_shift), None);
    }

    #[test]
    fn modifiers_must_match_exactly() {
        let b = default_bindings();
        let ctrl_alt_shift = Modifiers {
            alt: true,
            ..CTRL_SHIFT
        };
        assert_eq!(match_action(&b, Key::T, LOGICAL, ctrl_alt_shift), None);
        assert_eq!(match_action(&b, Key::T, LOGICAL, Modifiers::NONE), None);
        assert_eq!(
            match_action(&b, Key::ArrowLeft, LOGICAL, Modifiers::NONE),
            None
        );
        assert_eq!(
            match_action(&b, Key::PageUp, LOGICAL, Modifiers::NONE),
            None
        );
    }

    #[test]
    fn plus_matches_plus_or_equals_and_ignores_shift() {
        let b = default_bindings();
        // Ctrl+= and Ctrl+Shift+= (the plus key on a US layout) both grow the font.
        for key in [Key::Plus, Key::Equals] {
            assert_eq!(
                match_action(&b, key, LOGICAL, Modifiers::CTRL),
                Some(Action::FontBigger)
            );
            assert_eq!(
                match_action(&b, key, LOGICAL, CTRL_SHIFT),
                Some(Action::FontBigger)
            );
        }
        // A user chord alt+shift+plus matches Shift+= on a US layout, or a plus
        // key that needs no shift (keypad, other layouts).
        let b = vec![(
            jetty_config::parse_chord("alt+shift+plus").expect("valid chord"),
            Action::SplitRight,
        )];
        let alt_shift = Modifiers::ALT | Modifiers::SHIFT;
        assert_eq!(
            match_action(&b, Key::Equals, LOGICAL, alt_shift),
            Some(Action::SplitRight)
        );
        assert_eq!(
            match_action(&b, Key::Plus, LOGICAL, alt_shift),
            Some(Action::SplitRight)
        );
        assert_eq!(
            match_action(&b, Key::Plus, LOGICAL, Modifiers::ALT),
            Some(Action::SplitRight)
        );
    }

    #[test]
    fn equals_stands_for_plus_without_shift_only_if_the_chord_has_none() {
        let mut b = default_bindings();
        b.push((
            jetty_config::parse_chord("alt+shift+plus").expect("valid chord"),
            Action::SplitRight,
        ));
        // Alt+= is not Alt+Shift+plus: it goes to the shell.
        assert_eq!(match_action(&b, Key::Equals, LOGICAL, Modifiers::ALT), None);
        // Ctrl+plus needs no shift, so Ctrl+= still grows the font.
        assert_eq!(
            match_action(&b, Key::Equals, LOGICAL, Modifiers::CTRL),
            Some(Action::FontBigger)
        );
    }

    #[test]
    fn ctrl_comma_opens_the_settings() {
        let b = default_bindings();
        assert_eq!(
            match_action(&b, Key::Comma, LOGICAL, Modifiers::CTRL),
            Some(Action::OpenSettings)
        );
        assert_eq!(match_action(&b, Key::Comma, LOGICAL, CTRL_SHIFT), None);
    }

    #[test]
    fn minus_requires_the_exact_shift_state() {
        let b = default_bindings();
        assert_eq!(
            match_action(&b, Key::Minus, LOGICAL, Modifiers::CTRL),
            Some(Action::FontSmaller)
        );
        assert_eq!(match_action(&b, Key::Minus, LOGICAL, CTRL_SHIFT), None);
        assert_eq!(match_action(&b, Key::Minus, LOGICAL, Modifiers::ALT), None);
    }

    #[test]
    fn user_bindings_with_function_and_named_keys_match() {
        let chord = |s: &str| jetty_config::parse_chord(s).expect("valid chord");
        let b = vec![
            (chord("f5"), Action::Copy),
            (chord("f12"), Action::Paste),
            (chord("ctrl+space"), Action::SelectAll),
            (chord("alt+enter"), Action::NewTab),
            (chord("ctrl+insert"), Action::Copy),
            (chord("shift+insert"), Action::Paste),
            (chord("alt+9"), Action::NextTab),
            (chord("ctrl+home"), Action::ScrollPageUp),
        ];
        assert_eq!(
            match_action(&b, Key::F5, LOGICAL, Modifiers::NONE),
            Some(Action::Copy)
        );
        assert_eq!(
            match_action(&b, Key::F12, LOGICAL, Modifiers::NONE),
            Some(Action::Paste)
        );
        assert_eq!(
            match_action(&b, Key::Space, LOGICAL, Modifiers::CTRL),
            Some(Action::SelectAll)
        );
        assert_eq!(
            match_action(&b, Key::Enter, LOGICAL, Modifiers::ALT),
            Some(Action::NewTab)
        );
        assert_eq!(
            match_action(&b, Key::Insert, LOGICAL, Modifiers::CTRL),
            Some(Action::Copy)
        );
        assert_eq!(
            match_action(&b, Key::Insert, LOGICAL, Modifiers::SHIFT),
            Some(Action::Paste)
        );
        assert_eq!(
            match_action(&b, Key::Num9, LOGICAL, Modifiers::ALT),
            Some(Action::NextTab)
        );
        assert_eq!(
            match_action(&b, Key::Home, LOGICAL, Modifiers::CTRL),
            Some(Action::ScrollPageUp)
        );
        assert_eq!(match_action(&b, Key::F6, LOGICAL, Modifiers::NONE), None);
    }

    /// Digit chords name the key's position, as US prints it: Ctrl+Shift+1
    /// is `!` on US, `1` on AZERTY's shifted digit row, and Ctrl+Alt+6 is
    /// `-` on AZERTY.
    #[test]
    fn digit_chords_match_the_physical_key_first() {
        let b = default_bindings();
        let ctrl_alt = Modifiers::CTRL | Modifiers::ALT;
        let chord = |s: &str| jetty_config::parse_chord(s).expect("valid chord");
        // AZERTY: the 6 key types `-`; Ctrl+Alt on it is still tab 6.
        assert_eq!(
            match_action(&b, Key::Minus, Some(Key::Num6), ctrl_alt),
            Some(Action::GoToTab6)
        );
        // AZERTY: the 3 key types `"`, the 4 key `'`.
        assert_eq!(
            match_action(&b, Key::Quote, Some(Key::Num3), ctrl_alt),
            Some(Action::GoToTab3)
        );
        // US: Ctrl+Shift+1 arrives as `!`.
        let user = vec![(chord("ctrl+shift+1"), Action::NewTab)];
        assert_eq!(
            match_action(&user, Key::Exclamationmark, Some(Key::Num1), CTRL_SHIFT),
            Some(Action::NewTab)
        );
        // QWERTZ: Shift+7 is `/`.
        let user = vec![(chord("ctrl+shift+7"), Action::NewTab)];
        assert_eq!(
            match_action(&user, Key::Slash, Some(Key::Num7), CTRL_SHIFT),
            Some(Action::NewTab)
        );
        // The shift state still has to match.
        assert_eq!(
            match_action(&user, Key::Num7, Some(Key::Num7), Modifiers::CTRL),
            None
        );
        // AZERTY Ctrl+6 (the `-` key): a ctrl+6 chord takes it first, else
        // the logical key still matches ctrl+minus.
        assert_eq!(
            match_action(&b, Key::Minus, Some(Key::Num6), Modifiers::CTRL),
            Some(Action::FontSmaller)
        );
        let mut both = default_bindings();
        both.push((chord("ctrl+6"), Action::NewTab));
        assert_eq!(
            match_action(&both, Key::Minus, Some(Key::Num6), Modifiers::CTRL),
            Some(Action::NewTab)
        );
        // A digit typed from another position (a layout that puts digits
        // elsewhere) still matches by its logical key.
        assert_eq!(
            match_action(&b, Key::Num0, Some(Key::P), Modifiers::CTRL),
            Some(Action::FontReset)
        );
    }

    /// Letters follow the layout: Dvorak's `t` is on QWERTY's `k`.
    #[test]
    fn letter_chords_match_the_logical_key_only() {
        let b = default_bindings();
        assert_eq!(
            match_action(&b, Key::T, Some(Key::K), CTRL_SHIFT),
            Some(Action::NewTab)
        );
        assert_eq!(match_action(&b, Key::K, Some(Key::T), CTRL_SHIFT), None);
    }

    #[test]
    fn empty_bindings_match_nothing() {
        assert_eq!(match_action(&[], Key::T, LOGICAL, CTRL_SHIFT), None);
    }
}
