//! Matching key presses against the configured shortcut bindings.

use egui::{Key, Modifiers};
use jetty_config::{Action, Chord};

/// The action bound to this key press, if any.
///
/// Modifiers must match exactly, except for `plus` chords (see
/// `chord_matches`): they match egui's `Plus` key with or without Shift, and
/// its `Equals` key ignoring Shift only when the chord itself has none (so
/// Ctrl+= grows the font, but Alt+= is not Alt+Shift+plus). Ctrl is `mods.ctrl`; on Linux and
/// Windows egui's `command` is the same key, and the Mac Command key is not
/// used for bindings.
#[must_use]
pub fn match_action(bindings: &[(Chord, Action)], key: Key, mods: Modifiers) -> Option<Action> {
    bindings
        .iter()
        .find(|(chord, _)| chord_matches(chord, key, mods))
        .map(|(_, action)| *action)
}

/// A "plus" chord matches the plus key whatever the shift state (it needs
/// shift on some layouts, not on others or the keypad), and the `=` key (plus
/// unshifted on a US layout): ignoring shift there too when the chord has no
/// shift (Ctrl+= is Ctrl+plus), requiring it when the chord does (Alt+= is
/// not Alt+Shift+plus). Every other chord matches its shift state exactly.
pub(crate) fn chord_matches(chord: &Chord, key: Key, mods: Modifiers) -> bool {
    let shift_ok = if chord.key == "plus" {
        match key {
            Key::Plus => true,
            Key::Equals => !chord.shift || mods.shift,
            _ => return false,
        }
    } else {
        key_name(key) == Some(chord.key.as_str()) && chord.shift == mods.shift
    };
    shift_ok && chord.ctrl == mods.ctrl && chord.alt == mods.alt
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

    const CTRL_SHIFT: Modifiers = Modifiers {
        ctrl: true,
        shift: true,
        command: true,
        ..Modifiers::NONE
    };

    #[test]
    fn shortcuts_match_defaults() {
        let b = default_bindings();
        assert_eq!(match_action(&b, Key::T, CTRL_SHIFT), Some(Action::NewTab));
        // Plain Ctrl+T belongs to the shell.
        assert_eq!(match_action(&b, Key::T, Modifiers::CTRL), None);
        assert_eq!(
            match_action(&b, Key::Tab, Modifiers::CTRL),
            Some(Action::NextTab)
        );
        assert_eq!(
            match_action(&b, Key::Tab, CTRL_SHIFT),
            Some(Action::PrevTab)
        );
        assert_eq!(
            match_action(&b, Key::PageUp, Modifiers::SHIFT),
            Some(Action::ScrollPageUp)
        );
        assert_eq!(
            match_action(&b, Key::ArrowLeft, Modifiers::ALT),
            Some(Action::FocusLeft)
        );
        assert_eq!(
            match_action(&b, Key::Num0, Modifiers::CTRL),
            Some(Action::FontReset)
        );
        // Alt+Shift+arrow splits that way; the arrow means the same direction
        // as Alt+arrow focus.
        let alt_shift = Modifiers::ALT | Modifiers::SHIFT;
        assert_eq!(
            match_action(&b, Key::ArrowRight, alt_shift),
            Some(Action::SplitRight)
        );
        assert_eq!(
            match_action(&b, Key::ArrowDown, alt_shift),
            Some(Action::SplitDown)
        );
        // Left and up have no split (new panes open right or below).
        assert_eq!(match_action(&b, Key::ArrowLeft, alt_shift), None);
        assert_eq!(match_action(&b, Key::ArrowUp, alt_shift), None);
    }

    #[test]
    fn modifiers_must_match_exactly() {
        let b = default_bindings();
        let ctrl_alt_shift = Modifiers {
            alt: true,
            ..CTRL_SHIFT
        };
        assert_eq!(match_action(&b, Key::T, ctrl_alt_shift), None);
        assert_eq!(match_action(&b, Key::T, Modifiers::NONE), None);
        assert_eq!(match_action(&b, Key::ArrowLeft, Modifiers::NONE), None);
        assert_eq!(match_action(&b, Key::PageUp, Modifiers::NONE), None);
    }

    #[test]
    fn plus_matches_plus_or_equals_and_ignores_shift() {
        let b = default_bindings();
        // Ctrl+= and Ctrl+Shift+= (the plus key on a US layout) both grow the font.
        for key in [Key::Plus, Key::Equals] {
            assert_eq!(
                match_action(&b, key, Modifiers::CTRL),
                Some(Action::FontBigger)
            );
            assert_eq!(match_action(&b, key, CTRL_SHIFT), Some(Action::FontBigger));
        }
        // A user chord alt+shift+plus matches Shift+= on a US layout, or a plus
        // key that needs no shift (keypad, other layouts).
        let b = vec![(
            jetty_config::parse_chord("alt+shift+plus").expect("valid chord"),
            Action::SplitRight,
        )];
        let alt_shift = Modifiers::ALT | Modifiers::SHIFT;
        assert_eq!(
            match_action(&b, Key::Equals, alt_shift),
            Some(Action::SplitRight)
        );
        assert_eq!(
            match_action(&b, Key::Plus, alt_shift),
            Some(Action::SplitRight)
        );
        assert_eq!(
            match_action(&b, Key::Plus, Modifiers::ALT),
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
        assert_eq!(match_action(&b, Key::Equals, Modifiers::ALT), None);
        // Ctrl+plus needs no shift, so Ctrl+= still grows the font.
        assert_eq!(
            match_action(&b, Key::Equals, Modifiers::CTRL),
            Some(Action::FontBigger)
        );
    }

    #[test]
    fn ctrl_comma_opens_the_settings() {
        let b = default_bindings();
        assert_eq!(
            match_action(&b, Key::Comma, Modifiers::CTRL),
            Some(Action::OpenSettings)
        );
        assert_eq!(match_action(&b, Key::Comma, CTRL_SHIFT), None);
    }

    #[test]
    fn minus_requires_the_exact_shift_state() {
        let b = default_bindings();
        assert_eq!(
            match_action(&b, Key::Minus, Modifiers::CTRL),
            Some(Action::FontSmaller)
        );
        assert_eq!(match_action(&b, Key::Minus, CTRL_SHIFT), None);
        assert_eq!(match_action(&b, Key::Minus, Modifiers::ALT), None);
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
            match_action(&b, Key::F5, Modifiers::NONE),
            Some(Action::Copy)
        );
        assert_eq!(
            match_action(&b, Key::F12, Modifiers::NONE),
            Some(Action::Paste)
        );
        assert_eq!(
            match_action(&b, Key::Space, Modifiers::CTRL),
            Some(Action::SelectAll)
        );
        assert_eq!(
            match_action(&b, Key::Enter, Modifiers::ALT),
            Some(Action::NewTab)
        );
        assert_eq!(
            match_action(&b, Key::Insert, Modifiers::CTRL),
            Some(Action::Copy)
        );
        assert_eq!(
            match_action(&b, Key::Insert, Modifiers::SHIFT),
            Some(Action::Paste)
        );
        assert_eq!(
            match_action(&b, Key::Num9, Modifiers::ALT),
            Some(Action::NextTab)
        );
        assert_eq!(
            match_action(&b, Key::Home, Modifiers::CTRL),
            Some(Action::ScrollPageUp)
        );
        assert_eq!(match_action(&b, Key::F6, Modifiers::NONE), None);
    }

    #[test]
    fn empty_bindings_match_nothing() {
        assert_eq!(match_action(&[], Key::T, CTRL_SHIFT), None);
    }
}
