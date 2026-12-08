//! Host input to bytes: what a key, paste, focus change or mouse event sends to the program.
//!
//! The functions read the terminal's modes and append to `out`; they never change state.

mod key;
mod keymap;
mod kitty;
mod legacy;
mod modify_other_keys;
mod mouse;
mod mouse_report;
mod paste;
mod seq;

pub use key::{Key, KeyEvent, KeyKind, Modifiers, NamedKey};
pub use mouse::{MouseButton, MouseEvent, MouseKind};

use crate::grid::ScreenKind;
use crate::state::{AnsiMode, DecMode, KittyFlags, Modes};

/// Appends the bytes `event` sends.
pub(crate) fn encode_key(modes: &Modes, kitty: KittyFlags, event: &KeyEvent, out: &mut Vec<u8>) {
    let start = out.len();
    if kitty.is_empty() {
        if event.kind != KeyKind::Release
            && !modify_other_keys::encode(modes.modify_other_keys(), event, out)
        {
            legacy::encode(modes, event, out);
        }
    } else if !kitty::encode(kitty, event, out) {
        legacy::encode(modes, event, out);
    }
    if modes.ansi(AnsiMode::Newline) {
        expand_carriage_returns(out, start);
    }
}

/// Turns every CR in `out[from..]` into CR LF, in place (Enter under newline mode).
fn expand_carriage_returns(out: &mut Vec<u8>, from: usize) {
    let carriage_returns: usize = out[from..]
        .iter()
        .map(|&byte| usize::from(byte == b'\r'))
        .sum();
    if carriage_returns == 0 {
        return;
    }
    let mut read = out.len();
    out.resize(read + carriage_returns, 0);
    let mut write = out.len();
    while read > from {
        read -= 1;
        write -= 1;
        if out[read] == b'\r' {
            out[write] = b'\n';
            write -= 1;
            out[write] = b'\r';
        } else {
            out[write] = out[read];
        }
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

/// Appends the bytes committing `text` with no key sends (an IME commit).
pub(crate) fn encode_text(kitty: KittyFlags, text: &str, out: &mut Vec<u8>) {
    kitty::encode_text(kitty, text, out);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::ModifyOtherKeys;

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

    fn lnm() -> Modes {
        let mut modes = Modes::default();
        modes.set_ansi(AnsiMode::Newline, true);
        modes
    }

    fn mok(level: ModifyOtherKeys) -> Modes {
        let mut modes = Modes::default();
        modes.set_modify_other_keys(level);
        modes
    }

    fn key(modes: &Modes, event: &KeyEvent) -> Vec<u8> {
        let mut out = Vec::new();
        encode_key(modes, KittyFlags::empty(), event, &mut out);
        out
    }

    #[test]
    fn modify_other_keys_falls_back_to_legacy() {
        let l2 = mok(ModifyOtherKeys::Level2);
        assert_eq!(key(&l2, &KeyEvent::char('a', "")), b"a");
        assert_eq!(
            key(&l2, &KeyEvent::char('1', "S").shifted('!').text("!")),
            b"!"
        );
        assert_eq!(
            key(&l2, &KeyEvent::named(NamedKey::Backspace, "C")),
            b"\x08"
        );
        assert_eq!(key(&l2, &KeyEvent::named(NamedKey::Tab, "S")), b"\x1b[Z");
        assert_eq!(key(&l2, &KeyEvent::named(NamedKey::Up, "C")), b"\x1b[1;5A");
        let l1 = mok(ModifyOtherKeys::Level1);
        assert_eq!(key(&l1, &KeyEvent::char('a', "C")), b"\x01");
        assert_eq!(
            key(&l1, &KeyEvent::named(NamedKey::Backspace, "A")),
            b"\x1b\x7f"
        );
        let release = KeyEvent::char('a', "C").kind(KeyKind::Release);
        assert_eq!(key(&l1, &release), b"");
        assert_eq!(key(&mok(ModifyOtherKeys::Level2), &release), b"");
    }

    #[test]
    fn newline_mode_sends_cr_lf() {
        let lnm = lnm();
        assert_eq!(key(&lnm, &KeyEvent::named(NamedKey::Enter, "")), b"\r\n");
        assert_eq!(
            key(&lnm, &KeyEvent::named(NamedKey::Enter, "A")),
            b"\x1b\r\n"
        );
        assert_eq!(key(&lnm, &KeyEvent::char('m', "C")), b"\r\n");
        assert_eq!(key(&lnm, &KeyEvent::named(NamedKey::KpEnter, "")), b"\r\n");
        assert_eq!(key(&lnm, &KeyEvent::named(NamedKey::Up, "")), b"\x1b[A");
        assert_eq!(key(&lnm, &KeyEvent::char('a', "")), b"a");
        assert_eq!(
            key(&Modes::default(), &KeyEvent::named(NamedKey::Enter, "")),
            b"\r"
        );
    }

    #[test]
    fn newline_mode_leaves_earlier_bytes_alone() {
        let mut out = b"\r".to_vec();
        encode_key(
            &lnm(),
            KittyFlags::empty(),
            &KeyEvent::named(NamedKey::Enter, ""),
            &mut out,
        );
        assert_eq!(out, b"\r\r\n");
    }
}
