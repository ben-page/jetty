//! What each named key is: its class, its legacy xterm form and its kitty form.

use super::{Modifiers, NamedKey};

/// How one named key is encoded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct NamedSpec {
    /// What kind of key it is.
    pub(super) class: KeyClass,
    /// How xterm sends it with no kitty flags.
    pub(super) legacy: LegacyForm,
    /// How the kitty protocol writes it.
    pub(super) kitty: KittyForm,
}

/// The kind of a named key; the kitty protocol treats the kinds differently.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum KeyClass {
    /// Cursor, editing, function, `PrintScreen`, `Pause`, `Menu`, media and volume keys.
    Functional,
    /// Every `Kp*` key.
    Keypad,
    /// A modifier key, with the modifier bit it sets (none for the ISO level shifts).
    Modifier(Modifiers),
    /// `CapsLock`, `ScrollLock` and `NumLock`.
    Lock,
    /// `Escape`.
    Escape,
    /// `Enter`.
    Enter,
    /// `Tab`.
    Tab,
    /// `Backspace`.
    Backspace,
}

/// How xterm sends a named key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum LegacyForm {
    /// `CSI X`, `SS3 X` under DECCKM, `CSI 1 ; p X` with modifiers.
    Cursor(u8),
    /// `SS3 X`, `CSI 1 ; p X` with modifiers (F1 to F4).
    Pf(u8),
    /// `CSI n ~`, `CSI n ; p ~` with modifiers.
    Tilde(u16),
    /// Under DECKPAM `SS3 app` (`SS3 p app` with modifiers); otherwise the `text` byte.
    Keypad { app: u8, text: u8 },
    /// `Escape`, `Enter`, `Tab` and `Backspace`: rules in `legacy`.
    Own,
    /// No legacy encoding: nothing is sent.
    None,
}

/// How the kitty protocol writes a named key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum KittyForm {
    /// `CSI [1 ; m] X`.
    Letter(u8),
    /// `CSI n [; m] ~`.
    Tilde(u16),
    /// `CSI code [; m] u`.
    Code(u32),
}

const fn spec(class: KeyClass, legacy: LegacyForm, kitty: KittyForm) -> NamedSpec {
    NamedSpec {
        class,
        legacy,
        kitty,
    }
}

const fn functional(legacy: LegacyForm, kitty: KittyForm) -> NamedSpec {
    spec(KeyClass::Functional, legacy, kitty)
}

/// A key with no legacy form, written `CSI code u` by the kitty protocol.
const fn code_only(class: KeyClass, code: u32) -> NamedSpec {
    spec(class, LegacyForm::None, KittyForm::Code(code))
}

const fn keypad(app: u8, text: u8, code: u32) -> NamedSpec {
    spec(
        KeyClass::Keypad,
        LegacyForm::Keypad { app, text },
        KittyForm::Code(code),
    )
}

/// A keypad navigation key: the legacy form of the key it acts as, the kitty form of its own code.
const fn keypad_nav(legacy: LegacyForm, kitty: KittyForm) -> NamedSpec {
    spec(KeyClass::Keypad, legacy, kitty)
}

const fn modifier(bit: Modifiers, code: u32) -> NamedSpec {
    code_only(KeyClass::Modifier(bit), code)
}

const fn cursor(legacy: u8) -> NamedSpec {
    functional(LegacyForm::Cursor(legacy), KittyForm::Letter(legacy))
}

const fn pf(letter: u8) -> NamedSpec {
    functional(LegacyForm::Pf(letter), KittyForm::Letter(letter))
}

const fn editing(n: u16) -> NamedSpec {
    functional(LegacyForm::Tilde(n), KittyForm::Tilde(n))
}

const fn own(class: KeyClass, code: u32) -> NamedSpec {
    spec(class, LegacyForm::Own, KittyForm::Code(code))
}

/// F5 to F12 as `CSI n ~`.
const F5_TO_F12: [u16; 8] = [15, 17, 18, 19, 20, 21, 23, 24];
/// F13 to F20 as `CSI n ~`.
const F13_TO_F20: [u16; 8] = [25, 26, 28, 29, 31, 32, 33, 34];
/// The kitty code of F13.
const KITTY_F13: u32 = 57_376;

/// The spec of `key`; `None` only for `F(n)` outside 1 to 35.
pub(super) fn named(key: NamedKey) -> Option<NamedSpec> {
    use KeyClass as C;
    use LegacyForm as L;
    use NamedKey as K;

    Some(match key {
        K::Up => cursor(b'A'),
        K::Down => cursor(b'B'),
        K::Right => cursor(b'C'),
        K::Left => cursor(b'D'),
        K::Home => cursor(b'H'),
        K::End => cursor(b'F'),
        K::Insert => editing(2),
        K::Delete => editing(3),
        K::PageUp => editing(5),
        K::PageDown => editing(6),
        K::F(1) => pf(b'P'),
        K::F(2) => pf(b'Q'),
        K::F(4) => pf(b'S'),
        K::F(3) => functional(L::Pf(b'R'), KittyForm::Tilde(13)),
        K::F(n @ 5..=12) => editing(F5_TO_F12[usize::from(n - 5)]),
        K::F(n @ 13..=20) => functional(
            L::Tilde(F13_TO_F20[usize::from(n - 13)]),
            KittyForm::Code(KITTY_F13 + u32::from(n - 13)),
        ),
        K::F(n @ 21..=35) => functional(
            L::Tilde(42 + u16::from(n - 21)),
            KittyForm::Code(KITTY_F13 + u32::from(n - 13)),
        ),
        K::F(_) => return None,
        K::Menu => functional(L::Tilde(29), KittyForm::Code(57_363)),
        K::PrintScreen => code_only(C::Functional, 57_361),
        K::Pause => code_only(C::Functional, 57_362),
        K::MediaPlay => code_only(C::Functional, 57_428),
        K::MediaPause => code_only(C::Functional, 57_429),
        K::MediaPlayPause => code_only(C::Functional, 57_430),
        K::MediaReverse => code_only(C::Functional, 57_431),
        K::MediaStop => code_only(C::Functional, 57_432),
        K::MediaFastForward => code_only(C::Functional, 57_433),
        K::MediaRewind => code_only(C::Functional, 57_434),
        K::MediaTrackNext => code_only(C::Functional, 57_435),
        K::MediaTrackPrevious => code_only(C::Functional, 57_436),
        K::MediaRecord => code_only(C::Functional, 57_437),
        K::LowerVolume => code_only(C::Functional, 57_438),
        K::RaiseVolume => code_only(C::Functional, 57_439),
        K::MuteVolume => code_only(C::Functional, 57_440),
        K::CapsLock => code_only(C::Lock, 57_358),
        K::ScrollLock => code_only(C::Lock, 57_359),
        K::NumLock => code_only(C::Lock, 57_360),
        K::LeftShift => modifier(Modifiers::SHIFT, 57_441),
        K::LeftControl => modifier(Modifiers::CTRL, 57_442),
        K::LeftAlt => modifier(Modifiers::ALT, 57_443),
        K::LeftSuper => modifier(Modifiers::SUPER, 57_444),
        K::LeftHyper => modifier(Modifiers::HYPER, 57_445),
        K::LeftMeta => modifier(Modifiers::META, 57_446),
        K::RightShift => modifier(Modifiers::SHIFT, 57_447),
        K::RightControl => modifier(Modifiers::CTRL, 57_448),
        K::RightAlt => modifier(Modifiers::ALT, 57_449),
        K::RightSuper => modifier(Modifiers::SUPER, 57_450),
        K::RightHyper => modifier(Modifiers::HYPER, 57_451),
        K::RightMeta => modifier(Modifiers::META, 57_452),
        K::IsoLevel3Shift => modifier(Modifiers::empty(), 57_453),
        K::IsoLevel5Shift => modifier(Modifiers::empty(), 57_454),
        K::Kp0 => keypad(b'p', b'0', 57_399),
        K::Kp1 => keypad(b'q', b'1', 57_400),
        K::Kp2 => keypad(b'r', b'2', 57_401),
        K::Kp3 => keypad(b's', b'3', 57_402),
        K::Kp4 => keypad(b't', b'4', 57_403),
        K::Kp5 => keypad(b'u', b'5', 57_404),
        K::Kp6 => keypad(b'v', b'6', 57_405),
        K::Kp7 => keypad(b'w', b'7', 57_406),
        K::Kp8 => keypad(b'x', b'8', 57_407),
        K::Kp9 => keypad(b'y', b'9', 57_408),
        K::KpDecimal => keypad(b'n', b'.', 57_409),
        K::KpDivide => keypad(b'o', b'/', 57_410),
        K::KpMultiply => keypad(b'j', b'*', 57_411),
        K::KpSubtract => keypad(b'm', b'-', 57_412),
        K::KpAdd => keypad(b'k', b'+', 57_413),
        K::KpEnter => keypad(b'M', b'\r', 57_414),
        K::KpEqual => keypad(b'X', b'=', 57_415),
        K::KpSeparator => keypad(b'l', b',', 57_416),
        K::KpLeft => keypad_nav(L::Cursor(b'D'), KittyForm::Code(57_417)),
        K::KpRight => keypad_nav(L::Cursor(b'C'), KittyForm::Code(57_418)),
        K::KpUp => keypad_nav(L::Cursor(b'A'), KittyForm::Code(57_419)),
        K::KpDown => keypad_nav(L::Cursor(b'B'), KittyForm::Code(57_420)),
        K::KpPageUp => keypad_nav(L::Tilde(5), KittyForm::Code(57_421)),
        K::KpPageDown => keypad_nav(L::Tilde(6), KittyForm::Code(57_422)),
        K::KpHome => keypad_nav(L::Cursor(b'H'), KittyForm::Code(57_423)),
        K::KpEnd => keypad_nav(L::Cursor(b'F'), KittyForm::Code(57_424)),
        K::KpInsert => keypad_nav(L::Tilde(2), KittyForm::Code(57_425)),
        K::KpDelete => keypad_nav(L::Tilde(3), KittyForm::Code(57_426)),
        K::KpBegin => keypad_nav(L::Cursor(b'E'), KittyForm::Letter(b'E')),
        K::Escape => own(C::Escape, 27),
        K::Enter => own(C::Enter, 13),
        K::Tab => own(C::Tab, 9),
        K::Backspace => own(C::Backspace, 127),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec_of(key: NamedKey) -> NamedSpec {
        named(key).unwrap_or_else(|| panic!("{key:?} has no spec"))
    }

    fn assert_row(keys: &[NamedKey], class: KeyClass, legacy: &[LegacyForm], kitty: &[KittyForm]) {
        assert_eq!(keys.len(), legacy.len());
        assert_eq!(keys.len(), kitty.len());
        for (i, &key) in keys.iter().enumerate() {
            assert_eq!(
                spec_of(key),
                NamedSpec {
                    class,
                    legacy: legacy[i],
                    kitty: kitty[i]
                },
                "{key:?}"
            );
        }
    }

    fn cursors(letters: &[u8]) -> Vec<LegacyForm> {
        letters.iter().map(|&l| LegacyForm::Cursor(l)).collect()
    }

    fn letters(letters: &[u8]) -> Vec<KittyForm> {
        letters.iter().map(|&l| KittyForm::Letter(l)).collect()
    }

    fn tildes(ns: &[u16]) -> (Vec<LegacyForm>, Vec<KittyForm>) {
        (
            ns.iter().map(|&n| LegacyForm::Tilde(n)).collect(),
            ns.iter().map(|&n| KittyForm::Tilde(n)).collect(),
        )
    }

    fn codes(range: std::ops::RangeInclusive<u32>) -> Vec<KittyForm> {
        range.map(KittyForm::Code).collect()
    }

    fn nones(n: usize) -> Vec<LegacyForm> {
        vec![LegacyForm::None; n]
    }

    fn f_keys(range: std::ops::RangeInclusive<u8>) -> Vec<NamedKey> {
        range.map(NamedKey::F).collect()
    }

    #[test]
    fn cursor_and_editing_rows() {
        use KeyClass::Functional;
        use NamedKey as K;

        assert_row(
            &[K::Up, K::Down, K::Right, K::Left, K::Home, K::End],
            Functional,
            &cursors(b"ABCDHF"),
            &letters(b"ABCDHF"),
        );
        let (legacy, kitty) = tildes(&[2, 3, 5, 6]);
        assert_row(
            &[K::Insert, K::Delete, K::PageUp, K::PageDown],
            Functional,
            &legacy,
            &kitty,
        );
    }

    #[test]
    fn function_key_rows() {
        use KeyClass::Functional;
        use NamedKey as K;

        assert_row(
            &[K::F(1), K::F(2), K::F(4)],
            Functional,
            &b"PQS".map(LegacyForm::Pf),
            &letters(b"PQS"),
        );
        assert_row(
            &[K::F(3)],
            Functional,
            &[LegacyForm::Pf(b'R')],
            &[KittyForm::Tilde(13)],
        );
        let (legacy, kitty) = tildes(&[15, 17, 18, 19, 20, 21, 23, 24]);
        assert_row(&f_keys(5..=12), Functional, &legacy, &kitty);
        let legacy: Vec<_> = [25, 26, 28, 29, 31, 32, 33, 34]
            .map(LegacyForm::Tilde)
            .to_vec();
        assert_row(
            &f_keys(13..=20),
            Functional,
            &legacy,
            &codes(57_376..=57_383),
        );
        let legacy: Vec<_> = (42..=56).map(LegacyForm::Tilde).collect();
        assert_row(
            &f_keys(21..=35),
            Functional,
            &legacy,
            &codes(57_384..=57_398),
        );
        assert_row(
            &[K::Menu],
            Functional,
            &[LegacyForm::Tilde(29)],
            &[KittyForm::Code(57_363)],
        );
    }

    #[test]
    fn keys_with_only_a_kitty_form_rows() {
        use KeyClass::{Functional, Lock};
        use NamedKey as K;

        assert_row(
            &[K::PrintScreen, K::Pause],
            Functional,
            &nones(2),
            &codes(57_361..=57_362),
        );
        let media = [
            K::MediaPlay,
            K::MediaPause,
            K::MediaPlayPause,
            K::MediaReverse,
            K::MediaStop,
            K::MediaFastForward,
            K::MediaRewind,
            K::MediaTrackNext,
            K::MediaTrackPrevious,
            K::MediaRecord,
        ];
        assert_row(&media, Functional, &nones(10), &codes(57_428..=57_437));
        assert_row(
            &[K::LowerVolume, K::RaiseVolume, K::MuteVolume],
            Functional,
            &nones(3),
            &codes(57_438..=57_440),
        );
        assert_row(
            &[K::CapsLock, K::ScrollLock, K::NumLock],
            Lock,
            &nones(3),
            &codes(57_358..=57_360),
        );
        let bits = [
            Modifiers::SHIFT,
            Modifiers::CTRL,
            Modifiers::ALT,
            Modifiers::SUPER,
            Modifiers::HYPER,
            Modifiers::META,
        ];
        let left = [
            K::LeftShift,
            K::LeftControl,
            K::LeftAlt,
            K::LeftSuper,
            K::LeftHyper,
            K::LeftMeta,
        ];
        let right = [
            K::RightShift,
            K::RightControl,
            K::RightAlt,
            K::RightSuper,
            K::RightHyper,
            K::RightMeta,
        ];
        for (side, first) in [(left, 57_441), (right, 57_447)] {
            for (i, key) in side.into_iter().enumerate() {
                assert_row(
                    &[key],
                    KeyClass::Modifier(bits[i]),
                    &nones(1),
                    &[KittyForm::Code(first + u32::try_from(i).unwrap())],
                );
            }
        }
        for (key, code) in [(K::IsoLevel3Shift, 57_453), (K::IsoLevel5Shift, 57_454)] {
            assert_row(
                &[key],
                KeyClass::Modifier(Modifiers::empty()),
                &nones(1),
                &[KittyForm::Code(code)],
            );
        }
    }

    #[test]
    fn keypad_rows() {
        use KeyClass::Keypad;
        use NamedKey as K;

        let digits = [
            K::Kp0,
            K::Kp1,
            K::Kp2,
            K::Kp3,
            K::Kp4,
            K::Kp5,
            K::Kp6,
            K::Kp7,
            K::Kp8,
            K::Kp9,
        ];
        let digit_legacy: Vec<_> = (0..10u8)
            .map(|i| LegacyForm::Keypad {
                app: b'p' + i,
                text: b'0' + i,
            })
            .collect();
        assert_row(&digits, Keypad, &digit_legacy, &codes(57_399..=57_408));
        let operators = [
            K::KpDecimal,
            K::KpDivide,
            K::KpMultiply,
            K::KpSubtract,
            K::KpAdd,
            K::KpEnter,
            K::KpEqual,
            K::KpSeparator,
        ];
        let operator_legacy: Vec<_> = [
            (b'n', b'.'),
            (b'o', b'/'),
            (b'j', b'*'),
            (b'm', b'-'),
            (b'k', b'+'),
            (b'M', b'\r'),
            (b'X', b'='),
            (b'l', b','),
        ]
        .map(|(app, text)| LegacyForm::Keypad { app, text })
        .to_vec();
        assert_row(
            &operators,
            Keypad,
            &operator_legacy,
            &codes(57_409..=57_416),
        );
        assert_row(
            &[K::KpLeft, K::KpRight, K::KpUp, K::KpDown],
            Keypad,
            &cursors(b"DCAB"),
            &codes(57_417..=57_420),
        );
        let (legacy, _) = tildes(&[5, 6]);
        assert_row(
            &[K::KpPageUp, K::KpPageDown],
            Keypad,
            &legacy,
            &codes(57_421..=57_422),
        );
        assert_row(
            &[K::KpHome, K::KpEnd],
            Keypad,
            &cursors(b"HF"),
            &codes(57_423..=57_424),
        );
        let (legacy, _) = tildes(&[2, 3]);
        assert_row(
            &[K::KpInsert, K::KpDelete],
            Keypad,
            &legacy,
            &codes(57_425..=57_426),
        );
        assert_row(&[K::KpBegin], Keypad, &cursors(b"E"), &letters(b"E"));
        for (key, class, code) in [
            (K::Escape, KeyClass::Escape, 27),
            (K::Enter, KeyClass::Enter, 13),
            (K::Tab, KeyClass::Tab, 9),
            (K::Backspace, KeyClass::Backspace, 127),
        ] {
            assert_row(&[key], class, &[LegacyForm::Own], &[KittyForm::Code(code)]);
        }
    }

    #[test]
    fn every_key_but_out_of_range_f_keys_has_a_spec() {
        for &(key, _) in NamedKey::FIXED {
            assert!(named(key).is_some(), "{key:?}");
        }
        for n in 1..=35 {
            assert!(named(NamedKey::F(n)).is_some(), "F({n})");
        }
    }

    #[test]
    fn f_keys_outside_1_to_35_have_no_spec() {
        for n in [0, 36, 255] {
            assert_eq!(named(NamedKey::F(n)), None, "F({n})");
        }
    }
}
