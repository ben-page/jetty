//! The key tap port: what the platform knows about keys the toolkit drops (keypad keys, and the Super, Hyper, Meta
//! and lock modifiers). The types name no toolkit, wire or engine; an adapter fills them in, the client maps them on.

#[cfg(any(test, feature = "conformance"))]
pub(crate) mod conformance;

/// The most records one `drain` may append; an adapter caps what the compositor sends before it queues.
pub const MAX_KEY_RECORDS: usize = 64;

/// A set of modifier keys, with kitty's bit values.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct KeyMods(u8);

impl KeyMods {
    /// No modifier.
    pub const EMPTY: Self = Self(0);
    /// Shift.
    pub const SHIFT: Self = Self(1);
    /// Alt.
    pub const ALT: Self = Self(2);
    /// Control.
    pub const CTRL: Self = Self(4);
    /// Super (the logo key).
    pub const SUPER: Self = Self(8);
    /// Hyper.
    pub const HYPER: Self = Self(16);
    /// Meta.
    pub const META: Self = Self(32);
    /// Caps Lock is on.
    pub const CAPS_LOCK: Self = Self(64);
    /// Num Lock is on.
    pub const NUM_LOCK: Self = Self(128);

    /// The kitty bit set.
    #[must_use]
    pub const fn bits(self) -> u8 {
        self.0
    }

    /// Every modifier in `self` or `other`.
    #[must_use]
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// Whether every modifier in `other` is in `self`.
    #[must_use]
    pub const fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }
}

/// A key on the numeric keypad, as the platform names it (`Kp*` on the wire).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[allow(missing_docs)] // The variants are the keys' names.
pub enum KeypadKey {
    Kp0,
    Kp1,
    Kp2,
    Kp3,
    Kp4,
    Kp5,
    Kp6,
    Kp7,
    Kp8,
    Kp9,
    Decimal,
    Divide,
    Multiply,
    Subtract,
    Add,
    Enter,
    Equal,
    Separator,
    Left,
    Right,
    Up,
    Down,
    PageUp,
    PageDown,
    Home,
    End,
    Insert,
    Delete,
    Begin,
}

impl KeypadKey {
    /// Every keypad key, once.
    pub const ALL: [Self; 29] = [
        Self::Kp0,
        Self::Kp1,
        Self::Kp2,
        Self::Kp3,
        Self::Kp4,
        Self::Kp5,
        Self::Kp6,
        Self::Kp7,
        Self::Kp8,
        Self::Kp9,
        Self::Decimal,
        Self::Divide,
        Self::Multiply,
        Self::Subtract,
        Self::Add,
        Self::Enter,
        Self::Equal,
        Self::Separator,
        Self::Left,
        Self::Right,
        Self::Up,
        Self::Down,
        Self::PageUp,
        Self::PageDown,
        Self::Home,
        Self::End,
        Self::Insert,
        Self::Delete,
        Self::Begin,
    ];
}

/// Whether a key went down or came up.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum KeyAction {
    /// The key went down (or repeated).
    Press,
    /// The key came up.
    Release,
}

/// One keypad key event.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct KeyRecord {
    /// The key.
    pub key: KeypadKey,
    /// Down or up.
    pub action: KeyAction,
    /// An opaque platform key code; it pairs a release with its press.
    pub code: u32,
    /// The modifiers held when the event happened.
    pub mods: KeyMods,
}

/// A source of the key events the toolkit drops.
///
/// Contract: `drain` appends records to `out` in arrival order (it never clears or reads `out`'s existing records),
/// and never blocks or touches the OS; a second `drain` with nothing new appends nothing. `mods_now` is `None` while
/// the platform cannot tell, and a `drain` does not change it. Neither method requires `Send`.
pub trait KeyTap {
    /// Appends the records that arrived since the last call, oldest first. Never blocks and never touches the OS.
    fn drain(&mut self, out: &mut Vec<KeyRecord>);
    /// The modifiers held now, or `None` while the platform cannot tell.
    fn mods_now(&self) -> Option<KeyMods>;
}

/// A tap for a platform with no source: it drains nothing and cannot tell the modifiers.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoKeyTap;

impl KeyTap for NoKeyTap {
    fn drain(&mut self, _out: &mut Vec<KeyRecord>) {}

    fn mods_now(&self) -> Option<KeyMods> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::conformance::key_tap_conformance;

    #[test]
    fn key_mods_use_the_kitty_bit_values() {
        assert_eq!(KeyMods::SHIFT.bits(), 1);
        assert_eq!(KeyMods::ALT.bits(), 2);
        assert_eq!(KeyMods::CTRL.bits(), 4);
        assert_eq!(KeyMods::SUPER.bits(), 8);
        assert_eq!(KeyMods::HYPER.bits(), 16);
        assert_eq!(KeyMods::META.bits(), 32);
        assert_eq!(KeyMods::CAPS_LOCK.bits(), 64);
        assert_eq!(KeyMods::NUM_LOCK.bits(), 128);
        assert_eq!(KeyMods::EMPTY.bits(), 0);
        let both = KeyMods::SHIFT.union(KeyMods::SUPER);
        assert_eq!(both.bits(), 9);
        assert!(both.contains(KeyMods::SHIFT) && both.contains(KeyMods::SUPER));
        assert!(!both.contains(KeyMods::CTRL));
        assert!(!both.contains(KeyMods::SHIFT.union(KeyMods::CTRL)));
        assert!(both.contains(KeyMods::EMPTY));
    }

    #[test]
    fn keypad_keys_are_29_and_distinct() {
        let set: std::collections::HashSet<_> = KeypadKey::ALL.iter().copied().collect();
        assert_eq!(KeypadKey::ALL.len(), 29);
        assert_eq!(set.len(), 29);
    }

    #[test]
    fn no_key_tap_conforms() {
        key_tap_conformance(NoKeyTap, &[]);
        assert_eq!(NoKeyTap.mods_now(), None);
    }

    fn rec(key: KeypadKey, action: KeyAction, code: u32) -> KeyRecord {
        KeyRecord {
            key,
            action,
            code,
            mods: KeyMods::SHIFT,
        }
    }

    fn sample() -> Vec<KeyRecord> {
        vec![
            rec(KeypadKey::Kp1, KeyAction::Press, 87),
            rec(KeypadKey::Kp1, KeyAction::Release, 87),
            rec(KeypadKey::Enter, KeyAction::Press, 104),
        ]
    }

    #[derive(Clone, Copy, PartialEq)]
    enum Flaw {
        None,
        Clears,
        Twice,
        Reverses,
        Repeats,
        MovesMods,
    }

    struct Tap {
        pending: Vec<KeyRecord>,
        flaw: Flaw,
        mods: Option<KeyMods>,
    }

    impl Tap {
        fn new(flaw: Flaw) -> Self {
            Self {
                pending: sample(),
                flaw,
                mods: Some(KeyMods::CTRL),
            }
        }
    }

    impl KeyTap for Tap {
        fn drain(&mut self, out: &mut Vec<KeyRecord>) {
            if self.flaw == Flaw::Clears {
                out.clear();
            }
            let mut got = std::mem::take(&mut self.pending);
            match self.flaw {
                Flaw::Reverses => got.reverse(),
                Flaw::Twice => got.extend(got.clone()),
                Flaw::Repeats => self.pending = got.clone(),
                Flaw::MovesMods => self.mods = None,
                _ => {}
            }
            out.extend(got);
        }

        fn mods_now(&self) -> Option<KeyMods> {
            self.mods
        }
    }

    fn rejects(flaw: Flaw) -> bool {
        std::panic::catch_unwind(|| key_tap_conformance(Tap::new(flaw), &sample())).is_err()
    }

    #[test]
    fn a_correct_tap_conforms() {
        key_tap_conformance(Tap::new(Flaw::None), &sample());
    }

    #[test]
    fn the_suite_rejects_a_tap_that_clears_out() {
        assert!(rejects(Flaw::Clears));
    }

    #[test]
    fn the_suite_rejects_a_tap_that_returns_records_twice() {
        assert!(rejects(Flaw::Twice));
        assert!(rejects(Flaw::Repeats));
    }

    #[test]
    fn the_suite_rejects_a_tap_that_reverses_records() {
        assert!(rejects(Flaw::Reverses));
    }

    #[test]
    fn the_suite_rejects_a_drain_that_changes_mods_now() {
        assert!(rejects(Flaw::MovesMods));
    }
}
