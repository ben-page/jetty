//! The agent host thread: detection, file feeds, consent, the settings write and the hook socket.
//!
//! Detection by process needs a claude in the foreground; the test binary is not one, so the
//! host gets a fake [`ProcessLookup`] that names the test's own pid `claude` (or `bash`).
#![allow(clippy::unwrap_used, clippy::match_wild_err_arm)]

use std::collections::HashMap;
use std::fs;
use std::io::{self, Read, Write};
use std::os::unix::fs::FileExt;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::panic::panic_any;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, Sender, unbounded};
use jetty_agents::{
    AgentCmd, AgentEvent, AgentHost, AgentHostConfig, AgentService, AgentSink, CLAUDE_CODE_ID,
    ClaudeCodeAdapter, ClaudeConfig, GenericAdapter, MAX_COMMAND_TEXT_CHARS, MAX_OUTPUT_BYTES,
    MAX_TITLE_CHARS, ProcessLookup,
};
use jetty_core::TerminalId;
use jetty_core::{
    ActivityEvent, ActivityKey, AdapterId, AgentAdapter, AgentInput, AgentIntegration,
    AgentMonitor, AgentOutput, AgentSessionId, CommandOutcome, ConsentChoiceCore, DetectContext,
    Detection, ForegroundProcess, GlobalIntegration, IntegrationError, LaunchPlan, LaunchRequest,
    MonitorContext,
};
use jetty_core::{ConsentState, ConsentStore, StoreError};

/// Generous: the machine running the suite is often heavily loaded.
const WAIT: Duration = Duration::from_secs(15);
const BASH: &str = include_str!("fixtures/claude/bash.jsonl");
const HOOK_COMMAND: [&str; 2] = ["/opt/jetty/jetty-server", "hook"];

fn bash_line(n: usize) -> String {
    format!("{}\n", BASH.lines().nth(n).unwrap())
}

struct ChanSink(Sender<AgentEvent>);

impl AgentSink for ChanSink {
    fn event(&self, ev: AgentEvent) {
        let _ = self.0.send(ev);
    }
}

#[derive(Clone, Default)]
struct MemStore(Arc<Mutex<Vec<(AdapterId, ConsentState)>>>);

impl MemStore {
    fn items(&self) -> Vec<(AdapterId, ConsentState)> {
        self.0.lock().unwrap().clone()
    }
}

impl ConsentStore for MemStore {
    fn load(&self) -> Result<Vec<(AdapterId, ConsentState)>, StoreError> {
        Ok(self.items())
    }
    fn save(&self, items: &[(AdapterId, ConsentState)]) -> Result<(), StoreError> {
        *self.0.lock().unwrap() = items.to_vec();
        Ok(())
    }
}

/// The foreground processes the host sees, and the members a group leader has besides itself;
/// a test may rename one (an `exec`) or add a member.
#[derive(Clone)]
struct FakeProcs(
    Arc<Mutex<HashMap<u32, ForegroundProcess>>>,
    Arc<Mutex<HashMap<u32, Vec<u32>>>>,
);

impl ProcessLookup for FakeProcs {
    fn foreground(&self, pid: u32) -> Option<ForegroundProcess> {
        let mut p = self.0.lock().unwrap().get(&pid).cloned()?;
        // The environment comes from `env_var` only.
        p.env.clear();
        Some(p)
    }

    fn group(&self, pgid: u32) -> Vec<u32> {
        let mut members = vec![pgid];
        members.extend(self.1.lock().unwrap().get(&pgid).into_iter().flatten());
        members
    }

    fn env_var(&self, pid: u32, name: &str) -> Option<String> {
        self.0
            .lock()
            .unwrap()
            .get(&pid)?
            .env_var(name)
            .map(str::to_owned)
    }
}

impl FakeProcs {
    /// The test's own pid now runs `name`, as after an `exec` (same pid and start time).
    fn exec(&self, name: &str) {
        let pid = std::process::id();
        let mut map = self.0.lock().unwrap();
        let p = map.get_mut(&pid).unwrap();
        p.name = name.into();
        p.argv = vec![name.into()];
    }

    /// Adds process `p` to the group the test's own pid leads.
    fn add(&self, p: ForegroundProcess) {
        let leader = std::process::id();
        self.1
            .lock()
            .unwrap()
            .entry(leader)
            .or_default()
            .push(p.pid);
        self.0.lock().unwrap().insert(p.pid, p);
    }
}

fn procs(name: &str) -> FakeProcs {
    let pid = std::process::id();
    FakeProcs(
        Arc::new(Mutex::new(HashMap::from([(
            pid,
            ForegroundProcess {
                pid,
                name: name.into(),
                argv: vec![name.into()],
                start_ticks: 1,
                ..ForegroundProcess::default()
            },
        )]))),
        Arc::default(),
    )
}

/// Short intervals for every host the tests start.
const SHORT: AgentHostConfig = AgentHostConfig::new(
    Duration::from_millis(10),
    Duration::from_millis(20),
    Duration::from_millis(300),
);

/// A Claude config folder: `sessions/<pid>.json` names session `s-1` in `/w/p`, whose transcript
/// `projects/-w-p/s-1.jsonl` exists and is empty.
struct Fixture {
    dir: tempfile::TempDir,
    config: PathBuf,
    transcript: PathBuf,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("claude");
    let pid = std::process::id();
    fs::create_dir_all(config.join("sessions")).unwrap();
    fs::write(
        config.join(format!("sessions/{pid}.json")),
        format!(r#"{{"pid":{pid},"sessionId":"s-1","cwd":"/w/p"}}"#),
    )
    .unwrap();
    fs::create_dir_all(config.join("projects/-w-p")).unwrap();
    let transcript = config.join("projects/-w-p/s-1.jsonl");
    fs::write(&transcript, "").unwrap();
    Fixture {
        dir,
        config,
        transcript,
    }
}

impl Fixture {
    fn adapter(&self) -> ClaudeCodeAdapter {
        ClaudeCodeAdapter::new(ClaudeConfig {
            config_dir: self.config.clone(),
            hook_command: HOOK_COMMAND.iter().map(|s| (*s).to_owned()).collect(),
        })
    }

    fn settings(&self) -> PathBuf {
        self.config.join("settings.json")
    }

    /// A host with short intervals: no test waits on a default one.
    fn start(&self, store: &MemStore, hook_socket: Option<PathBuf>, procs: FakeProcs) -> Host {
        self.start_with(store, hook_socket, procs, SHORT)
    }

    fn start_with(
        &self,
        store: &MemStore,
        hook_socket: Option<PathBuf>,
        procs: FakeProcs,
        cfg: AgentHostConfig,
    ) -> Host {
        let adapters: Vec<Arc<dyn AgentAdapter>> =
            vec![Arc::new(self.adapter()), Arc::new(GenericAdapter::new())];
        start_adapters(adapters, store, hook_socket, Box::new(procs), cfg)
    }
}

/// A host over `adapters`, started with `cfg`.
fn start_adapters(
    adapters: Vec<Arc<dyn AgentAdapter>>,
    store: &MemStore,
    hook_socket: Option<PathBuf>,
    procs: Box<dyn ProcessLookup>,
    cfg: AgentHostConfig,
) -> Host {
    let (tx, rx) = unbounded();
    let host = AgentHost::start_with(
        adapters,
        Box::new(store.clone()),
        hook_socket,
        Arc::new(ChanSink(tx)),
        procs,
        cfg,
    )
    .unwrap();
    Host {
        service: host,
        rx,
        next_barrier: 1000,
    }
}

struct Host {
    service: Arc<AgentHost>,
    rx: Receiver<AgentEvent>,
    next_barrier: u64,
}

fn t(n: u64) -> TerminalId {
    TerminalId::from(n)
}

impl Host {
    fn send(&self, cmd: AgentCmd) {
        self.service.send(cmd);
    }

    /// Starts terminal `n` in `/w/p` with claude (per the fake lookup) in the foreground.
    fn claude_in(&self, n: u64) {
        self.send(AgentCmd::TerminalStarted {
            terminal: t(n),
            cwd: Some("/w/p".into()),
            profile_adapter: None,
        });
        self.send(AgentCmd::Foreground {
            terminal: t(n),
            pid: Some(std::process::id()),
            shell: false,
        });
    }

    /// Starts terminal `n` with claude in the foreground and waits for the consent question
    /// about Claude Code's global integration: an `Add` is honoured only while one is pending.
    fn ask_consent(&self, n: u64) {
        self.claude_in(n);
        self.expect("ConsentNeeded", |e| {
            matches!(e, AgentEvent::ConsentNeeded { .. })
        });
    }

    /// The first event matching `want` within [`WAIT`], skipping others.
    fn expect(&self, what: &str, want: impl Fn(&AgentEvent) -> bool) -> AgentEvent {
        let deadline = Instant::now() + WAIT;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match self.rx.recv_timeout(left) {
                Ok(ev) if want(&ev) => return ev,
                Ok(_) => {}
                Err(_) => panic!("no {what} within {WAIT:?}"),
            }
        }
    }

    /// Every event before the host has handled all commands sent so far: a generic profile
    /// terminal is started and the events up to its `Detected` are returned.
    fn barrier(&mut self) -> Vec<AgentEvent> {
        self.next_barrier += 1;
        let id = t(self.next_barrier);
        self.send(AgentCmd::TerminalStarted {
            terminal: id,
            cwd: None,
            profile_adapter: Some(AdapterId::generic()),
        });
        let deadline = Instant::now() + WAIT;
        let mut seen = Vec::new();
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match self.rx.recv_timeout(left) {
                Ok(AgentEvent::Detected { terminal, .. }) if terminal == id => return seen,
                Ok(ev) => seen.push(ev),
                Err(_) => panic!("barrier {id:?} not reached within {WAIT:?}; saw {seen:?}"),
            }
        }
    }

    /// Every event up to and including the first matching `last`, within [`WAIT`].
    fn collect_until(&self, what: &str, last: impl Fn(&AgentEvent) -> bool) -> Vec<AgentEvent> {
        let deadline = Instant::now() + WAIT;
        let mut seen = Vec::new();
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match self.rx.recv_timeout(left) {
                Ok(ev) => {
                    let done = last(&ev);
                    seen.push(ev);
                    if done {
                        return seen;
                    }
                }
                Err(_) => panic!("no {what} within {WAIT:?}; saw {seen:?}"),
            }
        }
    }

    /// Every event within `d`.
    fn collect_for(&self, d: Duration) -> Vec<AgentEvent> {
        let deadline = Instant::now() + d;
        let mut seen = Vec::new();
        while let Ok(ev) = self
            .rx
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
        {
            seen.push(ev);
        }
        seen
    }
}

fn is_activity(ev: &AgentEvent) -> bool {
    matches!(ev, AgentEvent::Activity { .. })
}

fn started(ev: &AgentEvent, key: &str) -> bool {
    matches!(ev, AgentEvent::Activity { events, .. } if events.iter().any(|e| matches!(e,
        ActivityEvent::CommandStarted { key: k, .. } if k.as_str() == key)))
}

fn session(ev: &AgentEvent, id: &str) -> bool {
    matches!(ev, AgentEvent::Session { session, .. } if session.as_str() == id)
}

fn append(path: &Path, text: &str) {
    let mut f = fs::OpenOptions::new().append(true).open(path).unwrap();
    f.write_all(text.as_bytes()).unwrap();
}

fn backups(dir: &Path, stem: &str) -> Vec<PathBuf> {
    let prefix = format!("{stem}.jetty-backup-");
    let mut v: Vec<PathBuf> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .and_then(|n| n.strip_prefix(&prefix))
                .is_some_and(|ts| !ts.is_empty() && ts.bytes().all(|b| b.is_ascii_digit()))
        })
        .collect();
    v.sort();
    v
}

#[test]
fn detects_claude_by_process_and_streams_transcript() {
    let fx = fixture();
    let h = fx.start(&MemStore::default(), None, procs("claude"));
    h.claude_in(1);
    let detected = h.expect("Detected", |e| matches!(e, AgentEvent::Detected { .. }));
    assert_eq!(
        detected,
        AgentEvent::Detected {
            terminal: t(1),
            adapter: AdapterId::new(CLAUDE_CODE_ID).unwrap(),
            name: "Claude Code".into(),
        }
    );
    h.expect("Session s-1", |e| session(e, "s-1"));

    // Both lines arrive in one poll: one event carries both commands, in order.
    append(&fx.transcript, &(bash_line(2) + &bash_line(3)));
    let ev = h.expect("Activity", is_activity);
    let AgentEvent::Activity { terminal, events } = ev else {
        unreachable!()
    };
    assert_eq!(terminal, t(1));
    match events.as_slice() {
        [
            ActivityEvent::CommandStarted { key, command, .. },
            ActivityEvent::CommandFinished {
                key: key2, outcome, ..
            },
        ] => {
            assert_eq!(key.as_str(), "toolu_pass");
            assert_eq!(command, "make check");
            assert_eq!(key2.as_str(), "toolu_pass");
            assert_eq!(*outcome, CommandOutcome::Passed);
        }
        other => panic!("unexpected activity: {other:?}"),
    }
}

#[test]
fn transcript_truncation_resets_and_rereads() {
    let fx = fixture();
    let h = fx.start(&MemStore::default(), None, procs("claude"));
    fs::write(&fx.transcript, bash_line(2) + &bash_line(3)).unwrap();
    h.claude_in(1);
    h.expect("toolu_pass started", |e| started(e, "toolu_pass"));

    // Truncated and rewritten shorter: reset, then the new contents from the start.
    fs::write(&fx.transcript, bash_line(4)).unwrap();
    h.expect(
        "ActivityReset after truncation",
        |e| matches!(e, AgentEvent::ActivityReset { terminal } if *terminal == t(1)),
    );
    h.expect("toolu_fail started", |e| started(e, "toolu_fail"));

    // Replaced by a new file (another inode), even a longer one: reset and re-read.
    let tmp = fx.transcript.with_extension("tmp");
    fs::write(
        &tmp,
        bash_line(6) + &bash_line(2) + &bash_line(3) + &bash_line(4),
    )
    .unwrap();
    fs::rename(&tmp, &fx.transcript).unwrap();
    h.expect(
        "ActivityReset after replacement",
        |e| matches!(e, AgentEvent::ActivityReset { terminal } if *terminal == t(1)),
    );
    h.expect("toolu_deny started", |e| started(e, "toolu_deny"));
}

/// A status record claiming `claude-code` with no claude in the foreground labels the terminal
/// and nothing more. The config folder is readable and holds a pidfile for the foreground pid, a
/// transcript and no settings file, so any read the host made would show: a pidfile read as
/// `Session`, the transcript as `Activity`, the settings file as `ConsentNeeded`.
#[test]
fn spoofed_app_without_local_process_reads_nothing() {
    let fx = fixture();
    fs::write(&fx.transcript, bash_line(2) + &bash_line(3)).unwrap();
    let h = fx.start(&MemStore::default(), None, procs("bash"));
    h.claude_in(1);
    h.send(AgentCmd::StatusApp {
        terminal: t(1),
        app: "claude-code".into(),
    });
    let detected = h.expect("Detected", |e| matches!(e, AgentEvent::Detected { .. }));
    assert_eq!(
        detected,
        AgentEvent::Detected {
            terminal: t(1),
            adapter: AdapterId::new(CLAUDE_CODE_ID).unwrap(),
            name: "Claude Code".into(),
        }
    );
    // Past many ticks, when a monitor would have re-read its pidfile.
    let later = h.collect_for(Duration::from_millis(300));
    assert!(
        later
            .iter()
            .all(|e| matches!(e, AgentEvent::Detected { .. })),
        "a spoofed status app caused {later:?}"
    );
}

/// A profile's command is `exec`ed by the login shell, so the foreground pid never changes
/// while the process goes from `sh` to `claude`. The host looks the identity up again on ticks
/// until the profile's monitor sees its agent, which then follows it: its pidfile names the
/// session.
#[test]
fn profile_monitor_follows_its_agent_after_exec() {
    let fx = fixture();
    let p = procs("sh");
    let h = fx.start(&MemStore::default(), None, p.clone());
    h.send(AgentCmd::TerminalStarted {
        terminal: t(1),
        cwd: Some("/w/p".into()),
        profile_adapter: Some(AdapterId::new(CLAUDE_CODE_ID).unwrap()),
    });
    h.send(AgentCmd::Foreground {
        terminal: t(1),
        pid: Some(std::process::id()),
        shell: false,
    });
    h.expect("Detected", |e| matches!(e, AgentEvent::Detected { .. }));
    let before = h.collect_for(Duration::from_millis(500));
    assert!(
        !before
            .iter()
            .any(|e| matches!(e, AgentEvent::Session { .. })),
        "the login shell is no claude: {before:?}"
    );
    p.exec("claude");
    h.expect("Session s-1", |e| session(e, "s-1"));
}

#[test]
fn consent_needed_once_and_never_persists() {
    let fx = fixture();
    let store = MemStore::default();
    let mut h = fx.start(&store, None, procs("claude"));
    h.claude_in(1);
    let ev = h.expect("ConsentNeeded", |e| {
        matches!(e, AgentEvent::ConsentNeeded { .. })
    });
    let integration = fx.adapter().global_integration().unwrap();
    assert_eq!(integration.path, fx.settings().to_str().unwrap());
    assert_eq!(
        ev,
        AgentEvent::ConsentNeeded {
            terminal: t(1),
            adapter: AdapterId::new(CLAUDE_CODE_ID).unwrap(),
            agent_name: "Claude Code".into(),
            integration,
        }
    );
    // A second claude in the same server run is not asked about again.
    h.claude_in(2);
    let seen = h.barrier();
    assert!(
        seen.iter()
            .any(|e| matches!(e, AgentEvent::Detected { terminal, .. } if *terminal == t(2))),
        "{seen:?}"
    );
    assert!(
        !seen
            .iter()
            .any(|e| matches!(e, AgentEvent::ConsentNeeded { .. })),
        "{seen:?}"
    );

    // "Not now" is remembered in memory only.
    h.send(AgentCmd::Consent {
        adapter: AdapterId::new(CLAUDE_CODE_ID).unwrap(),
        choice: ConsentChoiceCore::NotNow,
    });
    h.barrier();
    assert_eq!(store.items(), Vec::new());

    h.send(AgentCmd::Consent {
        adapter: AdapterId::new(CLAUDE_CODE_ID).unwrap(),
        choice: ConsentChoiceCore::Never,
    });
    h.barrier();
    assert_eq!(
        store.items(),
        vec![(AdapterId::new(CLAUDE_CODE_ID).unwrap(), ConsentState::Never)]
    );
    drop(h);

    // A restarted server never asks.
    let mut h = fx.start(&store, None, procs("claude"));
    h.claude_in(1);
    let seen = h.barrier();
    assert!(
        seen.iter()
            .any(|e| matches!(e, AgentEvent::Detected { terminal, .. } if *terminal == t(1))),
        "{seen:?}"
    );
    assert!(
        !seen
            .iter()
            .any(|e| matches!(e, AgentEvent::ConsentNeeded { .. })),
        "{seen:?}"
    );
    assert!(!fx.settings().exists(), "nothing was written");
}

/// A stored `Added` whose hooks are no longer in the file (the user removed them, or Jetty
/// moved) asks again instead of writing silently; one whose hooks are there asks nothing.
#[test]
fn added_but_missing_integration_asks_again() {
    let fx = fixture();
    let store = MemStore::default();
    store
        .save(&[(AdapterId::new(CLAUDE_CODE_ID).unwrap(), ConsentState::Added)])
        .unwrap();
    fs::write(fx.settings(), "{}\n").unwrap();
    let h = fx.start(&store, None, procs("claude"));
    h.claude_in(1);
    h.expect("ConsentNeeded", |e| {
        matches!(e, AgentEvent::ConsentNeeded { .. })
    });
    assert_eq!(fs::read(fx.settings()).unwrap(), b"{}\n");
    drop(h);

    let applied = fx.adapter().apply_integration(Some(b"{}")).unwrap();
    fs::write(fx.settings(), &applied).unwrap();
    let mut h = fx.start(&store, None, procs("claude"));
    h.claude_in(1);
    let seen = h.barrier();
    assert!(
        !seen
            .iter()
            .any(|e| matches!(e, AgentEvent::ConsentNeeded { .. })),
        "{seen:?}"
    );
}

/// An `Add` with no question pending (none asked in this run, or already answered) writes
/// nothing: only an answer to the dialog may change the user's settings.
#[test]
fn consent_add_needs_a_pending_question() {
    let fx = fixture();
    let store = MemStore::default();
    let mut h = fx.start(&store, None, procs("claude"));
    let add = AgentCmd::Consent {
        adapter: AdapterId::new(CLAUDE_CODE_ID).unwrap(),
        choice: ConsentChoiceCore::Add,
    };
    h.send(add.clone());
    let seen = h.barrier();
    assert!(seen.is_empty(), "{seen:?}");
    assert!(!fx.settings().exists(), "no question was asked");
    assert_eq!(store.items(), Vec::new());

    h.ask_consent(1);
    h.send(AgentCmd::Consent {
        adapter: AdapterId::new(CLAUDE_CODE_ID).unwrap(),
        choice: ConsentChoiceCore::NotNow,
    });
    h.send(add);
    h.barrier();
    assert!(!fx.settings().exists(), "the question was answered Not now");
    assert_eq!(store.items(), Vec::new());
}

#[test]
fn settings_write_backs_up_and_is_idempotent() {
    let fx = fixture();
    let store = MemStore::default();
    let original = b"{\n  \"theme\": \"dark\"\n}\n";
    fs::write(fx.settings(), original).unwrap();
    let mut h = fx.start(&store, None, procs("claude"));
    let add = AgentCmd::Consent {
        adapter: AdapterId::new(CLAUDE_CODE_ID).unwrap(),
        choice: ConsentChoiceCore::Add,
    };
    h.ask_consent(1);
    h.send(add.clone());
    let seen = h.barrier();
    assert!(seen.is_empty(), "{seen:?}");

    let written = fs::read(fx.settings()).unwrap();
    assert!(fx.adapter().integration_present(Some(&written)));
    assert!(String::from_utf8_lossy(&written).contains("\"theme\": \"dark\""));
    let saved = backups(&fx.config, "settings.json");
    assert_eq!(saved.len(), 1, "{saved:?}");
    assert_eq!(fs::read(&saved[0]).unwrap(), original);
    assert_eq!(
        store.items(),
        vec![(AdapterId::new(CLAUDE_CODE_ID).unwrap(), ConsentState::Added)]
    );

    // A second Add (no question pending) changes nothing and backs up nothing.
    h.send(add);
    let seen = h.barrier();
    assert!(seen.is_empty(), "{seen:?}");
    assert_eq!(fs::read(fx.settings()).unwrap(), written);
    assert_eq!(backups(&fx.config, "settings.json"), saved);
    assert!(
        !fs::read_dir(&fx.config).unwrap().any(|e| e
            .unwrap()
            .file_name()
            .to_string_lossy()
            .ends_with(".tmp")),
        "no temp file left"
    );
}

#[test]
fn settings_write_creates_a_missing_file() {
    let fx = fixture();
    let store = MemStore::default();
    let mut h = fx.start(&store, None, procs("claude"));
    h.ask_consent(1);
    h.send(AgentCmd::Consent {
        adapter: AdapterId::new(CLAUDE_CODE_ID).unwrap(),
        choice: ConsentChoiceCore::Add,
    });
    let seen = h.barrier();
    assert!(seen.is_empty(), "{seen:?}");
    let written = fs::read(fx.settings()).unwrap();
    assert!(fx.adapter().integration_present(Some(&written)));
    assert_eq!(backups(&fx.config, "settings.json"), Vec::<PathBuf>::new());
    let mode = fs::metadata(fx.settings()).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);
}

#[test]
fn settings_write_keeps_symlink_and_mode() {
    let fx = fixture();
    let dotfiles = fx.dir.path().join("dotfiles");
    fs::create_dir(&dotfiles).unwrap();
    let target = dotfiles.join("claude-settings.json");
    let original = b"{\"model\":\"opus\"}";
    fs::write(&target, original).unwrap();
    fs::set_permissions(&target, fs::Permissions::from_mode(0o640)).unwrap();
    std::os::unix::fs::symlink(&target, fx.settings()).unwrap();

    let mut h = fx.start(&MemStore::default(), None, procs("claude"));
    h.ask_consent(1);
    h.send(AgentCmd::Consent {
        adapter: AdapterId::new(CLAUDE_CODE_ID).unwrap(),
        choice: ConsentChoiceCore::Add,
    });
    let seen = h.barrier();
    assert!(seen.is_empty(), "{seen:?}");

    let link = fs::symlink_metadata(fx.settings()).unwrap();
    assert!(link.file_type().is_symlink(), "the symlink stays a symlink");
    assert_eq!(fs::read_link(fx.settings()).unwrap(), target);
    let written = fs::read(&target).unwrap();
    assert!(fx.adapter().integration_present(Some(&written)));
    let mode = fs::metadata(&target).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o640, "the target keeps its mode");
    let saved = backups(&dotfiles, "claude-settings.json");
    assert_eq!(saved.len(), 1, "the backup sits beside the target");
    assert_eq!(fs::read(&saved[0]).unwrap(), original);
}

#[test]
fn settings_write_refuses_invalid_json() {
    let fx = fixture();
    let store = MemStore::default();
    let original = b"{ \"hooks\": not json";
    fs::write(fx.settings(), original).unwrap();
    let mut h = fx.start(&store, None, procs("claude"));
    h.ask_consent(1);
    h.send(AgentCmd::Consent {
        adapter: AdapterId::new(CLAUDE_CODE_ID).unwrap(),
        choice: ConsentChoiceCore::Add,
    });
    let seen = h.barrier();
    assert!(
        matches!(seen.as_slice(), [AgentEvent::Notice(_)]),
        "{seen:?}"
    );
    assert_eq!(fs::read(fx.settings()).unwrap(), original);
    assert_eq!(backups(&fx.config, "settings.json"), Vec::<PathBuf>::new());
    assert_eq!(store.items(), Vec::new());
}

fn add(adapter: AdapterId) -> AgentCmd {
    AgentCmd::Consent {
        adapter,
        choice: ConsentChoiceCore::Add,
    }
}

fn is_consent_needed(ev: &AgentEvent) -> bool {
    matches!(ev, AgentEvent::ConsentNeeded { .. })
}

/// A failed Add clears the "asked" mark: the next detection by process asks again in the same
/// run, and once the file is fixed the Add succeeds.
#[test]
fn a_failed_add_is_asked_again() {
    let fx = fixture();
    let store = MemStore::default();
    fs::write(fx.settings(), b"{ \"hooks\": not json").unwrap();
    let mut h = fx.start(&store, None, procs("claude"));
    h.ask_consent(1);
    h.send(add(AdapterId::new(CLAUDE_CODE_ID).unwrap()));
    h.expect("a Notice", is_notice);
    fs::write(fx.settings(), "{}\n").unwrap();

    h.claude_in(2);
    h.expect("ConsentNeeded again", is_consent_needed);
    h.send(add(AdapterId::new(CLAUDE_CODE_ID).unwrap()));
    let seen = h.barrier();
    assert!(seen.is_empty(), "{seen:?}");
    let written = fs::read(fx.settings()).unwrap();
    assert!(fx.adapter().integration_present(Some(&written)));
    assert_eq!(
        store.items(),
        vec![(AdapterId::new(CLAUDE_CODE_ID).unwrap(), ConsentState::Added)]
    );
}

/// Two failed Adds, then a good one: the store ends `Added` and one backup exists.
#[test]
fn repeated_failed_adds_then_a_good_one() {
    let fx = fixture();
    let store = MemStore::default();
    fs::write(fx.settings(), b"{ \"hooks\": not json").unwrap();
    let mut h = fx.start(&store, None, procs("claude"));
    h.ask_consent(1);
    for n in 2..=3 {
        h.send(add(AdapterId::new(CLAUDE_CODE_ID).unwrap()));
        h.expect("a Notice", is_notice);
        h.claude_in(n);
        h.expect("ConsentNeeded again", is_consent_needed);
    }
    fs::write(fx.settings(), "{}\n").unwrap();
    h.send(add(AdapterId::new(CLAUDE_CODE_ID).unwrap()));
    let seen = h.barrier();
    assert!(seen.is_empty(), "{seen:?}");
    assert_eq!(
        store.items(),
        vec![(AdapterId::new(CLAUDE_CODE_ID).unwrap(), ConsentState::Added)]
    );
    assert_eq!(backups(&fx.config, "settings.json").len(), 1);
}

/// "Not now" after a failed Add and its second question stays quiet.
#[test]
fn not_now_after_a_failed_add_stays_quiet() {
    let fx = fixture();
    let store = MemStore::default();
    fs::write(fx.settings(), b"{ \"hooks\": not json").unwrap();
    let mut h = fx.start(&store, None, procs("claude"));
    h.ask_consent(1);
    h.send(add(AdapterId::new(CLAUDE_CODE_ID).unwrap()));
    h.expect("a Notice", is_notice);
    h.claude_in(2);
    h.expect("ConsentNeeded again", is_consent_needed);
    h.send(AgentCmd::Consent {
        adapter: AdapterId::new(CLAUDE_CODE_ID).unwrap(),
        choice: ConsentChoiceCore::NotNow,
    });
    h.claude_in(3);
    let seen = h.barrier();
    assert!(!seen.iter().any(is_consent_needed), "{seen:?}");
    assert_eq!(store.items(), Vec::new());
}

/// The failed Add of a panicking adapter is asked again too, and the question is pending once:
/// a second Add without a new question writes nothing.
#[test]
fn a_panicking_apply_is_asked_again() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.json");
    let id = AdapterId::new("s1").unwrap();
    let scripted = Scripted::new("s1")
        .offering(&path)
        .panics_on(Call::ApplyIntegration, 1);
    let mut h = scripted_host(vec![scripted]);
    h.ask_consent(1);
    h.send(add(id.clone()));
    h.expect("a Notice", is_notice);
    h.send(add(id.clone()));
    h.barrier();
    assert!(!path.exists(), "an Add with no pending question is ignored");

    h.claude_in(2);
    h.expect("ConsentNeeded again", is_consent_needed);
    h.send(add(id));
    h.barrier();
    assert!(path.exists(), "the second Add wrote");
}

#[test]
fn settings_write_failure_leaves_original() {
    if jetty_platform::own_euid() == 0 {
        // Root ignores folder permissions; nothing to test.
        return;
    }
    let fx = fixture();
    let store = MemStore::default();
    let original = b"{\"theme\":\"light\"}\n";
    fs::write(fx.settings(), original).unwrap();
    fs::set_permissions(&fx.config, fs::Permissions::from_mode(0o555)).unwrap();
    let mut h = fx.start(&store, None, procs("claude"));
    h.ask_consent(1);
    h.send(AgentCmd::Consent {
        adapter: AdapterId::new(CLAUDE_CODE_ID).unwrap(),
        choice: ConsentChoiceCore::Add,
    });
    let seen = h.barrier();
    fs::set_permissions(&fx.config, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(
        matches!(seen.as_slice(), [AgentEvent::Notice(_)]),
        "{seen:?}"
    );
    assert_eq!(fs::read(fx.settings()).unwrap(), original);
    let names: Vec<String> = fs::read_dir(&fx.config)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    let mut names = names;
    names.sort();
    assert_eq!(names, ["projects", "sessions", "settings.json"]);
    assert_eq!(store.items(), Vec::new());
}

fn hook_line(terminal: u64, session_id: &str) -> String {
    format!(
        "{{\"terminal\":{terminal},\"event\":{{\"hook_event_name\":\"SessionStart\",\"session_id\":\"{session_id}\"}}}}\n"
    )
}

/// A status-app terminal 1; its first hook makes its monitor one started by hook.
fn hook_host(fx: &Fixture, socket: &Path, cfg: AgentHostConfig) -> Host {
    let h = fx.start_with(
        &MemStore::default(),
        Some(socket.to_path_buf()),
        procs("bash"),
        cfg,
    );
    h.send(AgentCmd::TerminalStarted {
        terminal: t(1),
        cwd: None,
        profile_adapter: None,
    });
    h.send(AgentCmd::StatusApp {
        terminal: t(1),
        app: "claude-code".into(),
    });
    h.expect("Detected", |e| matches!(e, AgentEvent::Detected { .. }));
    h
}

#[test]
fn hook_socket_rejects_oversize_and_serves_peers_past_a_silent_one() {
    let fx = fixture();
    let socket = fx.dir.path().join("hooks.sock");
    // A line timeout far above the wait below: a host that served peers one at a time would
    // answer the second only after the silent peer timed out.
    let long = AgentHostConfig::new(
        Duration::from_millis(10),
        Duration::from_millis(20),
        Duration::from_secs(30),
    );
    let h = hook_host(&fx, &socket, long);
    let _silent = UnixStream::connect(&socket).unwrap();

    let mut quick = UnixStream::connect(&socket).unwrap();
    quick.write_all(hook_line(1, "s-quick").as_bytes()).unwrap();
    drop(quick);
    // The first hook replaces the status-app monitor (its reset and detection come first).
    let deadline = Instant::now() + Duration::from_secs(5);
    let got = loop {
        match h
            .rx
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
        {
            Ok(e) if session(&e, "s-quick") => break Ok(e),
            Ok(_) => {}
            Err(e) => break Err(e),
        }
    };
    assert!(
        got.is_ok(),
        "the second peer was not served while the first was silent: {got:?}"
    );

    // A line over 64 KiB is dropped, however valid.
    let pad = "x".repeat(65 * 1024);
    let oversize = format!(
        "{{\"terminal\":1,\"pad\":\"{pad}\",\"event\":{{\"hook_event_name\":\"SessionStart\",\"session_id\":\"s-big\"}}}}\n"
    );
    let mut big = UnixStream::connect(&socket).unwrap();
    let _ = big.write_all(oversize.as_bytes());
    drop(big);

    // After both: a valid line is the next session the host reports.
    let mut after = UnixStream::connect(&socket).unwrap();
    after.write_all(hook_line(1, "s-after").as_bytes()).unwrap();
    drop(after);
    let next = h.expect("next Session", |e| matches!(e, AgentEvent::Session { .. }));
    assert_eq!(
        next,
        AgentEvent::Session {
            terminal: t(1),
            session: AgentSessionId::new("s-after").unwrap(),
        }
    );
}

#[test]
fn hook_peer_slower_than_the_line_timeout_is_closed_and_ignored() {
    let fx = fixture();
    let socket = fx.dir.path().join("hooks.sock");
    let mut h = hook_host(&fx, &socket, SHORT);
    let mut slow = UnixStream::connect(&socket).unwrap();
    // The peer sends nothing until the host, past the line timeout, has closed the connection:
    // end of file or a reset, within WAIT, never a hang.
    slow.set_read_timeout(Some(WAIT)).unwrap();
    let mut buf = [0u8; 1];
    let closed = match slow.read(&mut buf) {
        Ok(n) => n == 0,
        Err(e) => !matches!(
            e.kind(),
            io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
        ),
    };
    assert!(
        closed,
        "the host did not close a silent peer within {WAIT:?}"
    );
    // A line sent after the close is never delivered.
    let _ = slow.write_all(hook_line(1, "s-late").as_bytes());
    let seen = h.barrier();
    assert!(
        !seen.iter().any(|e| session(e, "s-late")),
        "a late line was delivered: {seen:?}"
    );
}

#[test]
fn hook_for_an_unknown_terminal_is_ignored_and_host_drop_removes_socket() {
    let fx = fixture();
    let socket = fx.dir.path().join("hooks.sock");
    let mut h = fx.start(&MemStore::default(), Some(socket.clone()), procs("bash"));
    let mut s = UnixStream::connect(&socket).unwrap();
    s.write_all(hook_line(77, "s-x").as_bytes()).unwrap();
    drop(s);
    assert!(
        h.collect_for(Duration::from_millis(500)).is_empty(),
        "no monitor, no event"
    );
    let seen = h.barrier();
    assert!(seen.is_empty(), "{seen:?}");
    drop(h);
    assert!(!socket.exists(), "the hook socket goes with the host");
}

/// A hook line naming `adapter`, as the hook client sends since hook commands carry the id.
fn hook_line_for(adapter: &str, terminal: u64, session_id: &str) -> String {
    format!(
        "{{\"terminal\":{terminal},\"adapter\":\"{adapter}\",\"event\":{{\"hook_event_name\":\"SessionStart\",\"session_id\":\"{session_id}\"}}}}\n"
    )
}

fn send_line(socket: &Path, line: &str) {
    let mut s = UnixStream::connect(socket).unwrap();
    s.write_all(line.as_bytes()).unwrap();
}

/// Sends `line` and waits for the server to close the connection, which it does after handing the
/// line to the host: the next line then reaches the host after this one.
fn send_line_and_wait(socket: &Path, line: &str) {
    let mut s = UnixStream::connect(socket).unwrap();
    s.write_all(line.as_bytes()).unwrap();
    let mut rest = Vec::new();
    s.read_to_end(&mut rest).unwrap();
}

/// The sessions reported until `last` arrives, and for a short while after it.
fn sessions_through(h: &Host, last: &str) -> Vec<String> {
    let name = |e: &AgentEvent| match e {
        AgentEvent::Session { session, .. } => Some(session.as_str().to_owned()),
        _ => None,
    };
    let mut seen: Vec<String> = Vec::new();
    while !seen.iter().any(|s| s == last) {
        seen.extend(name(&h.expect("Session", |e| name(e).is_some())));
    }
    seen.extend(
        h.collect_for(Duration::from_millis(200))
            .iter()
            .filter_map(name),
    );
    seen
}

#[test]
fn a_hook_for_another_adapter_is_dropped() {
    let fx = fixture();
    let socket = fx.dir.path().join("hooks.sock");
    let h = hook_host(&fx, &socket, SHORT);
    // Terminal 1 runs Claude Code's monitor: a line for another adapter, known or not, never
    // reaches it. Each foreign line is in the host before the accepted one is sent, so a delivered
    // foreign line is reported before `s-claude` and cannot slip past the check.
    send_line_and_wait(&socket, &hook_line_for("generic", 1, "s-generic"));
    send_line_and_wait(&socket, &hook_line_for("codex", 1, "s-codex"));
    send_line(&socket, &hook_line_for("claude-code", 1, "s-claude"));
    assert_eq!(sessions_through(&h, "s-claude"), ["s-claude"]);
}

#[test]
fn a_hook_line_without_an_id_is_still_delivered() {
    let fx = fixture();
    let socket = fx.dir.path().join("hooks.sock");
    let h = hook_host(&fx, &socket, SHORT);
    // The line a hook client from a build before lines named their adapter sends (an older
    // `jetty-server` at another path).
    send_line(&socket, &hook_line(1, "s-bare"));
    assert_eq!(sessions_through(&h, "s-bare"), ["s-bare"]);
}

/// A global hook installed before hook commands named their adapter: its entry is stale, so a
/// stored `Added` asks once more, and Add leaves one Jetty entry per event, carrying the id.
#[test]
fn an_old_global_hook_asks_once_and_add_leaves_one_entry_per_event() {
    let fx = fixture();
    let store = MemStore::default();
    store
        .save(&[(AdapterId::new(CLAUDE_CODE_ID).unwrap(), ConsentState::Added)])
        .unwrap();
    let old = r#"sh -c '[ -n \"$JETTY_HOOK_SOCKET\" ] && [ -x \"/opt/jetty/jetty-server\" ] && exec \"/opt/jetty/jetty-server\" hook; exit 0' 'jetty-server hook'"#;
    let entry = format!(r#"{{"hooks":[{{"type":"command","command":"{old}","async":true}}]}}"#);
    let tool = format!(
        r#"{{"matcher":"Bash","hooks":[{{"type":"command","command":"{old}","async":true}}]}}"#
    );
    let events = [
        ("SessionStart", &entry),
        ("SessionEnd", &entry),
        ("Notification", &entry),
        ("Stop", &entry),
        ("PreToolUse", &tool),
        ("PostToolUse", &tool),
        ("PostToolUseFailure", &tool),
    ];
    let hooks: Vec<String> = events
        .iter()
        .map(|(event, group)| format!(r#""{event}":[{group}]"#))
        .collect();
    fs::write(
        fx.settings(),
        format!(r#"{{"hooks":{{{}}}}}"#, hooks.join(",")),
    )
    .unwrap();

    let mut h = fx.start(&store, None, procs("claude"));
    h.ask_consent(1);
    h.claude_in(2);
    let seen = h.barrier();
    assert!(!seen.iter().any(is_consent_needed), "asked once: {seen:?}");
    h.send(add(AdapterId::new(CLAUDE_CODE_ID).unwrap()));
    let seen = h.barrier();
    assert!(seen.is_empty(), "{seen:?}");

    let written: serde_json::Value =
        serde_json::from_slice(&fs::read(fx.settings()).unwrap()).unwrap();
    for (event, _) in events {
        let commands: Vec<&str> = written["hooks"][event]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|g| g["hooks"].as_array().unwrap().iter())
            .filter_map(|h| h["command"].as_str())
            .collect();
        assert_eq!(commands.len(), 1, "{event}: {commands:?}");
        assert!(
            commands[0].contains("hook claude-code;"),
            "{event}: {}",
            commands[0]
        );
    }
}

#[test]
fn launch_plan_comes_from_the_named_adapter() {
    let fx = fixture();
    let h = fx.start(&MemStore::default(), None, procs("bash"));
    let req = jetty_core::LaunchRequest {
        terminal: t(1),
        argv: vec!["claude".into()],
    };
    let plan = h
        .service
        .launch_plan(&AdapterId::new(CLAUDE_CODE_ID).unwrap(), &req)
        .unwrap();
    assert_eq!(plan.args[0], "--settings");
    assert_eq!(h.service.launch_plan(&AdapterId::generic(), &req), None);
    assert_eq!(
        h.service
            .launch_plan(&AdapterId::new("nobody").unwrap(), &req),
        None
    );
}

/// A zero interval is raised to a floor: the host neither spins on its timers nor stops
/// answering.
#[test]
fn zero_intervals_do_not_spin() {
    let fx = fixture();
    let zero = AgentHostConfig::new(Duration::ZERO, Duration::ZERO, Duration::ZERO);
    let mut h = fx.start_with(&MemStore::default(), None, procs("claude"), zero);
    h.claude_in(1);
    h.expect("Detected", |e| matches!(e, AgentEvent::Detected { .. }));
    // A monitor is running, so both timers are live; the host still answers.
    h.barrier();
}

/// What a [`Scripted`] adapter can be told to panic in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Call {
    Id,
    Name,
    Detect,
    Monitor,
    LaunchPlan,
    Integration,
    GlobalIntegration,
    IntegrationPresent,
    ApplyIntegration,
    FileRoots,
}

/// What a scripted panic carries.
#[derive(Clone, Copy)]
enum Payload {
    Text,
    /// Not a string: `catch_unwind` must cope with any payload.
    Other,
}

/// A small configurable adapter double: it detects a process named `scripted`, offers a global
/// integration at `integration` (a file of the test's choosing), and panics in the calls it is
/// told to, on the call number it is told to (1-based; every other call answers normally).
struct Scripted {
    id: AdapterId,
    name: String,
    integration: Option<GlobalIntegration>,
    panics: Mutex<Vec<(Call, usize, Payload)>>,
    calls: Mutex<HashMap<Call, usize>>,
    roots: Vec<String>,
    /// What the monitor asks for as it starts.
    asks: Vec<AgentOutput>,
    /// The status app it claims a terminal by, when its process is not in the foreground.
    app: Option<String>,
    /// Run inside `apply_integration`, the moment between the host's read of the settings file
    /// and its write: another writer's change.
    on_apply: Option<Box<dyn Fn() + Send + Sync>>,
}

impl Scripted {
    fn new(id: &str) -> Self {
        Self {
            id: AdapterId::new(id).unwrap(),
            name: format!("Scripted {id}"),
            integration: None,
            panics: Mutex::default(),
            calls: Mutex::default(),
            roots: Vec::new(),
            asks: Vec::new(),
            app: None,
            on_apply: None,
        }
    }

    /// Claims a terminal whose status app is `app` (by status app), as well as by process.
    fn claiming_app(mut self, app: &str) -> Self {
        self.app = Some(app.to_owned());
        self
    }

    /// Runs `action` inside `apply_integration`, once: the other writer between read and write.
    fn racing(mut self, action: impl Fn() + Send + Sync + 'static) -> Self {
        let fired = std::sync::atomic::AtomicBool::new(false);
        self.on_apply = Some(Box::new(move || {
            if !fired.swap(true, std::sync::atomic::Ordering::SeqCst) {
                action();
            }
        }));
        self
    }

    /// Grants the file roots `roots`.
    fn rooted(mut self, roots: &[&Path]) -> Self {
        self.roots = roots
            .iter()
            .map(|r| r.to_string_lossy().into_owned())
            .collect();
        self
    }

    /// The monitor starts by asking for `asks`; it reports each answer as a title.
    fn asking(mut self, asks: Vec<AgentOutput>) -> Self {
        self.asks = asks;
        self
    }

    /// Offers a global integration at `path`.
    fn offering(mut self, path: &Path) -> Self {
        self.integration = Some(GlobalIntegration {
            path: path.to_string_lossy().into_owned(),
            addition: "scripted".into(),
        });
        self
    }

    /// Panics with a text payload on call number `nth` of `call`.
    fn panics_on(self, call: Call, nth: usize) -> Self {
        self.panics_with(call, nth, Payload::Text)
    }

    fn panics_with(self, call: Call, nth: usize, payload: Payload) -> Self {
        self.panics.lock().unwrap().push((call, nth, payload));
        self
    }

    /// Counts the call, and panics if it is the scripted one.
    fn enter(&self, call: Call) {
        let n = {
            let mut calls = self.calls.lock().unwrap();
            let n = calls.entry(call).or_default();
            *n += 1;
            *n
        };
        let hit = self
            .panics
            .lock()
            .unwrap()
            .iter()
            .find(|(c, nth, _)| *c == call && *nth == n)
            .map(|(_, _, p)| *p);
        match hit {
            Some(Payload::Text) => panic!("scripted panic in {call:?} call {n}"),
            Some(Payload::Other) => panic_any(7_u8),
            None => {}
        }
    }
}

/// Reports every file answer as a title: `read <path>`, `missing <path>`, `appended <path>`.
struct EchoMonitor;

impl AgentMonitor for EchoMonitor {
    fn handle(&mut self, input: AgentInput) -> Vec<AgentOutput> {
        let title = match input {
            AgentInput::FileRead { path, .. } => format!("read {path}"),
            AgentInput::FileMissing { path } => format!("missing {path}"),
            AgentInput::FileAppended { path, .. } => format!("appended {path}"),
            _ => return Vec::new(),
        };
        vec![AgentOutput::Title(title)]
    }
}

impl AgentAdapter for Scripted {
    fn id(&self) -> AdapterId {
        self.enter(Call::Id);
        self.id.clone()
    }
    fn display_name(&self) -> String {
        self.enter(Call::Name);
        self.name.clone()
    }
    fn detect(&self, cx: &DetectContext) -> Detection {
        self.enter(Call::Detect);
        match &cx.foreground {
            Some(p) if p.name == "scripted" => Detection::ByProcess,
            _ if self.app.is_some() && cx.status_app == self.app => Detection::ByStatusApp,
            _ => Detection::No,
        }
    }
    fn monitor(&self, _cx: MonitorContext) -> (Box<dyn AgentMonitor>, Vec<AgentOutput>) {
        self.enter(Call::Monitor);
        (Box::new(EchoMonitor), self.asks.clone())
    }
    fn file_roots(&self) -> Vec<String> {
        self.enter(Call::FileRoots);
        self.roots.clone()
    }
    fn launch_plan(&self, _req: &LaunchRequest) -> Option<LaunchPlan> {
        self.enter(Call::LaunchPlan);
        Some(LaunchPlan {
            args: vec!["--scripted".into()],
            env: Vec::new(),
        })
    }
    fn integration(&self) -> Option<&dyn AgentIntegration> {
        self.enter(Call::Integration);
        Some(self)
    }
}

impl AgentIntegration for Scripted {
    fn global_integration(&self) -> Option<GlobalIntegration> {
        self.enter(Call::GlobalIntegration);
        self.integration.clone()
    }
    fn integration_present(&self, current: Option<&[u8]>) -> bool {
        self.enter(Call::IntegrationPresent);
        current.is_some_and(|b| b.starts_with(b"scripted"))
    }
    fn apply_integration(&self, _current: Option<&[u8]>) -> Result<Vec<u8>, IntegrationError> {
        self.enter(Call::ApplyIntegration);
        if let Some(action) = &self.on_apply {
            action();
        }
        Ok(b"scripted".to_vec())
    }
    /// The host never reduces hooks: the hook client does.
    fn reduce_hook(&self, _payload: &[u8]) -> Option<Vec<u8>> {
        None
    }
}

/// A host over `adapters` and the generic one, with `scripted` in the foreground of the test's
/// own pid.
fn scripted_host(adapters: Vec<Scripted>) -> Host {
    let mut all: Vec<Arc<dyn AgentAdapter>> = adapters
        .into_iter()
        .map(|a| Arc::new(a) as Arc<dyn AgentAdapter>)
        .collect();
    all.push(Arc::new(GenericAdapter::new()));
    start_adapters(
        all,
        &MemStore::default(),
        None,
        Box::new(procs("scripted")),
        SHORT,
    )
}

/// Detection asks adapters in the order they were registered, so the first that claims wins.
#[test]
fn detection_follows_registration_order() {
    // An adapter whose id is "generic" is no special case: only registration order counts.
    for order in [["s1", "s2"], ["s2", "s1"], ["generic", "s1"]] {
        let h = scripted_host(order.iter().map(|id| Scripted::new(id)).collect());
        h.claude_in(1);
        let detected = h.expect("Detected", is_detected);
        assert_eq!(
            detected,
            AgentEvent::Detected {
                terminal: t(1),
                adapter: AdapterId::new(order[0]).unwrap(),
                name: format!("Scripted {}", order[0]),
            },
            "registered {order:?}"
        );
    }
}

fn is_detected(ev: &AgentEvent) -> bool {
    matches!(ev, AgentEvent::Detected { .. })
}

/// A monitor is kept across a change to a status-app claim only when the same adapter makes it:
/// adapter A runs a terminal by process, the process exits, and adapter B claims the terminal by
/// its status app, so A's monitor is replaced by B's.
#[test]
fn a_status_app_claim_by_another_adapter_replaces_the_monitor() {
    let p = procs("scripted");
    let mut h = start_adapters(
        vec![
            Arc::new(Scripted::new("s1")),
            Arc::new(Scripted::new("s2").claiming_app("s2-app")),
            Arc::new(GenericAdapter::new()),
        ],
        &MemStore::default(),
        None,
        Box::new(p.clone()),
        SHORT,
    );
    h.claude_in(1);
    let detected = h.expect("Detected", is_detected);
    assert!(
        matches!(&detected, AgentEvent::Detected { adapter, .. } if adapter.as_str() == "s1"),
        "{detected:?}"
    );
    h.send(AgentCmd::StatusApp {
        terminal: t(1),
        app: "s2-app".into(),
    });
    p.exec("bash");
    h.send(AgentCmd::Foreground {
        terminal: t(1),
        pid: Some(std::process::id()),
        shell: false,
    });
    let seen = h.barrier();
    let reset = seen
        .iter()
        .position(|e| matches!(e, AgentEvent::ActivityReset { terminal } if *terminal == t(1)));
    let by_b = seen.iter().position(|e| {
        matches!(e, AgentEvent::Detected { terminal, adapter, .. }
            if *terminal == t(1) && adapter.as_str() == "s2")
    });
    assert!(
        matches!((reset, by_b), (Some(r), Some(b)) if r < b),
        "A's monitor was kept: {seen:?}"
    );
}

fn is_notice(ev: &AgentEvent) -> bool {
    matches!(ev, AgentEvent::Notice(_))
}

#[test]
fn a_panic_in_identity_leaves_the_other_adapters_working() {
    let (a, b) = (
        Scripted::new("no-id").panics_on(Call::Id, 1),
        // A payload that is not a string, and in the name rather than the id.
        Scripted::new("no-name").panics_with(Call::Name, 1, Payload::Other),
    );
    let fx = fixture();
    let mut h = start_adapters(
        vec![
            Arc::new(a),
            Arc::new(b),
            Arc::new(GenericAdapter::new()),
            Arc::new(fx.adapter()),
        ],
        &MemStore::default(),
        None,
        Box::new(procs("claude")),
        SHORT,
    );
    h.claude_in(1);
    let ev = h.expect("Detected", is_detected);
    assert_eq!(
        ev,
        AgentEvent::Detected {
            terminal: t(1),
            adapter: AdapterId::new(CLAUDE_CODE_ID).unwrap(),
            name: "Claude Code".into(),
        }
    );
    // The host is alive and the generic adapter still answers.
    h.barrier();
}

#[test]
fn a_panic_in_the_consent_offer_asks_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let scripted = Scripted::new("s1")
        .offering(&dir.path().join("settings.json"))
        .panics_on(Call::GlobalIntegration, 1);
    let mut h = scripted_host(vec![scripted]);
    h.claude_in(1);
    h.expect("Detected", is_detected);
    let seen = h.barrier();
    assert!(seen.is_empty(), "{seen:?}");
}

#[test]
fn a_panic_in_integration_asks_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let scripted = Scripted::new("s1")
        .offering(&dir.path().join("settings.json"))
        .panics_on(Call::Integration, 1);
    let mut h = scripted_host(vec![scripted]);
    h.claude_in(1);
    h.expect("Detected", is_detected);
    let seen = h.barrier();
    assert!(seen.is_empty(), "{seen:?}");
}

/// The second `integration` call is the one the consent answer makes: its panic is a failed Add.
#[test]
fn a_panic_in_integration_while_answering_add_is_a_failed_add() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.json");
    let scripted = Scripted::new("s1")
        .offering(&path)
        .panics_on(Call::Integration, 2);
    let mut h = scripted_host(vec![scripted]);
    h.ask_consent(1);
    h.send(AgentCmd::Consent {
        adapter: AdapterId::new("s1").unwrap(),
        choice: ConsentChoiceCore::Add,
    });
    let AgentEvent::Notice(text) = h.expect("a Notice", is_notice) else {
        unreachable!()
    };
    assert!(text.contains("Could not add"), "{text}");
    assert!(!path.exists(), "nothing was written");
    let seen = h.barrier();
    assert!(
        seen.iter().all(|e| !is_notice(e)),
        "one Notice only: {seen:?}"
    );
}

#[test]
fn a_panic_in_integration_present_asks_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let scripted = Scripted::new("s1")
        .offering(&dir.path().join("settings.json"))
        .panics_on(Call::IntegrationPresent, 1);
    let mut h = scripted_host(vec![scripted]);
    h.claude_in(1);
    h.expect("Detected", is_detected);
    let seen = h.barrier();
    assert!(seen.is_empty(), "{seen:?}");
}

#[test]
fn a_panic_in_apply_is_a_failed_add() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.json");
    let scripted = Scripted::new("s1")
        .offering(&path)
        .panics_on(Call::ApplyIntegration, 1);
    let mut h = scripted_host(vec![scripted]);
    h.ask_consent(1);
    h.send(AgentCmd::Consent {
        adapter: AdapterId::new("s1").unwrap(),
        choice: ConsentChoiceCore::Add,
    });
    let AgentEvent::Notice(text) = h.expect("a Notice", is_notice) else {
        unreachable!()
    };
    assert!(text.contains("Could not add"), "{text}");
    assert!(!path.exists(), "nothing was written");
    h.barrier();
}

/// The second `global_integration` call is the one the consent answer makes: its panic leaves
/// a failed Add with its Notice, not a dead host or a silent one.
#[test]
fn a_panic_on_the_second_call_only_does_not_end_the_host() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.json");
    let scripted = Scripted::new("s1")
        .offering(&path)
        .panics_on(Call::GlobalIntegration, 2);
    let mut h = scripted_host(vec![scripted]);
    h.ask_consent(1);
    h.send(AgentCmd::Consent {
        adapter: AdapterId::new("s1").unwrap(),
        choice: ConsentChoiceCore::Add,
    });
    let AgentEvent::Notice(text) = h.expect("a Notice", is_notice) else {
        unreachable!()
    };
    assert!(text.contains("Could not add"), "{text}");
    assert!(!path.exists());
    let seen = h.barrier();
    assert!(
        seen.iter().all(|e| !is_notice(e)),
        "one Notice only: {seen:?}"
    );
}

#[test]
fn launch_plan_panic_gives_no_plan() {
    let host = scripted_host(vec![Scripted::new("s1").panics_on(Call::LaunchPlan, 1)]);
    let req = LaunchRequest {
        terminal: t(1),
        argv: vec!["x".into()],
    };
    let id = AdapterId::new("s1").unwrap();
    assert_eq!(host.service.launch_plan(&id, &req), None);
    // Only the first call panicked.
    assert_eq!(
        host.service.launch_plan(&id, &req).map(|p| p.args),
        Some(vec!["--scripted".to_owned()])
    );
}

/// A processes lookup that panics: a call the host does not guard, so the host thread ends.
struct PanicProcs;

impl ProcessLookup for PanicProcs {
    fn foreground(&self, _pid: u32) -> Option<ForegroundProcess> {
        panic!("scripted panic in the process lookup");
    }
}

#[test]
fn a_dead_host_thread_sends_one_notice() {
    let fx = fixture();
    let h = start_adapters(
        vec![Arc::new(GenericAdapter::new()), Arc::new(fx.adapter())],
        &MemStore::default(),
        None,
        Box::new(PanicProcs),
        SHORT,
    );
    h.claude_in(1);
    let AgentEvent::Notice(text) = h.expect("a Notice", is_notice) else {
        unreachable!()
    };
    assert!(text.contains("stopped"), "{text}");
    assert!(text.contains("restarts"), "{text}");
    // Later calls return at once and never panic; no second notice.
    for n in 2..50 {
        h.claude_in(n);
    }
    h.send(AgentCmd::TerminalEnded { terminal: t(1) });
    let plan = h.service.launch_plan(
        &AdapterId::new(CLAUDE_CODE_ID).unwrap(),
        &LaunchRequest {
            terminal: t(1),
            argv: vec!["claude".into()],
        },
    );
    assert!(plan.is_some(), "launch plans do not need the thread");
    let seen = h.collect_for(Duration::from_millis(200));
    assert!(seen.iter().all(|e| !is_notice(e)), "{seen:?}");
}

/// A sink that panics on a notice: the host thread ends; the process lives.
struct PanicOnNotice(Sender<()>);

impl AgentSink for PanicOnNotice {
    fn event(&self, ev: AgentEvent) {
        if is_notice(&ev) {
            let _ = self.0.send(());
            panic!("scripted panic in the sink");
        }
    }
}

#[test]
fn a_sink_that_panics_on_the_notice_does_not_abort_the_process() {
    let (tx, rx) = unbounded();
    let host = AgentHost::start_with(
        vec![Arc::new(GenericAdapter::new())],
        Box::new(MemStore::default()),
        None,
        Arc::new(PanicOnNotice(tx)),
        Box::new(PanicProcs),
        SHORT,
    )
    .unwrap();
    host.send(AgentCmd::TerminalStarted {
        terminal: t(1),
        cwd: None,
        profile_adapter: None,
    });
    host.send(AgentCmd::Foreground {
        terminal: t(1),
        pid: Some(std::process::id()),
        shell: false,
    });
    rx.recv_timeout(WAIT).unwrap();
    host.send(AgentCmd::TerminalEnded { terminal: t(1) });
}

#[test]
fn a_healthy_monitor_keeps_streaming_when_another_terminal_adapter_panics() {
    let fx = fixture();
    let scripted = Scripted::new("s1").panics_on(Call::Monitor, 1);
    let ps = procs("claude");
    ps.0.lock().unwrap().insert(
        424_242,
        ForegroundProcess {
            pid: 424_242,
            name: "scripted".into(),
            argv: vec!["scripted".into()],
            start_ticks: 1,
            ..ForegroundProcess::default()
        },
    );
    let mut h = start_adapters(
        vec![
            Arc::new(GenericAdapter::new()),
            Arc::new(scripted),
            Arc::new(fx.adapter()),
        ],
        &MemStore::default(),
        None,
        Box::new(ps),
        SHORT,
    );
    h.claude_in(1);
    h.expect("Detected", is_detected);
    h.expect("Session s-1", |e| session(e, "s-1"));
    h.send(AgentCmd::TerminalStarted {
        terminal: t(2),
        cwd: None,
        profile_adapter: None,
    });
    h.send(AgentCmd::Foreground {
        terminal: t(2),
        pid: Some(424_242),
        shell: false,
    });
    h.barrier();
    append(&fx.transcript, &(bash_line(2) + &bash_line(3)));
    h.expect("Activity", is_activity);
}

fn reset_or_detected(e: &AgentEvent) -> bool {
    matches!(
        e,
        AgentEvent::ActivityReset { .. } | AgentEvent::Detected { .. } | AgentEvent::Ended { .. }
    )
}

/// Claude with activity shown, a status record naming it, then the process exits to a shell:
/// the status app alone still claims the terminal, so its monitor and activity stay.
fn exited_to_status_app() -> (Fixture, FakeProcs, Host) {
    let fx = fixture();
    let p = procs("claude");
    let mut h = fx.start(&MemStore::default(), None, p.clone());
    append(&fx.transcript, &(bash_line(2) + &bash_line(3)));
    h.claude_in(1);
    h.expect("toolu_pass started", |e| started(e, "toolu_pass"));
    h.send(AgentCmd::StatusApp {
        terminal: t(1),
        app: "claude-code".into(),
    });
    p.exec("bash");
    h.send(AgentCmd::Foreground {
        terminal: t(1),
        pid: Some(std::process::id()),
        shell: false,
    });
    let seen = h.barrier();
    assert!(
        !seen.iter().any(reset_or_detected),
        "the exit changed the monitor: {seen:?}"
    );
    (fx, p, h)
}

#[test]
fn agent_exit_with_a_status_app_keeps_the_activity() {
    let (_fx, _p, mut h) = exited_to_status_app();
    let later = h.barrier();
    assert!(!later.iter().any(reset_or_detected), "{later:?}");
}

#[test]
fn agent_started_again_after_a_status_app_exit_keeps_the_activity() {
    let (fx, p, mut h) = exited_to_status_app();
    p.exec("claude");
    h.send(AgentCmd::Foreground {
        terminal: t(1),
        pid: Some(std::process::id()),
        shell: false,
    });
    // Its pidfile is followed again (it now names another session); nothing restarted.
    let pid = std::process::id();
    fs::write(
        fx.config.join(format!("sessions/{pid}.json")),
        format!(r#"{{"pid":{pid},"sessionId":"s-2","cwd":"/w/p"}}"#),
    )
    .unwrap();
    fs::write(fx.config.join("projects/-w-p/s-2.jsonl"), bash_line(4)).unwrap();
    h.expect("Session s-2", |e| session(e, "s-2"));
    h.expect("toolu_fail started", |e| started(e, "toolu_fail"));
    let seen = h.barrier();
    assert!(!seen.iter().any(reset_or_detected), "{seen:?}");
}

#[test]
fn clearing_the_status_app_after_an_exit_ends_the_agent() {
    let (_fx, _p, mut h) = exited_to_status_app();
    h.send(AgentCmd::StatusApp {
        terminal: t(1),
        app: String::new(),
    });
    let seen = h.barrier();
    assert!(
        seen.iter()
            .any(|e| matches!(e, AgentEvent::Ended { terminal } if *terminal == t(1))),
        "{seen:?}"
    );
}

#[test]
fn a_spoofed_app_then_a_real_process_restarts_and_reads() {
    let fx = fixture();
    fs::write(&fx.transcript, bash_line(2) + &bash_line(3)).unwrap();
    let p = procs("bash");
    let h = fx.start(&MemStore::default(), None, p.clone());
    h.claude_in(1);
    h.send(AgentCmd::StatusApp {
        terminal: t(1),
        app: "claude-code".into(),
    });
    h.expect("Detected", |e| matches!(e, AgentEvent::Detected { .. }));
    p.exec("claude");
    h.send(AgentCmd::Foreground {
        terminal: t(1),
        pid: Some(std::process::id()),
        shell: false,
    });
    h.expect("ActivityReset", |e| {
        matches!(e, AgentEvent::ActivityReset { .. })
    });
    h.expect("toolu_pass started", |e| started(e, "toolu_pass"));
}

fn titled(ev: &AgentEvent, want: &str) -> bool {
    matches!(ev, AgentEvent::Title { title, .. } if title == want)
}

fn read_of(p: &Path) -> AgentOutput {
    AgentOutput::Read {
        path: p.to_string_lossy().into_owned(),
        max_bytes: 1024 * 1024,
    }
}

fn watch_of(p: &Path) -> AgentOutput {
    AgentOutput::Watch {
        path: p.to_string_lossy().into_owned(),
    }
}

#[test]
fn a_read_outside_the_roots_is_missing() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("root");
    fs::create_dir(&root).unwrap();
    let inside = root.join("in.txt");
    let outside = dir.path().join("out.txt");
    fs::write(&inside, "a").unwrap();
    fs::write(&outside, "secret").unwrap();
    let escaping = root.join("../out.txt");
    let sibling = dir.path().join("root-evil");
    fs::create_dir(&sibling).unwrap();
    fs::write(sibling.join("x"), "x").unwrap();
    let scripted = Scripted::new("s1").rooted(&[&root]).asking(vec![
        read_of(&outside),
        read_of(&escaping),
        read_of(&sibling.join("x")),
        read_of(Path::new("relative.txt")),
        read_of(&inside),
    ]);
    let h = scripted_host(vec![scripted]);
    h.claude_in(1);
    let last = format!("read {}", inside.to_string_lossy());
    let seen = h.collect_until("the last answer", |e| titled(e, &last));
    let titles: Vec<&str> = seen
        .iter()
        .filter_map(|e| match e {
            AgentEvent::Title { title, .. } => Some(title.as_str()),
            _ => None,
        })
        .collect();
    let path = |p: &Path| p.to_string_lossy().into_owned();
    assert_eq!(
        titles,
        [
            format!("missing {}", path(&outside)),
            format!("missing {}", path(&escaping)),
            format!("missing {}", path(&sibling.join("x"))),
            "missing relative.txt".to_owned(),
            format!("read {}", path(&inside)),
        ]
    );
}

#[test]
fn a_relative_root_is_dropped_and_the_others_still_apply() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("f.txt");
    fs::write(&file, "a").unwrap();
    let scripted = Scripted::new("s1")
        .rooted(&[Path::new("relative"), dir.path()])
        .asking(vec![read_of(Path::new("relative/x.txt")), read_of(&file)]);
    let h = scripted_host(vec![scripted]);
    h.claude_in(1);
    let last = format!("read {}", file.to_string_lossy());
    let seen = h.collect_until("the last answer", |e| titled(e, &last));
    let titles: Vec<&str> = seen
        .iter()
        .filter_map(|e| match e {
            AgentEvent::Title { title, .. } => Some(title.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(titles, ["missing relative/x.txt", last.as_str()]);
}

#[test]
fn an_adapter_with_no_roots_reads_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("f.txt");
    fs::write(&file, "a").unwrap();
    let scripted = Scripted::new("s1").asking(vec![read_of(&file)]);
    let h = scripted_host(vec![scripted]);
    h.claude_in(1);
    h.expect("missing", |e| {
        titled(e, &format!("missing {}", file.to_string_lossy()))
    });
}

#[test]
fn a_panic_in_file_roots_leaves_the_adapter_with_none() {
    // Only the Call enum names panics; a root-less adapter is the same state the guard falls
    // back to, so this asserts the observable outcome of a failed lookup elsewhere.
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("f.txt");
    fs::write(&file, "a").unwrap();
    let scripted = Scripted::new("s1")
        .rooted(&[dir.path()])
        .panics_on(Call::FileRoots, 1)
        .asking(vec![read_of(&file)]);
    let h = scripted_host(vec![scripted]);
    h.claude_in(1);
    h.expect("missing", |e| {
        titled(e, &format!("missing {}", file.to_string_lossy()))
    });
}

#[test]
fn a_watch_outside_the_roots_never_delivers() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("root");
    fs::create_dir(&root).unwrap();
    let inside = root.join("in.log");
    let outside = dir.path().join("out.log");
    fs::write(&inside, "a").unwrap();
    fs::write(&outside, "secret").unwrap();
    let scripted = Scripted::new("s1")
        .rooted(&[&root])
        .asking(vec![watch_of(&outside), watch_of(&inside)]);
    let h = scripted_host(vec![scripted]);
    h.claude_in(1);
    h.expect("the inside watch", |e| {
        titled(e, &format!("appended {}", inside.to_string_lossy()))
    });
    append(&outside, "more");
    let seen = h.collect_for(Duration::from_millis(300));
    assert!(
        !seen
            .iter()
            .any(|e| matches!(e, AgentEvent::Title { title, .. }
            if title.contains("out.log"))),
        "{seen:?}"
    );
}

/// `<root>/link/../x` names `<root>/x` lexically but the kernel opens the folder above `link`'s
/// target: the host must open what it checked.
#[test]
fn a_dotdot_after_a_symlink_does_not_escape_the_roots() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("root");
    let elsewhere = dir.path().join("elsewhere");
    fs::create_dir(&root).unwrap();
    fs::create_dir(&elsewhere).unwrap();
    std::os::unix::fs::symlink(&elsewhere, root.join("link")).unwrap();
    // The kernel resolves `root/link/..` to `dir`, so this is the file it would read.
    fs::write(dir.path().join("x"), "secret").unwrap();
    let tricky = root.join("link/../x");
    let inside = root.join("in.txt");
    fs::write(&inside, "a").unwrap();
    let scripted = Scripted::new("s1").rooted(&[&root]).asking(vec![
        read_of(&tricky),
        watch_of(&tricky),
        read_of(&inside),
    ]);
    let h = scripted_host(vec![scripted]);
    h.claude_in(1);
    let last = format!("read {}", inside.to_string_lossy());
    let seen = h.collect_until("the last answer", |e| titled(e, &last));
    let tricky = tricky.to_string_lossy().into_owned();
    assert!(
        seen.iter().any(|e| titled(e, &format!("missing {tricky}"))),
        "{seen:?}"
    );
    let more = h.collect_for(Duration::from_millis(200));
    assert!(
        !seen.iter().chain(&more).any(|e| matches!(e,
            AgentEvent::Title { title, .. } if title.starts_with("read ") && title.contains("link")
                || title.starts_with("appended"))),
        "{seen:?} {more:?}"
    );
}

/// A title, command text and command output over the host's caps reach the sink cut, on a
/// character boundary: multi-byte characters sit across each cap.
#[test]
fn agent_text_is_cut_before_the_sink() {
    let key = || ActivityKey::new("k").unwrap();
    let title = "\u{e9}".repeat(MAX_TITLE_CHARS + 5);
    let command = "\u{e9}".repeat(MAX_COMMAND_TEXT_CHARS + 5);
    // `\u{e9}` is two bytes: the cap falls in the middle of the last character kept.
    let output = format!("{}\u{e9}tail", "a".repeat(MAX_OUTPUT_BYTES - 1));
    let scripted = Scripted::new("s1").asking(vec![
        AgentOutput::Title(title),
        AgentOutput::Activity(ActivityEvent::CommandStarted {
            key: key(),
            command,
            at_unix_ms: None,
        }),
        AgentOutput::Activity(ActivityEvent::CommandFinished {
            key: key(),
            outcome: CommandOutcome::Passed,
            output,
            at_unix_ms: None,
        }),
    ]);
    let h = scripted_host(vec![scripted]);
    h.claude_in(1);
    let seen = h.collect_until("the activity", is_activity);
    let title = seen
        .iter()
        .find_map(|e| match e {
            AgentEvent::Title { title, .. } => Some(title.clone()),
            _ => None,
        })
        .expect("a title");
    assert_eq!(title, "\u{e9}".repeat(MAX_TITLE_CHARS));
    let Some(AgentEvent::Activity { events, .. }) = seen.last() else {
        panic!("{seen:?}");
    };
    let [
        ActivityEvent::CommandStarted { command, .. },
        ActivityEvent::CommandFinished { output, .. },
    ] = events.as_slice()
    else {
        panic!("{events:?}");
    };
    assert_eq!(*command, "\u{e9}".repeat(MAX_COMMAND_TEXT_CHARS));
    assert_eq!(*output, "a".repeat(MAX_OUTPUT_BYTES - 1));
}

/// A cut text gives back the memory past its cap: a 16 MiB output cut to 4 MiB does not hold
/// 16 MiB through the router's channel.
#[test]
fn a_cut_agent_text_frees_its_excess() {
    const MARGIN: usize = 64;
    let key = || ActivityKey::new("k").unwrap();
    let scripted = Scripted::new("s1").asking(vec![
        AgentOutput::Title("t".repeat(MAX_TITLE_CHARS * 4)),
        AgentOutput::Activity(ActivityEvent::CommandStarted {
            key: key(),
            command: "c".repeat(MAX_COMMAND_TEXT_CHARS * 4),
            at_unix_ms: None,
        }),
        AgentOutput::Activity(ActivityEvent::CommandFinished {
            key: key(),
            outcome: CommandOutcome::Passed,
            output: "o".repeat(MAX_OUTPUT_BYTES * 4),
            at_unix_ms: None,
        }),
    ]);
    let h = scripted_host(vec![scripted]);
    h.claude_in(1);
    let mut seen = h.collect_until("the activity", is_activity);
    let Some(AgentEvent::Activity { events, .. }) = seen.pop() else {
        panic!("{seen:?}");
    };
    let title = seen
        .into_iter()
        .find_map(|e| match e {
            AgentEvent::Title { title, .. } => Some(title),
            _ => None,
        })
        .expect("a title");
    assert_eq!(title.len(), MAX_TITLE_CHARS);
    assert!(
        title.capacity() <= MAX_TITLE_CHARS + MARGIN,
        "title holds {}",
        title.capacity()
    );
    let [
        ActivityEvent::CommandStarted { command, .. },
        ActivityEvent::CommandFinished { output, .. },
    ] = events.as_slice()
    else {
        panic!("{events:?}");
    };
    assert_eq!(command.len(), MAX_COMMAND_TEXT_CHARS);
    assert!(
        command.capacity() <= MAX_COMMAND_TEXT_CHARS + MARGIN,
        "command holds {}",
        command.capacity()
    );
    assert_eq!(output.len(), MAX_OUTPUT_BYTES);
    assert!(
        output.capacity() <= MAX_OUTPUT_BYTES + MARGIN,
        "output holds {}",
        output.capacity()
    );
}

/// The shape of every "changed between read and rename" case: the other writer's change runs
/// inside `apply_integration`; the Add is refused with the one Notice, the other writer's result
/// is left as `after` says, nothing is backed up, and the next detection asks again and writes.
fn assert_refused_then_asked_again(
    dir: &tempfile::TempDir,
    scripted: Scripted,
    visible: &Path,
    after: impl Fn(),
) {
    let id = AdapterId::new("s1").unwrap();
    let mut h = scripted_host(vec![scripted]);
    h.ask_consent(1);
    h.send(add(id.clone()));
    let AgentEvent::Notice(text) = h.expect("a Notice", is_notice) else {
        unreachable!()
    };
    assert!(text.contains("Could not add"), "{text}");
    // The change check refused it, not a panic in the racing action (which also says "Could not add").
    assert!(
        text.contains("changed while Jetty prepared the change"),
        "{text}"
    );
    after();
    let seen = h.barrier();
    assert!(seen.iter().all(|e| !is_notice(e)), "one Notice: {seen:?}");
    let names: Vec<String> = fs::read_dir(dir.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert!(
        names
            .iter()
            .all(|n| !n.contains("jetty-backup") && !n.contains(".tmp")),
        "no backup or temp file: {names:?}"
    );

    h.claude_in(2);
    h.expect("ConsentNeeded again", is_consent_needed);
    h.send(add(id));
    h.barrier();
    assert_eq!(
        fs::read(visible).unwrap(),
        b"scripted",
        "the second Add wrote"
    );
}

#[test]
fn a_file_changed_since_it_was_read_is_not_overwritten() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.json");
    fs::write(&path, b"{\"theme\":\"dark\"}").unwrap();
    let theirs: &[u8] = b"{\"theme\":\"light\",\"other\":true}";
    let p = path.clone();
    let scripted = Scripted::new("s1")
        .offering(&path)
        .racing(move || fs::write(&p, theirs).unwrap());
    assert_refused_then_asked_again(&dir, scripted, &path, || {
        assert_eq!(
            fs::read(&path).unwrap(),
            theirs,
            "the other writer's bytes survive"
        );
    });
}

/// An in-place rewrite of the same length that sets the modification time back leaves the file's
/// identity, size and modification time as they were; only the change time (which a user cannot
/// set) tells it apart.
#[test]
fn a_rewrite_that_kept_the_inode_size_and_mtime_is_not_overwritten() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.json");
    fs::write(&path, b"{\"theme\":\"dark\"}").unwrap();
    let theirs: &[u8] = b"{\"theme\":\"mono\"}";
    let p = path.clone();
    let scripted = Scripted::new("s1").offering(&path).racing(move || {
        let meta = fs::metadata(&p).unwrap();
        let (modified, before) = (
            meta.modified().unwrap(),
            jetty_platform::file_change_time(&meta),
        );
        let f = fs::OpenOptions::new().write(true).open(&p).unwrap();
        // Rewrite until the change time moves: on a tick-granular clock the first write can land
        // in the tick the stamp was taken in (spins, no sleep).
        let start = Instant::now();
        loop {
            f.write_all_at(theirs, 0).unwrap();
            let now = jetty_platform::file_change_time(&f.metadata().unwrap());
            assert!(start.elapsed() < WAIT, "the change time never moved");
            if now != before {
                break;
            }
        }
        f.set_times(fs::FileTimes::new().set_modified(modified))
            .unwrap();
    });
    assert_refused_then_asked_again(&dir, scripted, &path, || {
        assert_eq!(
            fs::read(&path).unwrap(),
            theirs,
            "the other writer's bytes survive"
        );
    });
}

#[test]
fn a_file_created_since_it_was_found_missing_is_not_overwritten() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.json");
    let p = path.clone();
    let scripted = Scripted::new("s1")
        .offering(&path)
        .racing(move || fs::write(&p, b"{}").unwrap());
    assert_refused_then_asked_again(&dir, scripted, &path, || {
        assert_eq!(fs::read(&path).unwrap(), b"{}");
    });
}

#[test]
fn a_file_deleted_since_it_was_read_is_not_written() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.json");
    fs::write(&path, b"{}").unwrap();
    let p = path.clone();
    let scripted = Scripted::new("s1")
        .offering(&path)
        .racing(move || fs::remove_file(&p).unwrap());
    assert_refused_then_asked_again(&dir, scripted, &path, || {
        assert!(!path.exists(), "nothing was written over the deletion");
    });
}

#[test]
fn a_file_replaced_by_another_since_it_was_read_is_not_overwritten() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.json");
    fs::write(&path, b"{}").unwrap();
    // The same size and bytes, a new file: only its identity differs.
    let (p, side) = (path.clone(), dir.path().join("side"));
    let scripted = Scripted::new("s1").offering(&path).racing(move || {
        fs::write(&side, b"{}").unwrap();
        fs::rename(&side, &p).unwrap();
    });
    assert_refused_then_asked_again(&dir, scripted, &path, || {
        assert_eq!(fs::read(&path).unwrap(), b"{}");
    });
}

#[test]
fn a_symlink_swapped_in_since_it_was_read_is_not_followed() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.json");
    let elsewhere = dir.path().join("elsewhere.json");
    fs::write(&path, b"{}").unwrap();
    fs::write(&elsewhere, b"{}").unwrap();
    let (p, e) = (path.clone(), elsewhere.clone());
    let scripted = Scripted::new("s1").offering(&path).racing(move || {
        fs::remove_file(&p).unwrap();
        std::os::unix::fs::symlink(&e, &p).unwrap();
    });
    assert_refused_then_asked_again(&dir, scripted, &path, || {
        assert_eq!(
            fs::read(&elsewhere).unwrap(),
            b"{}",
            "the link's target is untouched"
        );
    });
}

#[test]
fn a_symlinked_settings_file_changed_since_it_was_read_is_not_overwritten() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("target.json");
    let path = dir.path().join("settings.json");
    fs::write(&target, b"{\"a\":1}").unwrap();
    std::os::unix::fs::symlink(&target, &path).unwrap();
    let theirs: &[u8] = b"{\"a\":1,\"b\":2}";
    let t = target.clone();
    let scripted = Scripted::new("s1")
        .offering(&path)
        .racing(move || fs::write(&t, theirs).unwrap());
    assert_refused_then_asked_again(&dir, scripted, &path, || {
        assert_eq!(fs::read(&target).unwrap(), theirs);
        assert!(
            fs::symlink_metadata(&path)
                .unwrap()
                .file_type()
                .is_symlink()
        );
    });
}

#[test]
fn only_the_newest_backups_are_kept() {
    let fx = fixture();
    fs::write(fx.settings(), b"{\"theme\":\"dark\"}").unwrap();
    for n in 1..=5 {
        fs::write(
            fx.config.join(format!("settings.json.jetty-backup-{n}")),
            format!("old {n}"),
        )
        .unwrap();
    }
    // Never deleted: a look-alike name, a folder with a backup's name, another file's backup.
    let lookalike = fx.config.join("settings.json.jetty-backup-12x");
    let folder = fx.config.join("settings.json.jetty-backup-99999");
    let other = fx.config.join("other.json.jetty-backup-1");
    fs::write(&lookalike, b"keep").unwrap();
    fs::create_dir(&folder).unwrap();
    fs::write(&other, b"keep").unwrap();

    let mut h = fx.start(&MemStore::default(), None, procs("claude"));
    h.ask_consent(1);
    h.send(AgentCmd::Consent {
        adapter: AdapterId::new(CLAUDE_CODE_ID).unwrap(),
        choice: ConsentChoiceCore::Add,
    });
    let seen = h.barrier();
    assert!(seen.is_empty(), "{seen:?}");

    let files: Vec<String> = backups(&fx.config, "settings.json")
        .iter()
        .filter(|p| p.is_file())
        .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    assert_eq!(files.len(), 3, "{files:?}");
    assert!(
        files.contains(&"settings.json.jetty-backup-5".to_owned()),
        "{files:?}"
    );
    assert!(
        files.contains(&"settings.json.jetty-backup-4".to_owned()),
        "{files:?}"
    );
    assert!(
        files
            .iter()
            .any(|n| n != "settings.json.jetty-backup-5" && n != "settings.json.jetty-backup-4"),
        "this write's own backup is the newest: {files:?}"
    );
    assert!(lookalike.is_file() && other.is_file() && folder.is_dir());
}

/// The backup this write made holds the original bytes; it is never pruned, even when other
/// backups carry larger numbers (a clock stepped back).
#[test]
fn the_new_backup_survives_pruning_behind_far_future_backups() {
    let fx = fixture();
    let original = b"{\"theme\":\"dark\"}";
    fs::write(fx.settings(), original).unwrap();
    for n in [90_000_000_001_u64, 90_000_000_002, 90_000_000_003] {
        fs::write(
            fx.config.join(format!("settings.json.jetty-backup-{n}")),
            b"future",
        )
        .unwrap();
    }
    let mut h = fx.start(&MemStore::default(), None, procs("claude"));
    h.ask_consent(1);
    h.send(AgentCmd::Consent {
        adapter: AdapterId::new(CLAUDE_CODE_ID).unwrap(),
        choice: ConsentChoiceCore::Add,
    });
    let seen = h.barrier();
    assert!(seen.is_empty(), "{seen:?}");
    let saved = backups(&fx.config, "settings.json");
    assert_eq!(saved.len(), 3, "{saved:?}");
    assert!(
        saved.iter().any(|p| fs::read(p).unwrap() == original),
        "the original's backup is kept: {saved:?}"
    );
}

#[test]
fn the_memory_consent_store_meets_the_store_contract() {
    use jetty_core::conformance::{Retention, consent_store_conformance};
    consent_store_conformance(MemStore::default, Retention::Keeps);
}

/// A claude no name gives away (`cc`, a renamed link), started by `npx`: the group's leader is
/// the package runner. Its session file, whose pid and start match it, names it.
#[test]
fn a_claude_below_the_group_leader_is_found_by_its_session_file() {
    let fx = fixture();
    let pid = 4_000_001;
    fs::write(
        fx.config.join(format!("sessions/{pid}.json")),
        format!(r#"{{"pid":{pid},"procStart":"77","sessionId":"s-9","cwd":"/w/p"}}"#),
    )
    .unwrap();
    let p = procs("npm exec @anthr");
    p.add(ForegroundProcess {
        pid,
        name: "cc".into(),
        argv: vec!["cc".into()],
        start_ticks: 77,
        ..ForegroundProcess::default()
    });
    let h = fx.start(&MemStore::default(), None, p);
    h.claude_in(1);
    h.expect("Detected", |e| matches!(e, AgentEvent::Detected { .. }));
    h.expect("Session s-9", |e| session(e, "s-9"));
}

/// A process's own `CLAUDE_CONFIG_DIR` names where its session file is, but the host reads it
/// only inside the adapter's file roots (ADR-0019): one elsewhere identifies nothing.
#[test]
fn a_session_file_outside_the_file_roots_is_not_read() {
    let fx = fixture();
    let own = fx.dir.path().join("own-config");
    let pid = 4_000_004;
    fs::create_dir_all(own.join("sessions")).unwrap();
    fs::write(
        own.join(format!("sessions/{pid}.json")),
        format!(r#"{{"pid":{pid},"procStart":"77","sessionId":"s-9"}}"#),
    )
    .unwrap();
    let p = procs("npm exec @anthr");
    p.add(ForegroundProcess {
        pid,
        name: "cc".into(),
        start_ticks: 77,
        env: vec![("CLAUDE_CONFIG_DIR".into(), own.to_str().unwrap().into())],
        ..ForegroundProcess::default()
    });
    let mut h = fx.start(&MemStore::default(), None, p);
    h.claude_in(1);
    let seen = h.barrier();
    assert!(
        !seen
            .iter()
            .any(|e| matches!(e, AgentEvent::Detected { .. })),
        "{seen:?}"
    );
}

/// The same process with a session file of another start (a reused pid) is no claude.
#[test]
fn a_session_file_of_a_reused_pid_identifies_nothing() {
    let fx = fixture();
    let pid = 4_000_002;
    fs::write(
        fx.config.join(format!("sessions/{pid}.json")),
        format!(r#"{{"pid":{pid},"procStart":"76","sessionId":"s-9"}}"#),
    )
    .unwrap();
    let p = procs("npm exec @anthr");
    p.add(ForegroundProcess {
        pid,
        name: "cc".into(),
        start_ticks: 77,
        ..ForegroundProcess::default()
    });
    let mut h = fx.start(&MemStore::default(), None, p);
    h.claude_in(1);
    let seen = h.barrier();
    assert!(
        !seen
            .iter()
            .any(|e| matches!(e, AgentEvent::Detected { .. })),
        "{seen:?}"
    );
}

/// claude writes its session file a moment after it starts, and a terminal its status reports
/// claimed first is taken over once the process is found.
#[test]
fn an_unrecognised_program_is_looked_at_again_and_upgrades_a_status_app_detection() {
    let fx = fixture();
    let p = procs("npm exec @anthr");
    // The real intervals: the recheck window (polls 1 to 16, about 4 s) must outlast the
    // moments between the barrier below and the process appearing.
    let mut h = fx.start_with(
        &MemStore::default(),
        None,
        p.clone(),
        AgentHostConfig::default(),
    );
    h.claude_in(1);
    h.send(AgentCmd::StatusApp {
        terminal: t(1),
        app: "claude-code".into(),
    });
    h.expect("Detected by status", |e| {
        matches!(e, AgentEvent::Detected { .. })
    });
    let seen = h.barrier();
    assert!(
        !seen.iter().any(|e| matches!(e, AgentEvent::Session { .. })),
        "a status app alone reads nothing: {seen:?}"
    );
    let pid = 4_000_003;
    fs::write(
        fx.config.join(format!("sessions/{pid}.json")),
        format!(r#"{{"pid":{pid},"procStart":"5","sessionId":"s-7","cwd":"/w/p"}}"#),
    )
    .unwrap();
    p.add(ForegroundProcess {
        pid,
        name: "2.1.341".into(),
        start_ticks: 5,
        ..ForegroundProcess::default()
    });
    h.expect("Session s-7", |e| session(e, "s-7"));
}

/// Hooks reach the socket only from a local process: one for a terminal with no agent starts a
/// monitor, which takes it.
#[test]
fn a_hook_starts_a_monitor_for_a_terminal_without_one() {
    let fx = fixture();
    let socket = fx.dir.path().join("hooks.sock");
    let h = fx.start(&MemStore::default(), Some(socket.clone()), procs("bash"));
    h.claude_in(1);
    let mut s = UnixStream::connect(&socket).unwrap();
    s.write_all(hook_line(1, "s-h").as_bytes()).unwrap();
    drop(s);
    h.expect("Detected", |e| matches!(e, AgentEvent::Detected { .. }));
    h.expect("Session s-h", |e| session(e, "s-h"));
}
