//! Host input to bytes: what a key, paste, focus change or mouse event sends to the program.
//!
//! The functions read the terminal's modes and append to `out`; they never change state.

mod key;
mod mouse;

pub use key::{Key, KeyEvent, KeyKind, Modifiers, NamedKey};
pub use mouse::{MouseButton, MouseEvent, MouseKind};

use crate::grid::ScreenKind;
use crate::state::{KittyFlags, Modes};

/// Appends the bytes `event` sends. Body: plan 05.
pub(crate) fn encode_key(
    _modes: &Modes,
    _kitty: KittyFlags,
    _event: &KeyEvent,
    _out: &mut Vec<u8>,
) {
}

/// Appends the bytes pasting `text` sends. Body: plan 05.
pub(crate) fn encode_paste(_modes: &Modes, _text: &str, _out: &mut Vec<u8>) {}

/// Appends the bytes a focus change sends, if focus reporting is on. Body: plan 05.
pub(crate) fn encode_focus(_modes: &Modes, _focused: bool, _out: &mut Vec<u8>) {}

/// Appends the bytes a mouse event sends; `screen` decides alternate scroll. Body: plan 05.
#[expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "the contract takes a reference"
)]
pub(crate) fn encode_mouse(
    _modes: &Modes,
    _screen: ScreenKind,
    _event: &MouseEvent,
    _out: &mut Vec<u8>,
) {
}

/// Appends the bytes committing `text` with no key sends (an IME commit). Body: plan 05.
pub(crate) fn encode_text(_kitty: KittyFlags, _text: &str, _out: &mut Vec<u8>) {}
