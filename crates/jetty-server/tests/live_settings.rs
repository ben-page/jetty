//! The server follows `config.toml` while it runs (D9): what a `LiveSettings` changes, end to end, on real shells.

#![allow(clippy::expect_used)]
mod common;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use common::{HomeSpawner, TestServer, active_terms, attach};
use jetty_core::{StatusThresholds, TerminalId as CoreTerminalId};
use jetty_protocol::{ClientMsg, KeyCode, KeyEvent, KeyKind, KeyName, StatusView, TerminalId};
use jetty_pty::{
    PtyError, PtySpawner, SpawnSpec, TerminalIo, TerminalSink, TerminalSpawner,
    install_shell_integration,
};
use jetty_server::LiveSettings;

/// What the test server starts with (see `common`): the starting point of each change.
fn base() -> LiveSettings {
    LiveSettings {
        shell: vec!["/bin/sh".into()],
        fallback_shells: Vec::new(),
        scrollback: 1000,
        kitty_keyboard: true,
        shell_integration: true,
        status: StatusThresholds::default(),
        helper_wanted: true,
    }
}

#[test]
fn status_thresholds_follow_the_file() {
    let scripts = tempfile::tempdir().expect("scripts");
    let dir = install_shell_integration(&scripts.path().join("si")).expect("install");
    let home = tempfile::tempdir().expect("home");
    let path = home.path().to_path_buf();
    let (server, live) = TestServer::start_live(move |cfg| {
        cfg.spawner = Arc::new(HomeSpawner { home: path });
        cfg.shell = vec!["bash".into()];
        cfg.integration_dir = Some(dir);
    });
    let (mut c, t) = attach(&server);
    live.send(LiveSettings {
        status: StatusThresholds {
            long_running: Duration::from_secs(1),
            ..StatusThresholds::default()
        },
        ..base()
    })
    .expect("send");
    // The command ends after 5 s, before the default 10 s: only the new limit can show Working.
    c.type_str(t, "sleep 5\r");
    c.wait_workspace(|w| w.tabs[0].status == StatusView::Working);
}

/// A child that turns the kitty protocol on, asks for its flags and DA1, then prints what it reads.
const CHILD: &str = "stty raw -echo; printf '\\033[>1u\\033[?u\\033[c'; printf 'rdy%s\\n' 1; \
                     dd bs=1 count=@N 2>/dev/null | od -An -c | tr -d ' \\n' | sed 's/^/got:/'; echo; printf 'end%s\\n' 1";

fn shift_enter(term: u64) -> ClientMsg {
    let mut event = KeyEvent::new(KeyCode::Named(KeyName::Enter), KeyKind::Press);
    event.mods = 1;
    ClientMsg::Key {
        term: TerminalId::from(term),
        event,
    }
}

fn run_child(c: &mut common::TestClient, t: u64, replies: usize) -> String {
    c.type_str(
        t,
        &format!("{}\n", CHILD.replace("@N", &replies.to_string())),
    );
    c.wait_screen(t, "rdy1");
    c.send(&shift_enter(t));
    c.wait_screen(t, "end1");
    c.screen_text(t)
}

#[test]
fn kitty_off_applies_to_new_terminals_only() {
    let (server, live) = TestServer::start_live(|_| {});
    let (mut c, first) = attach(&server);
    live.send(LiveSettings {
        kitty_keyboard: false,
        ..base()
    })
    .expect("send");
    // The terminal started before the change keeps the protocol.
    let screen = run_child(&mut c, first, 5 + 9 + 7);
    assert!(
        screen.contains(r"got:033[?1u033[?62;22c033[13;2u"),
        "{screen}"
    );
    // A terminal started after it gets legacy keys and no reply to `CSI ? u`.
    c.send(&ClientMsg::NewTab { cwd_from: None });
    let ws = c.wait_workspace(|w| w.tabs.len() == 2);
    let second = active_terms(&ws)[0];
    let screen = run_child(&mut c, second, 9 + 1);
    assert!(screen.contains(r"got:033[?62;22c\r"), "{screen}");
}

/// Records every spec it is asked to start, then starts it on a real PTY.
struct Recording {
    specs: Arc<Mutex<Vec<SpawnSpec>>>,
}

impl TerminalSpawner for Recording {
    fn spawn(
        &self,
        id: CoreTerminalId,
        spec: SpawnSpec,
        sink: Arc<dyn TerminalSink>,
    ) -> Result<Box<dyn TerminalIo>, PtyError> {
        self.specs.lock().expect("specs").push(spec.clone());
        PtySpawner.spawn(id, spec, sink)
    }
}

#[test]
fn scrollback_and_shell_apply_to_new_terminals() {
    let specs = Arc::new(Mutex::new(Vec::new()));
    let rec = Arc::clone(&specs);
    let (server, live) = TestServer::start_live(move |cfg| {
        cfg.spawner = Arc::new(Recording { specs: rec });
    });
    let (mut c, _first) = attach(&server);
    live.send(LiveSettings {
        shell: vec![
            "/bin/sh".into(),
            "-c".into(),
            "echo marker-$((40+2)); exec cat".into(),
        ],
        scrollback: 77,
        shell_integration: false,
        ..base()
    })
    .expect("send");
    c.send(&ClientMsg::NewTab { cwd_from: None });
    let ws = c.wait_workspace(|w| w.tabs.len() == 2);
    let second = active_terms(&ws)[0];
    c.wait_screen(second, "marker-42");
    let specs = specs.lock().expect("specs");
    assert_eq!(specs.len(), 2);
    assert_eq!(specs[0].scrollback, 1000);
    assert_eq!(specs[1].scrollback, 77);
    assert_eq!(specs[0].shell, vec!["/bin/sh".to_owned()]);
}
