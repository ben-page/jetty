//! Keyboard input types.

use std::borrow::Cow;

/// A key press, repeat or release as the host reports it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyEvent {
    /// The key.
    pub key: Key,
    /// The modifiers held.
    pub mods: Modifiers,
    /// Whether this is a press, a repeat or a release.
    pub kind: KeyKind,
    /// The committed text the key produces; empty if none.
    pub text: String,
    /// Kitty: the key with shift applied.
    pub shifted: Option<char>,
    /// Kitty: the key at this position in the PC-101 US layout.
    pub base_layout: Option<char>,
}

/// A key: a character, or a named key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    /// A character key, unshifted.
    Char(char),
    /// A key with a name instead of a character.
    Named(NamedKey),
}

/// Whether a key went down, repeated or came up.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum KeyKind {
    /// The key went down.
    #[default]
    Press,
    /// The key is held and repeating.
    Repeat,
    /// The key came up.
    Release,
}

flags! {
    /// Modifier keys, with the bit values of the kitty keyboard protocol.
    pub struct Modifiers(u8) {
        /// Shift.
        SHIFT = 1,
        /// Alt.
        ALT = 2,
        /// Control.
        CTRL = 4,
        /// Super.
        SUPER = 8,
        /// Hyper.
        HYPER = 16,
        /// Meta.
        META = 32,
        /// Caps lock is on.
        CAPS_LOCK = 64,
        /// Num lock is on.
        NUM_LOCK = 128,
    }
}

/// Declares [`NamedKey`] with every fixed key's kebab-case name, so the enum and the name table cannot disagree.
macro_rules! named_keys {
    ($($variant:ident => $name:literal),+ $(,)?) => {
        /// A key that has a name rather than a character.
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        #[non_exhaustive]
        pub enum NamedKey {
            $(#[doc = concat!("The `", $name, "` key.")] $variant,)+
            /// A function key, `F1` to `F35`.
            F(u8),
        }

        impl NamedKey {
            /// Every key but the function keys, with its name.
            const FIXED: &[(NamedKey, &str)] = &[$((NamedKey::$variant, $name)),+];
        }
    };
}

named_keys! {
    Escape => "escape", Enter => "enter", Tab => "tab", Backspace => "backspace", Insert => "insert",
    Delete => "delete", Left => "left", Right => "right", Up => "up", Down => "down", PageUp => "page-up",
    PageDown => "page-down", Home => "home", End => "end", CapsLock => "caps-lock",
    ScrollLock => "scroll-lock", NumLock => "num-lock", PrintScreen => "print-screen", Pause => "pause",
    Menu => "menu",
    Kp0 => "kp-0", Kp1 => "kp-1", Kp2 => "kp-2", Kp3 => "kp-3", Kp4 => "kp-4", Kp5 => "kp-5",
    Kp6 => "kp-6", Kp7 => "kp-7", Kp8 => "kp-8", Kp9 => "kp-9", KpDecimal => "kp-decimal",
    KpDivide => "kp-divide", KpMultiply => "kp-multiply", KpSubtract => "kp-subtract", KpAdd => "kp-add",
    KpEnter => "kp-enter", KpEqual => "kp-equal", KpSeparator => "kp-separator", KpLeft => "kp-left",
    KpRight => "kp-right", KpUp => "kp-up", KpDown => "kp-down", KpPageUp => "kp-page-up",
    KpPageDown => "kp-page-down", KpHome => "kp-home", KpEnd => "kp-end", KpInsert => "kp-insert",
    KpDelete => "kp-delete", KpBegin => "kp-begin",
    MediaPlay => "media-play", MediaPause => "media-pause", MediaPlayPause => "media-play-pause",
    MediaReverse => "media-reverse", MediaStop => "media-stop", MediaFastForward => "media-fast-forward",
    MediaRewind => "media-rewind", MediaTrackNext => "media-track-next",
    MediaTrackPrevious => "media-track-previous", MediaRecord => "media-record",
    LowerVolume => "lower-volume", RaiseVolume => "raise-volume", MuteVolume => "mute-volume",
    LeftShift => "left-shift", LeftControl => "left-control", LeftAlt => "left-alt",
    LeftSuper => "left-super", LeftHyper => "left-hyper", LeftMeta => "left-meta",
    RightShift => "right-shift", RightControl => "right-control", RightAlt => "right-alt",
    RightSuper => "right-super", RightHyper => "right-hyper", RightMeta => "right-meta",
    IsoLevel3Shift => "iso-level3-shift", IsoLevel5Shift => "iso-level5-shift",
}

/// The function keys that have a name: `f1` to `f35`.
const FUNCTION_KEYS: std::ops::RangeInclusive<u8> = 1..=35;

impl NamedKey {
    /// The key's kebab-case name: `page-up`, `kp-0`, `f5`.
    #[must_use]
    pub fn name(self) -> Cow<'static, str> {
        match self {
            Self::F(n) => Cow::Owned(format!("f{n}")),
            fixed => Cow::Borrowed(
                Self::FIXED
                    .iter()
                    .find_map(|&(key, name)| (key == fixed).then_some(name))
                    .unwrap_or_default(),
            ),
        }
    }

    /// The key called `name`, if there is one. The inverse of [`NamedKey::name`] for `f1` to `f35` and every fixed
    /// key.
    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        if let Some(digits) = name.strip_prefix('f')
            && !digits.is_empty()
            && !digits.starts_with('0')
            && digits.bytes().all(|byte| byte.is_ascii_digit())
        {
            let n = digits.parse::<u8>().ok()?;
            return FUNCTION_KEYS.contains(&n).then_some(Self::F(n));
        }
        Self::FIXED
            .iter()
            .find_map(|&(key, fixed)| (fixed == name).then_some(key))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn named_key_names_round_trip() {
        let keys = NamedKey::FIXED
            .iter()
            .map(|&(key, _)| key)
            .chain([NamedKey::F(1), NamedKey::F(35)]);
        for key in keys {
            assert_eq!(NamedKey::from_name(&key.name()), Some(key), "{key:?}");
        }
        assert_eq!(NamedKey::PageUp.name(), "page-up");
        assert_eq!(NamedKey::F(5).name(), "f5");
        assert_eq!(NamedKey::from_name("kp-0"), Some(NamedKey::Kp0));
        for unknown in ["f0", "f36", "f", "f05", "f+5", "hyperspace", ""] {
            assert_eq!(NamedKey::from_name(unknown), None, "{unknown:?}");
        }
    }
}
