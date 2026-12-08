//! Key events as they cross the wire.
//!
//! These mirror the engine's key types: the client sends what the user pressed and the server's engine decides which
//! bytes the program receives.

use serde::{Deserialize, Serialize};

macro_rules! key_names {
    ($($variant:ident => $name:literal),+ $(,)?) => {
        /// A key with a name rather than a character. Mirrors the engine's named keys, variant for variant and in
        /// the same order.
        #[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
        #[non_exhaustive]
        pub enum KeyName {
            $(#[doc = concat!("The `", $name, "` key.")] $variant,)+
            /// A function key, `F1` to `F35`.
            F(u8),
        }
    };
}

key_names! {
    Escape => "escape", Enter => "enter", Tab => "tab", Backspace => "backspace", Insert => "insert",
    Delete => "delete", Left => "left", Right => "right", Up => "up", Down => "down", PageUp => "page-up",
    PageDown => "page-down", Home => "home", End => "end", CapsLock => "caps-lock", ScrollLock => "scroll-lock",
    NumLock => "num-lock", PrintScreen => "print-screen", Pause => "pause", Menu => "menu", Kp0 => "kp-0",
    Kp1 => "kp-1", Kp2 => "kp-2", Kp3 => "kp-3", Kp4 => "kp-4", Kp5 => "kp-5", Kp6 => "kp-6", Kp7 => "kp-7",
    Kp8 => "kp-8", Kp9 => "kp-9", KpDecimal => "kp-decimal", KpDivide => "kp-divide", KpMultiply => "kp-multiply",
    KpSubtract => "kp-subtract", KpAdd => "kp-add", KpEnter => "kp-enter", KpEqual => "kp-equal",
    KpSeparator => "kp-separator", KpLeft => "kp-left", KpRight => "kp-right", KpUp => "kp-up", KpDown => "kp-down",
    KpPageUp => "kp-page-up", KpPageDown => "kp-page-down", KpHome => "kp-home", KpEnd => "kp-end",
    KpInsert => "kp-insert", KpDelete => "kp-delete", KpBegin => "kp-begin", MediaPlay => "media-play",
    MediaPause => "media-pause", MediaPlayPause => "media-play-pause", MediaReverse => "media-reverse",
    MediaStop => "media-stop", MediaFastForward => "media-fast-forward", MediaRewind => "media-rewind",
    MediaTrackNext => "media-track-next", MediaTrackPrevious => "media-track-previous",
    MediaRecord => "media-record", LowerVolume => "lower-volume", RaiseVolume => "raise-volume",
    MuteVolume => "mute-volume", LeftShift => "left-shift", LeftControl => "left-control", LeftAlt => "left-alt",
    LeftSuper => "left-super", LeftHyper => "left-hyper", LeftMeta => "left-meta", RightShift => "right-shift",
    RightControl => "right-control", RightAlt => "right-alt", RightSuper => "right-super",
    RightHyper => "right-hyper", RightMeta => "right-meta", IsoLevel3Shift => "iso-level3-shift",
    IsoLevel5Shift => "iso-level5-shift",
}

/// A key: a character, or a named key.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum KeyCode {
    /// A character key, unshifted.
    Char(char),
    /// A key with a name.
    Named(KeyName),
}

/// Whether a key went down, repeated or came up.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum KeyKind {
    /// The key went down.
    #[default]
    Press,
    /// The key is held and repeating.
    Repeat,
    /// The key came up.
    Release,
}

/// One key event.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct KeyEvent {
    /// The key.
    pub key: KeyCode,
    /// Modifier bits, as the kitty keyboard protocol numbers them: 1 shift, 2 alt, 4 ctrl, 8 super, 16 hyper,
    /// 32 meta, 64 caps lock, 128 num lock.
    pub mods: u8,
    /// Press, repeat or release.
    pub kind: KeyKind,
    /// The text the key produced (at most `MAX_KEY_TEXT` bytes); empty when it produced none.
    pub text: String,
    /// The character the key produces with shift held, if the client knows it.
    pub shifted: Option<char>,
    /// The character the key has on the standard layout, if the client knows it.
    pub base_layout: Option<char>,
}

impl KeyEvent {
    /// An event of `kind` for `key`, with no modifiers, no text and no layout characters.
    #[must_use]
    pub fn new(key: KeyCode, kind: KeyKind) -> Self {
        Self {
            key,
            mods: 0,
            kind,
            text: String::new(),
            shifted: None,
            base_layout: None,
        }
    }
}
