//! Input encoding through the public `Terminal` API: the encoders follow the modes the program sets.

use std::time::Instant;

use jetty_vt::{
    Config, Key, KeyEvent, KeyKind, Modifiers, MouseButton, MouseEvent, MouseKind, NamedKey, Size,
    Terminal,
};

fn term() -> Terminal {
    Terminal::new(Config::new(Size::new(10, 2)))
}

fn feed(terminal: &mut Terminal, bytes: &[u8]) {
    terminal.feed(bytes, Instant::now(), &mut Discard);
}

struct Discard;

impl jetty_vt::Sink for Discard {
    fn event(&mut self, _event: jetty_vt::Event) {}
}

fn press(key: Key) -> KeyEvent {
    KeyEvent {
        key,
        mods: Modifiers::empty(),
        kind: KeyKind::Press,
        text: String::new(),
        shifted: None,
        base_layout: None,
    }
}

fn key(terminal: &Terminal, event: &KeyEvent) -> Vec<u8> {
    let mut out = Vec::new();
    terminal.encode_key(event, &mut out);
    out
}

fn paste(terminal: &Terminal, text: &str) -> Vec<u8> {
    let mut out = Vec::new();
    terminal.encode_paste(text, &mut out);
    out
}

fn focus(terminal: &Terminal, focused: bool) -> Vec<u8> {
    let mut out = Vec::new();
    terminal.encode_focus(focused, &mut out);
    out
}

fn left_press() -> MouseEvent {
    MouseEvent {
        kind: MouseKind::Press,
        button: MouseButton::Left,
        row: 0,
        col: 0,
        mods: Modifiers::empty(),
    }
}

fn mouse(terminal: &Terminal, event: MouseEvent) -> Vec<u8> {
    let mut out = Vec::new();
    terminal.encode_mouse(&event, &mut out);
    out
}

#[test]
fn encoders_read_the_live_modes() {
    let mut t = term();
    let up = press(Key::Named(NamedKey::Up));
    assert_eq!(key(&t, &up), b"\x1b[A");
    feed(&mut t, b"\x1b[?1h");
    assert_eq!(key(&t, &up), b"\x1bOA");
    feed(&mut t, b"\x1b[?1l");
    assert_eq!(key(&t, &up), b"\x1b[A");

    feed(&mut t, b"\x1b[?2004h");
    assert_eq!(paste(&t, "x"), b"\x1b[200~x\x1b[201~");
    feed(&mut t, b"\x1b[?2004l");
    assert_eq!(paste(&t, "x"), b"x");
}

#[test]
fn mouse_follows_the_mode_sequences() {
    let mut t = term();
    let event = left_press();
    assert_eq!(mouse(&t, event), b"");
    feed(&mut t, b"\x1b[?1000h");
    assert_eq!(mouse(&t, event), b"\x1b[M !!");
    feed(&mut t, b"\x1b[?1006h");
    assert_eq!(mouse(&t, event), b"\x1b[<0;1;1M");
    feed(&mut t, b"\x1b[?1000l");
    assert_eq!(mouse(&t, event), b"");
}

#[test]
fn focus_follows_the_mode_sequence() {
    let mut t = term();
    assert_eq!(focus(&t, true), b"");
    assert_eq!(focus(&t, false), b"");
    feed(&mut t, b"\x1b[?1004h");
    assert_eq!(focus(&t, true), b"\x1b[I");
    assert_eq!(focus(&t, false), b"\x1b[O");
}

#[test]
fn keypad_follows_deckpam() {
    let mut t = term();
    let five = press(Key::Named(NamedKey::Kp5));
    assert_eq!(key(&t, &five), b"5");
    feed(&mut t, b"\x1b=");
    assert_eq!(key(&t, &five), b"\x1bOu");
    feed(&mut t, b"\x1b>");
    assert_eq!(key(&t, &five), b"5");
}

#[test]
fn kitty_feature_off_keeps_legacy_keys() {
    let mut config = Config::new(Size::new(10, 2));
    config.features.kitty_keyboard = false;
    let mut t = Terminal::new(config);
    feed(&mut t, b"\x1b[>1u");
    assert_eq!(key(&t, &press(Key::Named(NamedKey::Escape))), b"\x1b");
}

#[test]
fn kitty_feature_off_sends_text_as_utf8() {
    let mut config = Config::new(Size::new(10, 2));
    config.features.kitty_keyboard = false;
    let mut t = Terminal::new(config);
    feed(&mut t, b"\x1b[>24u");
    let mut out = Vec::new();
    t.encode_text("测试", &mut out);
    assert_eq!(out, "测试".as_bytes());
}

#[test]
fn every_encoder_appends() {
    let mut t = term();
    feed(&mut t, b"\x1b[?1004h\x1b[?2004h\x1b[?1000h");
    let mut out = b"x".to_vec();
    t.encode_focus(true, &mut out);
    t.encode_paste("p", &mut out);
    t.encode_key(&press(Key::Char('a')), &mut out);
    t.encode_mouse(&left_press(), &mut out);
    assert!(out.starts_with(b"x\x1b[I\x1b[200~p\x1b[201~"));
    assert!(out.ends_with(b"\x1b[M !!"));
}
