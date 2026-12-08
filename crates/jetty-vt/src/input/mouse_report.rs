//! Mouse reports: which events a tracking level reports, and how the three encodings write them.

use super::seq::{push_csi, push_decimal, push_ss3};
use super::{Modifiers, MouseButton, MouseEvent, MouseKind};
use crate::grid::ScreenKind;
use crate::state::{DecMode, Modes, MouseEncoding, MouseTracking};

const SHIFT_BITS: u32 = 4;
const ALT_BITS: u32 = 8;
const CTRL_BITS: u32 = 16;
const MOTION_BITS: u32 = 32;
/// The code that says "no button": a release outside SGR, and a move with nothing held.
const NO_BUTTON: u32 = 3;
/// The offset that keeps every report byte printable.
const OFFSET: u32 = 32;

/// Appends the report `event` sends under the tracking and encoding in `modes`, or the cursor key a wheel press
/// becomes under alternate scroll, or nothing.
pub(super) fn encode(modes: &Modes, screen: ScreenKind, event: MouseEvent, out: &mut Vec<u8>) {
    let tracking = modes.mouse_tracking();
    if tracking == MouseTracking::Off {
        alternate_scroll(modes, screen, event, out);
    } else if reported(tracking, event) {
        write_report(modes, tracking, event, out);
    }
}

fn write_report(modes: &Modes, tracking: MouseTracking, event: MouseEvent, out: &mut Vec<u8>) {
    let encoding = modes.mouse_encoding();
    let code = button_code(tracking, encoding, event);
    let col = u32::from(event.col);
    let row = u32::from(event.row);
    match encoding {
        MouseEncoding::Default => write_default(code, col, row, out),
        MouseEncoding::Utf8 => write_utf8(code, col, row, out),
        MouseEncoding::Sgr => write_sgr(code, col, row, event.kind, out),
    }
}

/// Whether `tracking` reports `event`.
fn reported(tracking: MouseTracking, event: MouseEvent) -> bool {
    let held = matches!(
        event.button,
        MouseButton::Left
            | MouseButton::Middle
            | MouseButton::Right
            | MouseButton::Back
            | MouseButton::Forward
    );
    match (tracking, event.kind) {
        (MouseTracking::Off, _) | (MouseTracking::Click, MouseKind::Move) => false,
        (MouseTracking::X10, kind) => {
            kind == MouseKind::Press
                && matches!(
                    event.button,
                    MouseButton::Left | MouseButton::Middle | MouseButton::Right
                )
        }
        (_, MouseKind::Press) => held || is_wheel(event.button),
        (_, MouseKind::Release) | (MouseTracking::Drag, MouseKind::Move) => held,
        (MouseTracking::Motion, MouseKind::Move) => held || event.button == MouseButton::None,
    }
}

fn is_wheel(button: MouseButton) -> bool {
    matches!(
        button,
        MouseButton::WheelUp
            | MouseButton::WheelDown
            | MouseButton::WheelLeft
            | MouseButton::WheelRight
    )
}

/// The event code before the encoding's offset: button, motion and modifier bits. Only [`reported`] events reach it.
fn button_code(tracking: MouseTracking, encoding: MouseEncoding, event: MouseEvent) -> u32 {
    let mut code = if event.kind == MouseKind::Release && encoding != MouseEncoding::Sgr {
        NO_BUTTON
    } else {
        match event.button {
            MouseButton::Left => 0,
            MouseButton::Middle => 1,
            MouseButton::Right => 2,
            MouseButton::None => NO_BUTTON,
            MouseButton::WheelUp => 64,
            MouseButton::WheelDown => 65,
            MouseButton::WheelLeft => 66,
            MouseButton::WheelRight => 67,
            MouseButton::Back => 128,
            MouseButton::Forward => 129,
        }
    };
    if event.kind == MouseKind::Move {
        code += MOTION_BITS;
    }
    if tracking != MouseTracking::X10 {
        code += modifier_bits(event.mods);
    }
    code
}

fn modifier_bits(mods: Modifiers) -> u32 {
    let mut bits = 0;
    if mods.contains(Modifiers::SHIFT) {
        bits += SHIFT_BITS;
    }
    if mods.contains(Modifiers::ALT) || mods.contains(Modifiers::META) {
        bits += ALT_BITS;
    }
    if mods.contains(Modifiers::CTRL) {
        bits += CTRL_BITS;
    }
    bits
}

/// `CSI M`, then the code and the 1-based coordinates as single bytes; a value past 255 is sent as `0x00`.
fn write_default(code: u32, col: u32, row: u32, out: &mut Vec<u8>) {
    push_csi(out);
    out.push(b'M');
    for value in [OFFSET + code, OFFSET + col + 1, OFFSET + row + 1] {
        out.push(u8::try_from(value).unwrap_or(0));
    }
}

/// `CSI M`, then the code and the coordinates as UTF-8 characters; a coordinate past 2047 is sent as `0x00`.
fn write_utf8(code: u32, col: u32, row: u32, out: &mut Vec<u8>) {
    push_csi(out);
    out.push(b'M');
    for value in [OFFSET + code, OFFSET + col + 1, OFFSET + row + 1] {
        match char::from_u32(value).filter(|_| value <= 0x7FF) {
            Some(c) => out.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes()),
            None => out.push(0),
        }
    }
}

/// `CSI < code ; x ; y M`, ending in `m` for a release.
fn write_sgr(code: u32, col: u32, row: u32, kind: MouseKind, out: &mut Vec<u8>) {
    push_csi(out);
    out.push(b'<');
    push_decimal(out, code);
    out.push(b';');
    push_decimal(out, col + 1);
    out.push(b';');
    push_decimal(out, row + 1);
    out.push(if kind == MouseKind::Release {
        b'm'
    } else {
        b'M'
    });
}

/// With tracking off, 1007 set and the alternate screen shown, a wheel press sends the cursor key for its direction
/// (one per press).
fn alternate_scroll(modes: &Modes, screen: ScreenKind, event: MouseEvent, out: &mut Vec<u8>) {
    if screen != ScreenKind::Alternate
        || !modes.dec(DecMode::AlternateScroll)
        || event.kind != MouseKind::Press
    {
        return;
    }
    let key = match event.button {
        MouseButton::WheelUp => b'A',
        MouseButton::WheelDown => b'B',
        _ => return,
    };
    if modes.dec(DecMode::CursorKeys) {
        push_ss3(out);
    } else {
        push_csi(out);
    }
    out.push(key);
}

#[cfg(test)]
mod tests {
    use super::*;
    use MouseButton as B;
    use MouseKind::{Move, Press, Release};

    fn m(kind: MouseKind, button: MouseButton, row: u16, col: u16, mods: Modifiers) -> MouseEvent {
        MouseEvent {
            kind,
            button,
            row,
            col,
            mods,
        }
    }

    fn modes(tracking: Option<DecMode>, encoding: Option<DecMode>) -> Modes {
        let mut modes = Modes::default();
        for mode in tracking.into_iter().chain(encoding) {
            modes.set_dec(mode, true);
        }
        modes
    }

    fn click() -> Modes {
        modes(Some(DecMode::MouseClick), None)
    }

    fn sent(modes: &Modes, screen: ScreenKind, event: MouseEvent) -> Vec<u8> {
        let mut out = Vec::new();
        encode(modes, screen, event, &mut out);
        out
    }

    fn report(modes: &Modes, event: MouseEvent) -> Vec<u8> {
        sent(modes, ScreenKind::Primary, event)
    }

    const NONE: Modifiers = Modifiers::empty();
    const NOTHING: &[u8] = b"";

    #[test]
    fn tracking_off_reports_nothing() {
        let off = Modes::default();
        for kind in [Press, Release, Move] {
            assert_eq!(report(&off, m(kind, B::Left, 0, 0, NONE)), NOTHING);
        }
    }

    #[test]
    fn x10_reports_presses_without_modifiers() {
        let x10 = modes(Some(DecMode::MouseX10), None);
        assert_eq!(
            report(&x10, m(Press, B::Left, 2, 4, Modifiers::CTRL)),
            b"\x1b[M %#"
        );
        assert_eq!(report(&x10, m(Press, B::Right, 2, 4, NONE)), b"\x1b[M\"%#");
        for event in [
            m(Release, B::Left, 2, 4, NONE),
            m(Move, B::Left, 2, 4, NONE),
            m(Press, B::WheelUp, 2, 4, NONE),
            m(Press, B::Back, 2, 4, NONE),
        ] {
            assert_eq!(report(&x10, event), NOTHING);
        }
    }

    #[test]
    fn click_reports_press_and_release() {
        assert_eq!(
            report(&click(), m(Press, B::Left, 0, 0, NONE)),
            b"\x1b[M !!"
        );
        assert_eq!(
            report(&click(), m(Release, B::Left, 0, 0, NONE)),
            b"\x1b[M#!!"
        );
        assert_eq!(report(&click(), m(Move, B::Left, 0, 0, NONE)), NOTHING);
    }

    #[test]
    fn modifiers_add_to_the_code() {
        let shift_ctrl = Modifiers::SHIFT | Modifiers::CTRL;
        assert_eq!(
            report(&click(), m(Press, B::Right, 0, 1, shift_ctrl)),
            b"\x1b[M6\"!"
        );
        assert_eq!(
            report(&click(), m(Press, B::Middle, 0, 0, Modifiers::ALT)),
            b"\x1b[M)!!"
        );
        let alt_meta = Modifiers::ALT | Modifiers::META;
        assert_eq!(
            report(&click(), m(Press, B::Middle, 0, 0, alt_meta)),
            b"\x1b[M)!!"
        );
        assert_eq!(
            report(&click(), m(Press, B::Left, 0, 0, Modifiers::SUPER)),
            b"\x1b[M !!"
        );
    }

    #[test]
    fn wheel_and_extra_buttons() {
        let at = |kind, button| report(&click(), m(kind, button, 0, 0, NONE));
        assert_eq!(at(Press, B::WheelUp), b"\x1b[M`!!");
        assert_eq!(at(Press, B::WheelDown), b"\x1b[Ma!!");
        assert_eq!(at(Press, B::WheelLeft), b"\x1b[Mb!!");
        assert_eq!(at(Press, B::WheelRight), b"\x1b[Mc!!");
        assert_eq!(at(Release, B::WheelUp), NOTHING);
        assert_eq!(at(Press, B::Back), b"\x1b[M\xa0!!");
        assert_eq!(at(Press, B::Forward), b"\x1b[M\xa1!!");
        assert_eq!(at(Release, B::Back), b"\x1b[M#!!");
    }

    #[test]
    fn drag_reports_motion_with_a_button_held() {
        let drag = modes(Some(DecMode::MouseDrag), None);
        let at = |button| report(&drag, m(Move, button, 0, 3, NONE));
        assert_eq!(at(B::None), NOTHING);
        assert_eq!(at(B::Left), b"\x1b[M@$!");
        assert_eq!(at(B::Right), b"\x1b[MB$!");
        assert_eq!(at(B::WheelUp), NOTHING);
    }

    #[test]
    fn motion_reports_bare_motion() {
        let motion = modes(Some(DecMode::MouseMotion), None);
        assert_eq!(report(&motion, m(Move, B::None, 0, 0, NONE)), b"\x1b[MC!!");
        assert_eq!(
            report(&motion, m(Move, B::None, 0, 0, Modifiers::SHIFT)),
            b"\x1b[MG!!"
        );
    }

    #[test]
    fn default_encoding_limit_and_past_end() {
        let press = |row, col| report(&click(), m(Press, B::Left, row, col, NONE));
        assert_eq!(press(0, 222), b"\x1b[M \xff!");
        assert_eq!(press(0, 223), b"\x1b[M \x00!");
        assert_eq!(press(1, 400), b"\x1b[M \x00\"");
        assert_eq!(press(222, 0), b"\x1b[M !\xff");
        assert_eq!(press(u16::MAX, u16::MAX), b"\x1b[M \x00\x00");
    }

    #[test]
    fn utf8_encoding_limits() {
        let utf8 = modes(Some(DecMode::MouseClick), Some(DecMode::MouseUtf8));
        let press = |row, col| report(&utf8, m(Press, B::Left, row, col, NONE));
        assert_eq!(press(0, 94), b"\x1b[M \x7f!");
        assert_eq!(press(0, 95), b"\x1b[M \xc2\x80!");
        assert_eq!(press(0, 250), b"\x1b[M \xc4\x9b!");
        assert_eq!(press(0, 2014), b"\x1b[M \xdf\xbf!");
        assert_eq!(press(0, 2015), b"\x1b[M \x00!");
        assert_eq!(press(u16::MAX, 0), b"\x1b[M !\x00");
    }

    #[test]
    fn utf8_encoding_of_large_button_codes() {
        let utf8 = modes(Some(DecMode::MouseClick), Some(DecMode::MouseUtf8));
        assert_eq!(
            report(&utf8, m(Press, B::Back, 0, 0, NONE)),
            b"\x1b[M\xc2\xa0!!"
        );
        let drag = modes(Some(DecMode::MouseDrag), Some(DecMode::MouseUtf8));
        assert_eq!(
            report(&drag, m(Move, B::Forward, 0, 0, NONE)),
            b"\x1b[M\xc3\x81!!"
        );
    }

    #[test]
    fn sgr_keeps_the_released_button() {
        let sgr = modes(Some(DecMode::MouseClick), Some(DecMode::MouseSgr));
        let shift = Modifiers::SHIFT;
        assert_eq!(
            report(&sgr, m(Press, B::Middle, 4, 9, shift)),
            b"\x1b[<5;10;5M"
        );
        assert_eq!(
            report(&sgr, m(Release, B::Middle, 4, 9, shift)),
            b"\x1b[<5;10;5m"
        );
        assert_eq!(
            report(&sgr, m(Press, B::Back, 0, 0, NONE)),
            b"\x1b[<128;1;1M"
        );
        assert_eq!(
            report(&sgr, m(Release, B::Back, 0, 0, NONE)),
            b"\x1b[<128;1;1m"
        );
        assert_eq!(
            report(&sgr, m(Press, B::WheelDown, 0, 0, NONE)),
            b"\x1b[<65;1;1M"
        );
        assert_eq!(report(&sgr, m(Release, B::WheelDown, 0, 0, NONE)), NOTHING);
    }

    #[test]
    fn sgr_motion() {
        let sgr = modes(Some(DecMode::MouseMotion), Some(DecMode::MouseSgr));
        assert_eq!(report(&sgr, m(Move, B::None, 1, 1, NONE)), b"\x1b[<35;2;2M");
        assert_eq!(
            report(&sgr, m(Move, B::Left, 1, 1, Modifiers::ALT)),
            b"\x1b[<40;2;2M"
        );
    }

    #[test]
    fn sgr_coordinates_at_u16_max() {
        let sgr = modes(Some(DecMode::MouseClick), Some(DecMode::MouseSgr));
        assert_eq!(
            report(&sgr, m(Press, B::Left, u16::MAX, u16::MAX, NONE)),
            b"\x1b[<0;65536;65536M"
        );
    }

    #[test]
    fn sgr_in_x10_mode() {
        let sgr = modes(Some(DecMode::MouseX10), Some(DecMode::MouseSgr));
        assert_eq!(
            report(&sgr, m(Press, B::Left, 0, 0, Modifiers::CTRL)),
            b"\x1b[<0;1;1M"
        );
        assert_eq!(report(&sgr, m(Release, B::Left, 0, 0, NONE)), NOTHING);
    }

    #[test]
    fn none_button_presses_are_dropped() {
        let motion = modes(Some(DecMode::MouseMotion), None);
        assert_eq!(report(&motion, m(Press, B::None, 0, 0, NONE)), NOTHING);
        assert_eq!(report(&motion, m(Release, B::None, 0, 0, NONE)), NOTHING);
    }

    #[test]
    fn alternate_scroll_sends_cursor_keys() {
        let wheel = |modes: &Modes, kind, button| {
            sent(modes, ScreenKind::Alternate, m(kind, button, 0, 0, NONE))
        };
        let default = Modes::default();
        assert_eq!(wheel(&default, Press, B::WheelUp), b"\x1b[A");
        assert_eq!(wheel(&default, Press, B::WheelDown), b"\x1b[B");
        assert_eq!(wheel(&default, Release, B::WheelUp), NOTHING);
        assert_eq!(wheel(&default, Press, B::Left), NOTHING);
        assert_eq!(wheel(&default, Press, B::WheelLeft), NOTHING);
        let mut application = Modes::default();
        application.set_dec(DecMode::CursorKeys, true);
        assert_eq!(wheel(&application, Press, B::WheelUp), b"\x1bOA");
    }

    #[test]
    fn alternate_scroll_needs_the_alternate_screen_and_no_tracking() {
        let up = m(Press, B::WheelUp, 0, 0, NONE);
        assert_eq!(sent(&Modes::default(), ScreenKind::Primary, up), NOTHING);
        let mut reset = Modes::default();
        reset.set_dec(DecMode::AlternateScroll, false);
        assert_eq!(sent(&reset, ScreenKind::Alternate, up), NOTHING);
        assert_eq!(sent(&click(), ScreenKind::Alternate, up), b"\x1b[M`!!");
    }
}
