//! Mode, cursor shape and mouse-event translation between `jetty-vt` and the protocol.

use jetty_protocol::{CursorShape, Modes, MouseKind, MouseMode};
use jetty_vt::{
    DecMode, Keypad, Modifiers, MouseButton, MouseEncoding, MouseEvent, MouseTracking, ScreenKind,
    Terminal,
};

/// The modes a client needs for input encoding.
#[must_use]
pub(crate) fn modes_of(term: &Terminal) -> Modes {
    let modes = term.modes();
    let mut out = Modes::default();
    out.app_cursor = modes.dec(DecMode::CursorKeys);
    out.app_keypad = modes.keypad() == Keypad::Application;
    out.bracketed_paste = modes.dec(DecMode::BracketedPaste);
    out.alt_screen = term.screen_kind() == ScreenKind::Alternate;
    out.mouse = match modes.mouse_tracking() {
        MouseTracking::Off => MouseMode::Off,
        // The client forwards presses and releases; the engine reports what mode 9 reports.
        MouseTracking::X10 | MouseTracking::Click => MouseMode::Click,
        MouseTracking::Drag => MouseMode::Drag,
        MouseTracking::Motion => MouseMode::Motion,
    };
    out.sgr_mouse = modes.mouse_encoding() == MouseEncoding::Sgr;
    out.focus_events = modes.dec(DecMode::FocusEvents);
    out
}

/// The wire's cursor shape for the engine's; unset means the client draws its configured style.
#[must_use]
pub(crate) fn shape_of(shape: jetty_vt::CursorShape) -> CursorShape {
    match shape {
        jetty_vt::CursorShape::Unset => CursorShape::Unset,
        jetty_vt::CursorShape::Block => CursorShape::Block,
        jetty_vt::CursorShape::Underline => CursorShape::Underline,
        jetty_vt::CursorShape::Bar => CursorShape::Beam,
    }
}

/// The engine's mouse event for the wire's, or `None` when the wire describes one the engine cannot
/// (a button other than 0 to 2 on a press or release).
///
/// `MouseEvent::mods` bit layout: bit 0 shift, bit 1 alt, bit 2 ctrl. For `Move` events a button
/// other than 0 to 2 means no button is held.
#[must_use]
pub(crate) fn mouse_event(ev: jetty_protocol::MouseEvent) -> Option<MouseEvent> {
    let button = match ev.button {
        0 => Some(MouseButton::Left),
        1 => Some(MouseButton::Middle),
        2 => Some(MouseButton::Right),
        _ => None,
    };
    let (kind, button) = match ev.kind {
        MouseKind::Press => (jetty_vt::MouseKind::Press, button?),
        MouseKind::Release => (jetty_vt::MouseKind::Release, button?),
        MouseKind::Move => (
            jetty_vt::MouseKind::Move,
            button.unwrap_or(MouseButton::None),
        ),
        MouseKind::WheelUp => (jetty_vt::MouseKind::Press, MouseButton::WheelUp),
        MouseKind::WheelDown => (jetty_vt::MouseKind::Press, MouseButton::WheelDown),
        _ => return None,
    };
    Some(MouseEvent {
        kind,
        button,
        row: ev.row,
        col: ev.col,
        mods: Modifiers::from_bits_truncate(ev.mods),
    })
}
