use jetty_protocol::{KeyCode, KeyKind, KeyName, MouseEvent, MouseKind, Pos, ScreenView};
use jetty_vt::{Key, Modifiers, MouseButton, NamedKey, ScreenKind};

use super::{ALL_NAMED, from_wire, key_event, modifiers, mouse_event, named_key, to_wire};

fn mouse(kind: MouseKind, button: u8) -> MouseEvent {
    let mut ev = MouseEvent::default();
    ev.kind = kind;
    ev.button = button;
    ev
}

#[test]
fn named_keys_convert() {
    assert_eq!(named_key(KeyName::Up), Some(NamedKey::Up));
    assert_eq!(named_key(KeyName::KpEnter), Some(NamedKey::KpEnter));
    assert_eq!(named_key(KeyName::LeftShift), Some(NamedKey::LeftShift));
    assert_eq!(named_key(KeyName::F(12)), Some(NamedKey::F(12)));
    assert_eq!(named_key(KeyName::F(35)), Some(NamedKey::F(35)));
    assert_eq!(named_key(KeyName::F(36)), None);
    assert_eq!(named_key(KeyName::F(0)), None);
}

#[test]
fn every_fixed_name_maps_to_the_engine_key_of_the_same_name() {
    assert_eq!(ALL_NAMED.len(), 76);
    for &(wire, engine) in ALL_NAMED {
        assert_eq!(format!("{wire:?}"), format!("{engine:?}"));
        assert_eq!(named_key(wire), Some(engine));
    }
}

#[test]
fn key_events_convert_with_their_fields() {
    let mut ev = jetty_protocol::KeyEvent::new(KeyCode::Char('a'), KeyKind::Repeat);
    ev.mods = 0b101;
    ev.text = "A".into();
    ev.shifted = Some('A');
    ev.base_layout = Some('q');
    let out = key_event(&ev).expect("a character key converts");
    assert_eq!(out.key, Key::Char('a'));
    assert_eq!(out.mods, Modifiers::SHIFT | Modifiers::CTRL);
    assert_eq!(out.kind, jetty_vt::KeyKind::Repeat);
    assert_eq!(out.text, "A");
    assert_eq!(out.shifted, Some('A'));
    assert_eq!(out.base_layout, Some('q'));
    let bad = jetty_protocol::KeyEvent::new(KeyCode::Named(KeyName::F(99)), KeyKind::Press);
    assert_eq!(key_event(&bad), None);
}

#[test]
fn mods_bits_match_kitty() {
    assert_eq!(modifiers(0b101), Modifiers::SHIFT | Modifiers::CTRL);
    assert_eq!(
        modifiers(64 | 128),
        Modifiers::CAPS_LOCK | Modifiers::NUM_LOCK
    );
}

#[test]
fn mouse_buttons_map() {
    let button = |n| mouse_event(mouse(MouseKind::Press, n)).map(|e| e.button);
    assert_eq!(button(0), Some(MouseButton::Left));
    assert_eq!(button(1), Some(MouseButton::Middle));
    assert_eq!(button(2), Some(MouseButton::Right));
    assert_eq!(button(7), None);
    let moved = mouse_event(mouse(MouseKind::Move, 3)).expect("a move with no button");
    assert_eq!(moved.button, MouseButton::None);
}

#[test]
fn mouse_wheel_is_a_press_of_the_wheel_button() {
    let up = mouse_event(mouse(MouseKind::WheelUp, 0)).expect("wheel up");
    assert_eq!(
        (up.kind, up.button),
        (jetty_vt::MouseKind::Press, MouseButton::WheelUp)
    );
    let down = mouse_event(mouse(MouseKind::WheelDown, 0)).expect("wheel down");
    assert_eq!(
        (down.kind, down.button),
        (jetty_vt::MouseKind::Press, MouseButton::WheelDown)
    );
}

#[test]
fn positions_round_trip_through_the_wire() {
    for screen in [ScreenView::Primary, ScreenView::Alternate] {
        let wire = Pos::new(screen, 42, 7);
        assert_eq!(to_wire(from_wire(wire)), wire);
    }
    let engine = jetty_vt::Position::new(ScreenKind::Alternate, 3, 9);
    assert_eq!(from_wire(to_wire(engine)), engine);
}
