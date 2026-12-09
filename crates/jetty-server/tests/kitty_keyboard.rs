//! The `[keyboard] kitty_protocol` switch, end to end: a real server and PTY, the engine encoding keys.

mod common;

use common::{TestServer, attach};
use jetty_protocol::{ClientMsg, KeyCode, KeyEvent, KeyKind, KeyName, TerminalId};

/// Runs a child that turns the kitty protocol on (`CSI > 1 u`), asks for its flags and DA1, then
/// prints what it reads from the terminal as `got:<bytes>` after reading one key.
const CHILD: &str = "stty raw -echo; printf '\\033[>1u\\033[?u\\033[c'; printf 'rdy%s\\n' 1; \
                     dd bs=1 count=@N 2>/dev/null | od -An -c | tr -d ' \\n' | sed 's/^/got:/'; echo; printf 'end%s\\n' 1";

fn shift_enter() -> ClientMsg {
    let mut event = KeyEvent::new(KeyCode::Named(KeyName::Enter), KeyKind::Press);
    event.mods = 1;
    ClientMsg::Key {
        term: TerminalId::from(0),
        event,
    }
}

/// Starts the child, sends Shift+Enter once it reads, and returns the screen text after `end1`.
fn run(server: &TestServer, replies: usize) -> String {
    let (mut c, t) = attach(server);
    // The terminal's replies (plus the key) arrive on the child's stdin: read them all.
    let script = CHILD.replace("@N", &replies.to_string());
    c.type_str(t, &format!("{script}\n"));
    c.wait_screen(t, "rdy1");
    let mut msg = shift_enter();
    if let ClientMsg::Key { term, .. } = &mut msg {
        *term = TerminalId::from(t);
    }
    c.send(&msg);
    c.wait_screen(t, "end1");
    c.screen_text(t)
}

#[test]
fn kitty_on_reports_shift_enter_and_answers_the_query() {
    let server = TestServer::start();
    // `ESC [ ? 1 u` (the flags the child just set) (5 bytes) + DA1 `ESC [ ? 6 2 ; 2 2 c` (9) + `ESC [ 1 3 ; 2 u` (7).
    let screen = run(&server, 5 + 9 + 7);
    assert!(
        screen.contains(r"got:033[?1u033[?62;22c033[13;2u"),
        "{screen}"
    );
}

#[test]
fn kitty_off_gives_legacy_keys_and_no_query_reply() {
    let server = TestServer::start_with_config(|c| c.kitty_keyboard = false);
    // DA1 (9 bytes) + `\r`.
    let screen = run(&server, 9 + 1);
    assert!(screen.contains(r"got:033[?62;22c\r"), "{screen}");
}
