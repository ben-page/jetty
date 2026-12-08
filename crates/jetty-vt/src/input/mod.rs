//! Host input to bytes: what a key, paste, focus change or mouse event sends to the program.
//!
//! The functions read the terminal's modes and append to `out`; they never change state.

mod key;
mod keymap;
mod legacy;
mod mouse;
mod mouse_report;
mod paste;
mod seq;

pub use key::{Key, KeyEvent, KeyKind, Modifiers, NamedKey};
pub use mouse::{MouseButton, MouseEvent, MouseKind};

use crate::grid::ScreenKind;
use crate::state::{DecMode, KittyFlags, Modes};

/// Appends the bytes `event` sends.
pub(crate) fn encode_key(modes: &Modes, _kitty: KittyFlags, event: &KeyEvent, out: &mut Vec<u8>) {
    if event.kind != KeyKind::Release {
        legacy::encode(modes, event, out);
    }
}

/// Appends the bytes pasting `text` sends.
pub(crate) fn encode_paste(modes: &Modes, text: &str, out: &mut Vec<u8>) {
    paste::encode(modes, text, out);
}

/// Appends the bytes a focus change sends, if focus reporting is on.
pub(crate) fn encode_focus(modes: &Modes, focused: bool, out: &mut Vec<u8>) {
    if modes.dec(DecMode::FocusEvents) {
        seq::push_csi(out);
        out.push(if focused { b'I' } else { b'O' });
    }
}

/// Appends the bytes a mouse event sends; `screen` decides alternate scroll.
#[expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "the contract takes a reference"
)]
pub(crate) fn encode_mouse(
    modes: &Modes,
    screen: ScreenKind,
    event: &MouseEvent,
    out: &mut Vec<u8>,
) {
    mouse_report::encode(modes, screen, *event, out);
}

/// Appends the bytes committing `text` with no key sends (an IME commit). Body: plan 05.
pub(crate) fn encode_text(_kitty: KittyFlags, _text: &str, _out: &mut Vec<u8>) {}

#[cfg(test)]
mod tests {
    use super::*;

    fn focus_on() -> Modes {
        let mut modes = Modes::default();
        modes.set_dec(DecMode::FocusEvents, true);
        modes
    }

    fn focus(modes: &Modes, focused: bool) -> Vec<u8> {
        let mut out = Vec::new();
        encode_focus(modes, focused, &mut out);
        out
    }

    #[test]
    fn focus_reports_when_enabled() {
        assert_eq!(focus(&focus_on(), true), b"\x1b[I");
        assert_eq!(focus(&focus_on(), false), b"\x1b[O");
    }

    #[test]
    fn focus_is_silent_when_off() {
        assert_eq!(focus(&Modes::default(), true), Vec::<u8>::new());
        assert_eq!(focus(&Modes::default(), false), Vec::<u8>::new());
    }

    #[test]
    fn encoders_append_and_keep_existing_bytes() {
        let mut out = b"x".to_vec();
        encode_focus(&focus_on(), true, &mut out);
        assert_eq!(out, b"x\x1b[I");
    }
}
