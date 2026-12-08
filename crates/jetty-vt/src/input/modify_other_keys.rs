//! xterm's `modifyOtherKeys`: `CSI 27 ; p ; k ~` for modified keys that the legacy encoding cannot tell apart.

use super::keymap::{self, KeyClass};
use super::legacy::{chord_char, ctrl_byte, modifier_param};
use super::seq::{push_csi, push_decimal};
use super::{Key, KeyEvent, Modifiers};
use crate::state::ModifyOtherKeys;

/// The modifiers `modifyOtherKeys` looks at.
const REPORTED_MODIFIERS: Modifiers = Modifiers::SHIFT
    .union(Modifiers::ALT)
    .union(Modifiers::CTRL);

/// Writes `CSI 27 ; p ; k ~` and returns true when `level` reports `event`; returns false (writing nothing) for
/// `Off`, for keys other than `Key::Char`, Escape, Enter, Tab and Backspace, and where the level keeps the legacy
/// form.
#[must_use]
pub(super) fn encode(level: ModifyOtherKeys, event: &KeyEvent, out: &mut Vec<u8>) -> bool {
    let Some(param) = modifier_param(event.mods) else {
        return false;
    };
    let Some(code) = reported_code(level, event) else {
        return false;
    };
    push_csi(out);
    out.extend_from_slice(b"27;");
    push_decimal(out, param);
    out.push(b';');
    push_decimal(out, code);
    out.push(b'~');
    true
}

/// The key code `CSI 27 ; p ; k ~` carries, if `level` reports `event`.
fn reported_code(level: ModifyOtherKeys, event: &KeyEvent) -> Option<u32> {
    if level == ModifyOtherKeys::Off {
        return None;
    }
    let held = Modifiers::from_bits_truncate(event.mods.bits() & REPORTED_MODIFIERS.bits());
    let alt = held.contains(Modifiers::ALT);
    let ctrl = held.contains(Modifiers::CTRL);
    let shift_alone = held == Modifiers::SHIFT;
    let level2 = level == ModifyOtherKeys::Level2;
    match event.key {
        Key::Char(c) => {
            let typed = chord_char(event)?;
            let reported = if level2 {
                alt || ctrl || (shift_alone && (c.is_lowercase() || typed == c))
            } else {
                alt || (ctrl && ctrl_byte(typed).is_none())
            };
            reported.then_some(u32::from(typed))
        }
        Key::Named(key) => match keymap::named(key)?.class {
            KeyClass::Escape => (level2 || alt).then_some(27),
            KeyClass::Enter => Some(13),
            KeyClass::Tab => {
                let reported = if level2 {
                    !shift_alone
                } else {
                    !held.contains(Modifiers::SHIFT)
                };
                reported.then_some(9)
            }
            KeyClass::Backspace => {
                (level2 && held != Modifiers::CTRL).then_some(if ctrl { 8 } else { 127 })
            }
            _ => None,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::NamedKey;

    /// Each vector's expected bytes; empty means "not reported".
    fn check(level: ModifyOtherKeys, vectors: Vec<(KeyEvent, &str)>) {
        for (event, expected) in vectors {
            let mut out = Vec::new();
            let reported = encode(level, &event, &mut out);
            assert_eq!(
                String::from_utf8_lossy(&out),
                expected,
                "{event:?} -> {expected:?}"
            );
            assert_eq!(reported, !expected.is_empty(), "{event:?}");
        }
    }

    #[test]
    fn level_2() {
        check(
            ModifyOtherKeys::Level2,
            vec![
                (KeyEvent::char('a', "C"), "\x1b[27;5;97~"),
                (KeyEvent::char('a', "S"), "\x1b[27;2;65~"),
                (KeyEvent::char('a', "SC"), "\x1b[27;6;65~"),
                (KeyEvent::char('a', "A"), "\x1b[27;3;97~"),
                (KeyEvent::char('a', "SAC"), "\x1b[27;8;65~"),
                (KeyEvent::char('a', ""), ""),
                (KeyEvent::char('1', "S").shifted('!'), ""),
                (KeyEvent::char('1', "C"), "\x1b[27;5;49~"),
                (KeyEvent::char('1', "SC").shifted('!'), "\x1b[27;6;33~"),
                (KeyEvent::char('2', "C"), "\x1b[27;5;50~"),
                (KeyEvent::char('2', "SC").shifted('@'), "\x1b[27;6;64~"),
                (KeyEvent::char(',', "SA").shifted('<'), "\x1b[27;4;60~"),
                (KeyEvent::char(' ', "S"), "\x1b[27;2;32~"),
                (KeyEvent::char(' ', "C"), "\x1b[27;5;32~"),
                (KeyEvent::char('a', "U"), ""),
            ],
        );
    }

    #[test]
    fn level_2_escape_enter_tab_backspace() {
        check(
            ModifyOtherKeys::Level2,
            vec![
                (KeyEvent::named(NamedKey::Escape, "S"), "\x1b[27;2;27~"),
                (KeyEvent::named(NamedKey::Escape, "C"), "\x1b[27;5;27~"),
                (KeyEvent::named(NamedKey::Enter, "S"), "\x1b[27;2;13~"),
                (KeyEvent::named(NamedKey::Enter, "C"), "\x1b[27;5;13~"),
                (KeyEvent::named(NamedKey::Tab, "S"), ""),
                (KeyEvent::named(NamedKey::Tab, "C"), "\x1b[27;5;9~"),
                (KeyEvent::named(NamedKey::Tab, "SC"), "\x1b[27;6;9~"),
                (KeyEvent::named(NamedKey::Backspace, "C"), ""),
                (KeyEvent::named(NamedKey::Backspace, "S"), "\x1b[27;2;127~"),
                (KeyEvent::named(NamedKey::Backspace, "A"), "\x1b[27;3;127~"),
                (KeyEvent::named(NamedKey::Backspace, "SC"), "\x1b[27;6;8~"),
                (KeyEvent::named(NamedKey::Escape, ""), ""),
            ],
        );
    }

    #[test]
    fn level_1() {
        check(
            ModifyOtherKeys::Level1,
            vec![
                (KeyEvent::char('a', "C"), ""),
                (KeyEvent::char('a', "SC").shifted('A'), ""),
                (KeyEvent::char('a', "S"), ""),
                (KeyEvent::char('a', "A"), "\x1b[27;3;97~"),
                (KeyEvent::char('a', "SA"), "\x1b[27;4;65~"),
                (KeyEvent::char('a', "AC"), "\x1b[27;7;97~"),
                (KeyEvent::char('1', "C"), "\x1b[27;5;49~"),
                (KeyEvent::char('1', "SC").shifted('!'), "\x1b[27;6;33~"),
                (KeyEvent::char('2', "C"), ""),
                (KeyEvent::char('2', "SC").shifted('@'), ""),
                (KeyEvent::char(';', "C"), "\x1b[27;5;59~"),
                (KeyEvent::char('/', "C"), ""),
                (KeyEvent::char(' ', "C"), ""),
                (KeyEvent::char(' ', "A"), "\x1b[27;3;32~"),
                (KeyEvent::char(' ', "S"), ""),
                (KeyEvent::named(NamedKey::Escape, "C"), ""),
                (KeyEvent::named(NamedKey::Escape, "A"), "\x1b[27;3;27~"),
                (KeyEvent::named(NamedKey::Enter, "S"), "\x1b[27;2;13~"),
                (KeyEvent::named(NamedKey::Enter, "C"), "\x1b[27;5;13~"),
                (KeyEvent::named(NamedKey::Tab, "S"), ""),
                (KeyEvent::named(NamedKey::Tab, "A"), "\x1b[27;3;9~"),
                (KeyEvent::named(NamedKey::Tab, "C"), "\x1b[27;5;9~"),
                (KeyEvent::named(NamedKey::Backspace, "A"), ""),
            ],
        );
    }

    #[test]
    fn off_and_named_keys_are_never_reported() {
        check(ModifyOtherKeys::Off, vec![(KeyEvent::char('a', "C"), "")]);
        check(
            ModifyOtherKeys::Level2,
            vec![
                (KeyEvent::named(NamedKey::Up, "C"), ""),
                (KeyEvent::named(NamedKey::F(5), "S"), ""),
                (KeyEvent::named(NamedKey::Kp5, "C"), ""),
            ],
        );
    }
}
