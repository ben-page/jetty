//! The `[keyboard] kitty_protocol` switch, end to end: a real server and PTY, the engine encoding keys.

mod common;

use common::{TestServer, attach, run_kitty_child};

#[test]
fn kitty_on_reports_shift_enter_and_answers_the_query() {
    let server = TestServer::start();
    // `ESC [ ? 1 u` (the flags the child just set) (5 bytes) + DA1 `ESC [ ? 6 2 ; 2 2 c` (9) + `ESC [ 1 3 ; 2 u` (7).
    let (mut c, t) = attach(&server);
    let screen = run_kitty_child(&mut c, t, 5 + 9 + 7);
    assert!(
        screen.contains(r"got:033[?1u033[?62;22c033[13;2u"),
        "{screen}"
    );
}

#[test]
fn kitty_off_gives_legacy_keys_and_no_query_reply() {
    let server = TestServer::start_with_config(|c| c.kitty_keyboard = false);
    // DA1 (9 bytes) + `\r`.
    let (mut c, t) = attach(&server);
    let screen = run_kitty_child(&mut c, t, 9 + 1);
    assert!(screen.contains(r"got:033[?62;22c\r"), "{screen}");
}
