use egui::{Key, Modifiers};
use spike_client::input::key_to_bytes;

fn k(key: Key) -> Option<Vec<u8>> {
    key_to_bytes(key, Modifiers::NONE)
}

#[test]
fn special_keys_map_to_vt_sequences() {
    assert_eq!(k(Key::Enter).unwrap(), b"\r");
    assert_eq!(k(Key::Backspace).unwrap(), b"\x7f");
    assert_eq!(k(Key::Tab).unwrap(), b"\t");
    assert_eq!(k(Key::Escape).unwrap(), b"\x1b");
    assert_eq!(k(Key::ArrowUp).unwrap(), b"\x1b[A");
    assert_eq!(k(Key::ArrowDown).unwrap(), b"\x1b[B");
    assert_eq!(k(Key::ArrowRight).unwrap(), b"\x1b[C");
    assert_eq!(k(Key::ArrowLeft).unwrap(), b"\x1b[D");
    assert_eq!(k(Key::Home).unwrap(), b"\x1b[H");
    assert_eq!(k(Key::End).unwrap(), b"\x1b[F");
}

#[test]
fn ctrl_letters_map_to_control_codes() {
    assert_eq!(key_to_bytes(Key::C, Modifiers::CTRL).unwrap(), b"\x03");
    assert_eq!(key_to_bytes(Key::D, Modifiers::CTRL).unwrap(), b"\x04");
}

#[test]
fn printable_keys_come_from_text_events() {
    assert_eq!(k(Key::A), None);
}
