//! Helpers shared by the end-to-end tests: a recording spawner, a spawner that hands out each
//! terminal's state, and the kitty keyboard child.

use std::sync::Arc;

use crossbeam_channel::Sender;
use jetty_protocol::{ClientMsg, KeyCode, KeyEvent, KeyKind, KeyName, TerminalId};
use jetty_pty::{PtyError, PtySpawner, SpawnSpec, TerminalIo, TerminalSink, TerminalSpawner};
use jetty_term::TermState;
use parking_lot::Mutex;

use super::TestClient;

/// Starts terminals on real PTYs and sends every spec it was given.
pub struct RecordingSpawner(pub Sender<SpawnSpec>);

impl TerminalSpawner for RecordingSpawner {
    fn spawn(
        &self,
        id: jetty_core::TerminalId,
        spec: SpawnSpec,
        sink: Arc<dyn TerminalSink>,
    ) -> Result<Box<dyn TerminalIo>, PtyError> {
        let _ = self.0.send(spec.clone());
        PtySpawner.spawn(id, spec, sink)
    }
}

/// Starts terminals on real PTYs and sends each one's id and state handle, so a test can hold a
/// terminal's lock as a PTY reader feeding a long batch does.
pub struct StateSpawner(pub Sender<(u64, Arc<Mutex<TermState>>)>);

impl TerminalSpawner for StateSpawner {
    fn spawn(
        &self,
        id: jetty_core::TerminalId,
        spec: SpawnSpec,
        sink: Arc<dyn TerminalSink>,
    ) -> Result<Box<dyn TerminalIo>, PtyError> {
        let io = PtySpawner.spawn(id, spec, sink)?;
        let _ = self.0.send((id.get(), Arc::clone(io.state())));
        Ok(io)
    }
}

/// Runs a child that turns the kitty protocol on (`CSI > 1 u`), asks for its flags and DA1, then
/// prints what it reads from the terminal as `got:<bytes>` after reading one key.
const KITTY_CHILD: &str = "stty raw -echo; printf '\\033[>1u\\033[?u\\033[c'; printf 'rdy%s\\n' 1; \
                     dd bs=1 count=@N 2>/dev/null | od -An -c | tr -d ' \\n' | sed 's/^/got:/'; echo; printf 'end%s\\n' 1";

fn shift_enter(term: u64) -> ClientMsg {
    let mut event = KeyEvent::new(KeyCode::Named(KeyName::Enter), KeyKind::Press);
    event.mods = 1;
    ClientMsg::Key {
        term: TerminalId::from(term),
        event,
    }
}

/// Starts the kitty child in `term`, sends Shift+Enter once it reads, and returns the screen text
/// after `end1`. `replies` is how many bytes the child reads (the terminal's replies plus the key).
pub fn run_kitty_child(c: &mut TestClient, term: u64, replies: usize) -> String {
    let script = KITTY_CHILD.replace("@N", &replies.to_string());
    c.type_str(term, &format!("{script}\n"));
    c.wait_screen(term, "rdy1");
    c.send(&shift_enter(term));
    c.wait_screen(term, "end1");
    c.screen_text(term)
}
