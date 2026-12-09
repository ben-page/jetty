//! Host input reaches the program through the engine's encoders, and updates carry positions.

mod common;

use common::{TestClient, TestServer, attach};
use jetty_protocol::{
    ClientMsg, KeyCode, KeyEvent, KeyKind, KeyName, MouseEvent, MouseKind, ScreenView, TerminalId,
};

fn key(c: char) -> KeyEvent {
    let mut e = KeyEvent::new(KeyCode::Char(c), KeyKind::Press);
    e.text = c.to_string();
    e
}

fn enter() -> KeyEvent {
    KeyEvent::new(KeyCode::Named(KeyName::Enter), KeyKind::Press)
}

fn send_key(c: &TestClient, t: u64, event: KeyEvent) {
    c.send(&ClientMsg::Key {
        term: TerminalId::from(t),
        event,
    });
}

#[test]
fn key_events_type_a_command() {
    let server = TestServer::start();
    let (mut c, t) = attach(&server);
    for ch in "echo $((40+2))".chars() {
        send_key(&c, t, key(ch));
    }
    send_key(&c, t, enter());
    c.wait_screen(t, "42");
}

#[test]
fn a_release_alone_types_nothing() {
    let server = TestServer::start();
    let (mut c, t) = attach(&server);
    let mut release = key('q');
    release.kind = KeyKind::Release;
    send_key(&c, t, release);
    c.type_str(t, "echo z1\n");
    c.wait_screen(t, "z1");
    assert!(!c.screen_text(t).contains("qecho"), "{}", c.screen_text(t));
}

#[test]
fn text_is_typed_as_given() {
    let server = TestServer::start();
    let (mut c, t) = attach(&server);
    // `cat` must be running before the text arrives, or a busy shell can
    // read it as part of its own command line.
    c.type_str(t, "echo r$((1+1)); cat\n");
    c.wait_screen(t, "r2");
    c.send(&ClientMsg::Text {
        term: TerminalId::from(t),
        text: "日本".to_owned(),
    });
    send_key(&c, t, enter());
    c.wait_until("the echo and cat's copy", |c| {
        c.screen_text(t).matches("日本").count() == 2
    });
}

#[test]
fn paste_is_bracketed_by_the_engine() {
    let server = TestServer::start();
    let (mut c, t) = attach(&server);
    c.type_str(t, "printf '\\033[?2004h'; echo r$((1+1)); cat -v\n");
    c.wait_screen(t, "r2");
    c.send(&ClientMsg::Paste {
        term: TerminalId::from(t),
        text: "hi".to_owned(),
    });
    send_key(&c, t, enter());
    c.wait_screen(t, "^[[200~hi^[[201~");
}

fn focus(c: &TestClient, t: u64) {
    c.send(&ClientMsg::FocusReport {
        term: TerminalId::from(t),
        focused: true,
    });
}

#[test]
fn focus_is_not_reported_to_a_program_that_did_not_ask() {
    let server = TestServer::start();
    let (mut c, t) = attach(&server);
    c.type_str(t, "echo r$((1+1)); cat -v\n");
    c.wait_screen(t, "r2");
    focus(&c, t);
    c.type_str(t, "f1\n");
    // The tty's echo and cat's copy.
    c.wait_until("cat's copy", |c| {
        c.screen_text(t).matches("f1").count() == 2
    });
    assert!(!c.screen_text(t).contains("^[[I"), "{}", c.screen_text(t));
}

#[test]
fn focus_is_reported_to_a_program_that_asked() {
    let server = TestServer::start();
    let (mut c, t) = attach(&server);
    c.type_str(t, "printf '\\033[?1004h'; echo r$((1+1)); cat -v\n");
    c.wait_screen(t, "r2");
    focus(&c, t);
    c.type_str(t, "f2\n");
    c.wait_screen(t, "^[[If2");
}

#[test]
fn mouse_reports_come_from_the_engine() {
    let server = TestServer::start();
    let (mut c, t) = attach(&server);
    c.type_str(
        t,
        "printf '\\033[?1000h\\033[?1006h'; echo r$((1+1)); cat -v\n",
    );
    c.wait_screen(t, "r2");
    let mut press = MouseEvent::default();
    press.kind = MouseKind::Press;
    press.button = 0;
    press.col = 4;
    press.row = 0;
    c.send(&ClientMsg::Mouse {
        term: TerminalId::from(t),
        event: press,
    });
    send_key(&c, t, enter());
    c.wait_screen(t, "^[[<0;5;1M");
}

#[test]
fn updates_carry_row_starts() {
    let server = TestServer::start();
    let (mut c, t) = attach(&server);
    c.wait_update(t, |u| {
        u.row_starts.len() == usize::from(u.rows)
            && u.oldest.screen == ScreenView::Primary
            && u.epoch == 0
            && u.scrolled == 0
    });
}
