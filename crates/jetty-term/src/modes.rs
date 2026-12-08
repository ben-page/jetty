//! Mode, cursor and mouse-report translation between rio-vt and the protocol.

use jetty_protocol::{CursorShape, Modes, MouseEvent, MouseKind, MouseMode};
use rio_vt::ansi::CursorShape as RioShape;
use rio_vt::crosswords::Mode as TermMode;

/// Largest coordinate the legacy X10 encoding can express (`32 + 223 = 255`).
const X10_MAX_COORD: u16 = 223;
/// Button value meaning "no button" in motion reports.
const NO_BUTTON: u8 = 3;

pub(crate) fn modes_of(m: TermMode) -> Modes {
    let mut out = Modes::default();
    out.app_cursor = m.contains(TermMode::APP_CURSOR);
    out.app_keypad = m.contains(TermMode::APP_KEYPAD);
    out.bracketed_paste = m.contains(TermMode::BRACKETED_PASTE);
    out.alt_screen = m.contains(TermMode::ALT_SCREEN);
    out.mouse = mouse_mode(m);
    out.sgr_mouse = m.contains(TermMode::SGR_MOUSE);
    out.focus_events = m.contains(TermMode::FOCUS_IN_OUT);
    out
}

/// `MOUSE_REPORT_X10` (mode 9) is left unmapped: Jetty never knew mode 9 (alacritty did not
/// parse it), so a program setting it still gets no reports.
fn mouse_mode(m: TermMode) -> MouseMode {
    if m.contains(TermMode::MOUSE_MOTION) {
        MouseMode::Motion
    } else if m.contains(TermMode::MOUSE_DRAG) {
        MouseMode::Drag
    } else if m.contains(TermMode::MOUSE_REPORT_CLICK) {
        MouseMode::Click
    } else {
        MouseMode::Off
    }
}

/// The default cursor shape the emulator is configured with. The parser never produces it
/// (DECSCUSR and OSC 50 map only to block, underline and beam; hiding the cursor is the
/// `SHOW_CURSOR` mode, not a shape), so it means "the program chose no shape".
pub(crate) const UNSET_SHAPE: RioShape = RioShape::Hidden;

/// [`UNSET_SHAPE`] becomes [`CursorShape::Unset`]: the client draws its configured style.
pub(crate) fn shape_of(shape: RioShape) -> CursorShape {
    match shape {
        RioShape::Hidden => CursorShape::Unset,
        RioShape::Block => CursorShape::Block,
        RioShape::Underline => CursorShape::Underline,
        RioShape::Beam => CursorShape::Beam,
    }
}

/// Encodes `ev` for the program, or `None` if it should not be reported.
///
/// `MouseEvent::mods` bit layout: bit 0 shift, bit 1 alt, bit 2 ctrl. For `Move` events a
/// `button` of 3 or more means "no button held" (xterm convention).
pub(crate) fn mouse_report(mode: TermMode, ev: MouseEvent) -> Option<Vec<u8>> {
    let mouse = mouse_mode(mode);
    if mouse == MouseMode::Off {
        return None;
    }
    let sgr = mode.contains(TermMode::SGR_MOUSE);
    let held = ev.button.min(NO_BUTTON);
    let (base, release) = match ev.kind {
        MouseKind::Press => (held.min(2), false),
        // X10 cannot say which button was released.
        MouseKind::Release => (if sgr { held.min(2) } else { NO_BUTTON }, true),
        MouseKind::Move => match mouse {
            MouseMode::Drag if held >= NO_BUTTON => return None,
            MouseMode::Drag | MouseMode::Motion => (32 + held, false),
            _ => return None,
        },
        MouseKind::WheelUp => (64, false),
        MouseKind::WheelDown => (65, false),
        _ => return None,
    };
    let mut b = base;
    if ev.mods & 1 != 0 {
        b += 4;
    }
    if ev.mods & 2 != 0 {
        b += 8;
    }
    if ev.mods & 4 != 0 {
        b += 16;
    }
    let (x, y) = (ev.col.saturating_add(1), ev.row.saturating_add(1));
    if sgr {
        let end = if release { 'm' } else { 'M' };
        Some(format!("\x1b[<{b};{x};{y}{end}").into_bytes())
    } else {
        let clamp = |v: u16| u8::try_from(32 + v.min(X10_MAX_COORD)).unwrap_or(u8::MAX);
        Some(vec![0x1b, b'[', b'M', 32 + b, clamp(x), clamp(y)])
    }
}
