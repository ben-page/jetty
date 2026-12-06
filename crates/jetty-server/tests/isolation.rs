//! A panic in a call into one terminal ends that terminal, not the server.

mod common;

use std::sync::Arc;

use common::{TestServer, active_terms, attach};
use jetty_core::TerminalId as CoreTerminalId;
use jetty_protocol::ClientMsg;
use jetty_pty::{PtyError, PtySpawner, SpawnSpec, TerminalIo, TerminalSink, TerminalSpawner};
use jetty_term::TermState;
use parking_lot::Mutex;

/// Starts real PTYs whose `resize` panics.
struct PanickingSpawner;

struct PanickingIo(Box<dyn TerminalIo>);

impl TerminalIo for PanickingIo {
    fn state(&self) -> &Arc<Mutex<TermState>> {
        self.0.state()
    }
    fn write(&self, bytes: Vec<u8>) {
        self.0.write(bytes);
    }
    fn resize(&self, _cols: u16, _rows: u16) -> Result<(), PtyError> {
        panic!("deliberate panic in resize");
    }
    fn foreground_is_shell(&self) -> bool {
        self.0.foreground_is_shell()
    }
    fn cwd(&self) -> Option<String> {
        self.0.cwd()
    }
    fn kill(&self) {
        self.0.kill();
    }
}

impl TerminalSpawner for PanickingSpawner {
    fn spawn(
        &self,
        id: CoreTerminalId,
        spec: SpawnSpec,
        sink: Arc<dyn TerminalSink>,
    ) -> Result<Box<dyn TerminalIo>, PtyError> {
        Ok(Box::new(PanickingIo(PtySpawner.spawn(id, spec, sink)?)))
    }
}

#[test]
fn a_panicking_terminal_call_ends_that_terminal_not_the_server() {
    let server = TestServer::start_with_config(|cfg| cfg.spawner = Arc::new(PanickingSpawner));
    let (mut c, first) = attach(&server);
    // A second tab, so the window survives losing the first terminal.
    c.send(&ClientMsg::NewTab { cwd_from: None });
    c.wait_workspace(|w| w.tabs.len() == 2);

    c.send(&ClientMsg::Resize {
        term: first.into(),
        cols: 100,
        rows: 30,
    });
    c.wait_until("a notice", |c| !c.notices.is_empty());
    assert!(c.notices[0].contains("internal error"), "{:?}", c.notices);
    let ws = c.wait_workspace(|w| w.tabs.len() == 1);
    assert!(!active_terms(&ws).contains(&first));

    // The router still serves the client.
    c.send(&ClientMsg::NewTab { cwd_from: None });
    let ws = c.wait_workspace(|w| w.tabs.len() == 2);
    let t = active_terms(&ws)[0];
    c.type_str(t, "echo alive$((1+1))\n");
    c.wait_screen(t, "alive2");
}
