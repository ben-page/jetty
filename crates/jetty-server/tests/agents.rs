//! Agents in the router, end to end with a fake agent host: the terminal
//! environment, detection reaching tab titles and views, the activity feed
//! per window, the consent relay, launch plans, and the facts the router
//! reports to the host.
#![allow(clippy::expect_used, clippy::match_wild_err_arm)]

mod common;

use std::sync::Arc;
use std::time::{Duration, Instant};

use common::{ClientOptions, LIVENESS, TestClient, TestServer, active_terms, attach, leaves};
use crossbeam_channel::{Receiver, Sender, unbounded};
use jetty_agents::{AgentCmd, AgentEvent, AgentService, AgentSink};
use jetty_core::{
    ActivityEvent, ActivityKey, AdapterId, AgentSessionId, CommandOutcome, ConsentChoiceCore,
    GlobalIntegration, LaunchPlan, LaunchRequest,
};
use jetty_protocol::{
    AttachTo, ClientMsg, ConsentChoice, EntryStateView, LaunchPlace, LaunchSpec, TerminalId,
};
use jetty_pty::{PtyError, PtySpawner, SpawnSpec, TerminalIo, TerminalSink, TerminalSpawner};
use jetty_server::AgentEvents;

/// Long enough for anything the router would still send to arrive.
const QUIET: Duration = Duration::from_millis(300);

/// An agent host that records what the router tells it and answers launch
/// plans with a fixed plan.
struct FakeAgents {
    cmds: Sender<AgentCmd>,
    plans: Sender<(AdapterId, LaunchRequest)>,
    plan: Option<LaunchPlan>,
}

impl AgentService for FakeAgents {
    fn send(&self, cmd: AgentCmd) {
        let _ = self.cmds.send(cmd);
    }

    fn launch_plan(&self, adapter: &AdapterId, req: &LaunchRequest) -> Option<LaunchPlan> {
        let _ = self.plans.send((adapter.clone(), req.clone()));
        self.plan.clone()
    }
}

/// Starts terminals on real PTYs and records every spec.
struct RecordingSpawner(Sender<SpawnSpec>);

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

/// A server wired to a [`FakeAgents`].
struct Harness {
    server: TestServer,
    /// The router's agent sink: events injected here reach the router as
    /// the agent host's would.
    events: AgentEvents,
    cmds: Receiver<AgentCmd>,
    plans: Receiver<(AdapterId, LaunchRequest)>,
    spawned: Receiver<SpawnSpec>,
}

impl Harness {
    fn start(plan: Option<LaunchPlan>, hook_socket: Option<&str>) -> Self {
        let (cmd_tx, cmds) = unbounded();
        let (plan_tx, plans) = unbounded();
        let (spawn_tx, spawned) = unbounded();
        let events = AgentEvents::default();
        let server = TestServer::start_with_config(|c| {
            c.agents = Arc::new(FakeAgents {
                cmds: cmd_tx,
                plans: plan_tx,
                plan,
            });
            c.agent_events = events.clone();
            c.hook_socket = hook_socket.map(str::to_owned);
            c.spawner = Arc::new(RecordingSpawner(spawn_tx));
        });
        Self {
            server,
            events,
            cmds,
            plans,
            spawned,
        }
    }

    fn inject(&self, ev: AgentEvent) {
        self.events.event(ev);
    }

    /// Waits for a command to the agent host matching `pred`; earlier ones
    /// are skipped.
    fn wait_cmd(&self, what: &str, pred: impl Fn(&AgentCmd) -> bool) -> AgentCmd {
        let deadline = Instant::now() + LIVENESS;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match self.cmds.recv_timeout(left) {
                Ok(cmd) if pred(&cmd) => return cmd,
                Ok(_) => {}
                Err(_) => panic!("timed out waiting for {what}"),
            }
        }
    }
}

fn id(t: u64) -> jetty_core::TerminalId {
    jetty_core::TerminalId::from(t)
}

fn key(k: &str) -> ActivityKey {
    ActivityKey::new(k).expect("activity key")
}

fn started(t: u64, k: &str, command: &str) -> AgentEvent {
    AgentEvent::Activity {
        terminal: id(t),
        events: vec![ActivityEvent::CommandStarted {
            key: key(k),
            command: command.into(),
            at_unix_ms: Some(1_000),
        }],
    }
}

fn finished(t: u64, k: &str, output: &str) -> AgentEvent {
    AgentEvent::Activity {
        terminal: id(t),
        events: vec![ActivityEvent::CommandFinished {
            key: key(k),
            outcome: CommandOutcome::Passed,
            output: output.into(),
            at_unix_ms: Some(1_500),
        }],
    }
}

fn consent_needed(t: u64, path: &str) -> AgentEvent {
    AgentEvent::ConsentNeeded {
        terminal: id(t),
        adapter: AdapterId::claude_code(),
        agent_name: "Claude Code".into(),
        integration: GlobalIntegration {
            path: path.into(),
            addition: "{\"hooks\":{}}".into(),
        },
    }
}

/// The client's `Activity` messages for terminal `t` from index `from` on.
fn activity_for(c: &TestClient, t: u64, from: usize) -> Vec<(bool, Vec<EntryStateView>)> {
    c.activity[from..]
        .iter()
        .filter(|(term, ..)| *term == t)
        .map(|(_, reset, entries)| (*reset, entries.iter().map(|e| e.state).collect()))
        .collect()
}

/// Detaches `c` and waits until the router has dropped it.
fn detach(mut c: TestClient) {
    c.send(&ClientMsg::Detach);
    c.wait_eof();
}

#[test]
fn terminal_env_has_id_and_hook_socket() {
    let h = Harness::start(None, Some("/run/jetty-test/hooks.sock"));
    // A profile's environment cannot override them.
    let mut launch = LaunchSpec::default();
    launch.env = vec![
        ("JETTY_TERMINAL_ID".into(), "bogus".into()),
        ("JETTY_HOOK_SOCKET".into(), "/elsewhere".into()),
    ];
    let mut c = h.server.connect_with(ClientOptions {
        launch: Some(launch),
        ..ClientOptions::default()
    });
    let t = active_terms(&c.wait_workspace(|w| !w.tabs.is_empty()))[0];
    c.type_str(
        t,
        "echo \"id=[$JETTY_TERMINAL_ID] sock=[$JETTY_HOOK_SOCKET]\"\n",
    );
    c.wait_screen(t, &format!("id=[{t}] sock=[/run/jetty-test/hooks.sock]"));

    // Without a hook socket the variable is empty, even when the server's
    // own environment has one (a server started inside a Jetty terminal).
    let h = Harness::start(None, None);
    let mut launch = LaunchSpec::default();
    launch.env = vec![("JETTY_HOOK_SOCKET".into(), "/elsewhere".into())];
    let mut c = h.server.connect_with(ClientOptions {
        launch: Some(launch),
        ..ClientOptions::default()
    });
    let t = active_terms(&c.wait_workspace(|w| !w.tabs.is_empty()))[0];
    c.type_str(
        t,
        "echo \"id=[$JETTY_TERMINAL_ID] sock=[$JETTY_HOOK_SOCKET]\"\n",
    );
    c.wait_screen(t, &format!("id=[{t}] sock=[]"));
}

#[test]
fn detected_agent_names_tab_and_reaches_view() {
    let h = Harness::start(None, None);
    let (mut c, t) = attach(&h.server);
    h.inject(AgentEvent::Detected {
        terminal: id(t),
        adapter: AdapterId::claude_code(),
        name: "Claude Code".into(),
    });
    let v = c.wait_workspace(|w| w.terminals[0].agent.is_some());
    // The display name is for the UI, never the tab (D10).
    assert_ne!(v.tabs[0].title, "Claude Code");
    let agent = v.terminals[0].agent.clone().expect("agent view");
    assert_eq!(agent.adapter, "claude-code");
    assert_eq!(agent.name, "Claude Code");
    assert_eq!((agent.title, agent.session_id), (None, None));

    h.inject(AgentEvent::Title {
        terminal: id(t),
        title: "fix the build".into(),
    });
    h.inject(AgentEvent::Session {
        terminal: id(t),
        session: AgentSessionId::new("s-1").expect("session id"),
    });
    let v = c.wait_workspace(|w| {
        w.terminals[0]
            .agent
            .as_ref()
            .is_some_and(|a| a.session_id.as_deref() == Some("s-1"))
    });
    assert_eq!(v.tabs[0].title, "fix the build");
    assert_eq!(
        v.terminals[0]
            .agent
            .as_ref()
            .and_then(|a| a.title.as_deref()),
        Some("fix the build")
    );

    h.inject(AgentEvent::Ended { terminal: id(t) });
    let v = c.wait_workspace(|w| w.terminals[0].agent.is_none());
    assert_ne!(v.tabs[0].title, "fix the build");
}

#[test]
fn activity_snapshot_on_attach_then_upserts() {
    let h = Harness::start(None, None);
    let (a, t) = attach(&h.server);
    let ws = a.workspace.as_ref().expect("workspace").id;
    detach(a);
    h.inject(started(t, "k1", "make"));
    h.inject(finished(t, "k1", "ok\n"));
    h.inject(started(t, "k2", "cargo test"));

    let mut b = h.server.connect_with(ClientOptions {
        attach: AttachTo::Workspace(ws),
        ..ClientOptions::default()
    });
    b.wait_until("the activity snapshot", |c| {
        c.activity
            .iter()
            .any(|(term, reset, _)| *term == t && *reset)
    });
    let (_, _, entries) = b
        .activity
        .iter()
        .find(|(term, reset, _)| *term == t && *reset)
        .expect("snapshot")
        .clone();
    let commands: Vec<&str> = entries.iter().map(|e| e.command.as_str()).collect();
    assert_eq!(commands, ["make", "cargo test"]);
    assert_eq!(entries[0].state, EntryStateView::Passed);
    assert_eq!(entries[0].output_bytes, 3);
    assert_eq!(entries[0].duration_ms, Some(500));
    assert_eq!(entries[1].state, EntryStateView::Running);

    let from = b.activity.len();
    h.inject(finished(t, "k2", "done"));
    b.wait_until("an upsert", |c| !activity_for(c, t, from).is_empty());
    assert_eq!(
        activity_for(&b, t, from),
        [(false, vec![EntryStateView::Passed])]
    );
    let (_, _, upsert) = b.activity.last().expect("upsert");
    assert_eq!(upsert[0].id, entries[1].id, "replaces the running entry");
}

/// R26: one host event carrying more activity than a client's queue holds
/// messages (4096) reaches the window as one `Activity` with the changed
/// entries the log kept, and the window stays connected.
#[test]
fn a_long_replay_reaches_the_window_as_one_message() {
    let h = Harness::start(None, None);
    let (mut c, t) = attach(&h.server);
    c.drain_quiet(QUIET);
    let from = c.activity.len();
    let events = (0..5000)
        .map(|n| ActivityEvent::CommandStarted {
            key: key(&format!("k{n}")),
            command: format!("echo {n}"),
            at_unix_ms: Some(1_000),
        })
        .collect();
    h.inject(AgentEvent::Activity {
        terminal: id(t),
        events,
    });
    // The same key again in one batch: one entry, in its latest state.
    h.inject(AgentEvent::Activity {
        terminal: id(t),
        events: vec![
            ActivityEvent::CommandStarted {
                key: key("again"),
                command: "make".into(),
                at_unix_ms: Some(1_000),
            },
            ActivityEvent::CommandFinished {
                key: key("again"),
                outcome: CommandOutcome::Passed,
                output: String::new(),
                at_unix_ms: Some(1_500),
            },
        ],
    });
    c.wait_until("both batches", |c| activity_for(c, t, from).len() >= 2);
    c.drain_quiet(QUIET);
    let got = activity_for(&c, t, from);
    assert_eq!(got.len(), 2, "one message per batch");
    assert_eq!(got[0].1.len(), 500, "the entries the log kept (D4)");
    assert_eq!(got[1], (false, vec![EntryStateView::Passed]));

    // Still connected: a later event arrives.
    h.inject(started(t, "later", "ls"));
    c.wait_until("a later upsert", |c| activity_for(c, t, from).len() == 3);
}

#[test]
fn activity_output_only_for_owned_terminals() {
    let h = Harness::start(None, None);
    let (mut a, ta) = attach(&h.server);
    let (mut b, tb) = attach(&h.server);
    h.inject(started(ta, "k1", "ls"));
    h.inject(finished(ta, "k1", "hello-out"));
    a.wait_until("the finished entry", |c| {
        activity_for(c, ta, 0).contains(&(false, vec![EntryStateView::Passed]))
    });
    assert_eq!(activity_for(&b, ta, 0), [], "b holds no {ta}");
    let entry = a.activity.last().expect("entry").2[0].id;

    a.send(&ClientMsg::ActivityOutput {
        term: TerminalId::from(ta),
        entry,
    });
    a.wait_until("the output", |c| !c.activity_outputs.is_empty());
    assert_eq!(a.activity_outputs, [(ta, entry, "hello-out".into(), false)]);

    // Not b's terminal: no answer. b's own (with no such entry) is answered
    // empty, after the first had its chance.
    b.send(&ClientMsg::ActivityOutput {
        term: TerminalId::from(ta),
        entry,
    });
    b.send(&ClientMsg::ActivityOutput {
        term: TerminalId::from(tb),
        entry,
    });
    b.wait_until("an answer", |c| !c.activity_outputs.is_empty());
    b.drain_quiet(QUIET);
    assert_eq!(b.activity_outputs, [(tb, entry, String::new(), false)]);
}

#[test]
fn consent_request_held_until_terminal_shown() {
    let h = Harness::start(None, None);
    let (first, t) = attach(&h.server);
    let ws = first.workspace.as_ref().expect("workspace").id;
    detach(first);
    // At most one held per adapter: the latest.
    h.inject(consent_needed(t, "/home/me/.claude/old.json"));
    h.inject(consent_needed(t, "/home/me/.claude/settings.json"));

    let mut shown = h.server.connect_with(ClientOptions {
        attach: AttachTo::Workspace(ws),
        ..ClientOptions::default()
    });
    shown.wait_until("the held request", |c| !c.consents.is_empty());
    shown.drain_quiet(QUIET);
    assert_eq!(shown.consents.len(), 1, "{:?}", shown.consents);
    let req = &shown.consents[0];
    assert_eq!(req.adapter, "claude-code");
    assert_eq!(req.agent_name, "Claude Code");
    assert_eq!(req.path, "/home/me/.claude/settings.json");
    assert_eq!(req.addition, "{\"hooks\":{}}");

    // The answer reaches the host; an invalid adapter id is ignored.
    shown.send(&ClientMsg::Consent {
        adapter: "Not Valid".into(),
        choice: ConsentChoice::Add,
    });
    shown.send(&ClientMsg::Consent {
        adapter: "claude-code".into(),
        choice: ConsentChoice::NotNow,
    });
    let cmd = h.wait_cmd("a consent", |c| matches!(c, AgentCmd::Consent { .. }));
    assert_eq!(
        cmd,
        AgentCmd::Consent {
            adapter: AdapterId::claude_code(),
            choice: ConsentChoiceCore::NotNow,
        }
    );

    // While a window holds the terminal, a request goes straight to it.
    h.inject(consent_needed(t, "/home/me/.claude/again.json"));
    shown.wait_until("a second request", |c| c.consents.len() == 2);
    // A window attaching later gets nothing still held.
    let (mut later, _) = attach(&h.server);
    later.drain_quiet(QUIET);
    assert_eq!(later.consents, []);
}

#[test]
fn activity_snapshot_follows_a_moved_tab() {
    let h = Harness::start(None, None);
    let (mut a, _) = attach(&h.server);
    a.send(&ClientMsg::NewTab { cwd_from: None });
    let view = a.wait_workspace(|w| w.tabs.len() == 2);
    let (m, tab) = (leaves(&view.tabs[1])[0], view.tabs[1].id);
    let (mut b, _) = attach(&h.server);
    h.inject(started(m, "k1", "make"));
    a.wait_until("a's upsert", |c| {
        activity_for(c, m, 0).contains(&(false, vec![EntryStateView::Running]))
    });

    a.send(&ClientMsg::DropTabOutside { tab });
    b.wait_until("the offer", |c| c.offers.contains(&tab.0));
    let from_b = b.activity.len();
    b.send(&ClientMsg::ClaimDroppedTab { tab, index: None });
    b.wait_until("b's snapshot", |c| !activity_for(c, m, from_b).is_empty());
    assert_eq!(
        activity_for(&b, m, from_b),
        [(true, vec![EntryStateView::Running])]
    );
    a.wait_workspace(|w| w.tabs.len() == 1);

    let (from_a, from_b) = (a.activity.len(), b.activity.len());
    h.inject(finished(m, "k1", "ok"));
    b.wait_until("b's upsert", |c| !activity_for(c, m, from_b).is_empty());
    assert_eq!(
        activity_for(&b, m, from_b),
        [(false, vec![EntryStateView::Passed])]
    );
    a.drain_quiet(QUIET);
    assert!(
        activity_for(&a, m, from_a).is_empty(),
        "a no longer holds it"
    );
}

#[test]
fn profile_launch_gets_hook_settings() {
    let settings = "{\"hooks\":{}}".to_owned();
    let plan = LaunchPlan {
        args: vec!["--settings".into(), settings.clone()],
        env: vec![("PLAN_VAR".into(), "1".into())],
    };
    let h = Harness::start(Some(plan), None);
    let (c, t) = attach(&h.server);
    let shell = h.spawned.recv_timeout(LIVENESS).expect("the attach shell");
    let cmd = h.wait_cmd(
        "the shell's start",
        |c| matches!(c, AgentCmd::TerminalStarted { terminal, .. } if *terminal == id(t)),
    );
    assert!(
        matches!(
            cmd,
            AgentCmd::TerminalStarted {
                profile_adapter: None,
                ..
            }
        ),
        "{cmd:?}"
    );

    let mut spec = LaunchSpec::default();
    spec.profile = "Claude Code here".into();
    spec.command = vec!["true".into()];
    spec.agent = Some("claude-code".into());
    spec.env = vec![("JETTY_TERMINAL_ID".into(), "bogus".into())];
    c.send(&ClientMsg::Launch {
        spec,
        place: LaunchPlace::NewTab,
    });
    let (adapter, req) = h.plans.recv_timeout(LIVENESS).expect("a launch plan");
    assert_eq!(adapter, AdapterId::claude_code());
    assert_eq!(req.argv, ["true"]);
    assert!(h.plans.try_recv().is_err(), "the shell launch got no plan");

    let launched = h.spawned.recv_timeout(LIVENESS).expect("the launch");
    let want: Vec<String> = ["-l", "-c", "exec \"$@\"", "jetty", "true", "--settings"]
        .into_iter()
        .map(str::to_owned)
        .chain([settings])
        .collect();
    assert_eq!(launched.shell[0], shell.shell[0]);
    assert_eq!(
        launched.shell[1..],
        want[..],
        "args before the login-shell wrap"
    );
    let env = |k: &str| {
        launched
            .env
            .iter()
            .rposition(|(n, _)| n == k)
            .map(|i| (i, launched.env[i].1.clone()))
    };
    let (plan_at, _) = env("PLAN_VAR").expect("the plan's environment");
    let (id_at, value) = env("JETTY_TERMINAL_ID").expect("the terminal id");
    assert_eq!(
        value,
        req.terminal.get().to_string(),
        "the router's id wins"
    );
    assert!(plan_at < id_at);

    let cmd = h.wait_cmd(
        "the launch's start",
        |c| matches!(c, AgentCmd::TerminalStarted { terminal, .. } if *terminal == req.terminal),
    );
    assert!(
        matches!(
            &cmd,
            AgentCmd::TerminalStarted { profile_adapter: Some(a), .. } if *a == AdapterId::claude_code()
        ),
        "{cmd:?}"
    );
    // `true` exits at once.
    h.wait_cmd("the launch's end", |c| {
        *c == AgentCmd::TerminalEnded {
            terminal: req.terminal,
        }
    });
}

#[test]
fn foreground_change_is_reported_to_agents() {
    let h = Harness::start(None, None);
    let (mut c, t) = attach(&h.server);
    c.type_str(t, "echo shellpid=$$\n");
    c.wait_until("the shell's pid", |c| {
        c.screen_text(t)
            .lines()
            .any(|l| l.starts_with("shellpid=") && l.len() > "shellpid=".len())
    });
    let shell: u32 = c
        .screen_text(t)
        .lines()
        .find_map(|l| l.strip_prefix("shellpid="))
        .and_then(|n| n.trim().parse().ok())
        .expect("pid");
    let is_fg = |c: &AgentCmd, want: &dyn Fn(u32) -> bool| matches!(c, AgentCmd::Foreground { terminal, pid: Some(p) } if *terminal == id(t) && want(*p));
    h.wait_cmd("the shell in the foreground", |c| is_fg(c, &|p| p == shell));
    c.type_str(t, "sleep 2\n");
    h.wait_cmd("sleep in the foreground", |c| is_fg(c, &|p| p != shell));
    h.wait_cmd("the shell back", |c| is_fg(c, &|p| p == shell));
}

#[test]
fn status_app_is_reported_to_agents() {
    let h = Harness::start(None, None);
    let (c, t) = attach(&h.server);
    c.type_str(t, "printf '\\033]7501;state=done:app=demo\\033\\\\'\n");
    h.wait_cmd("the app", |c| {
        *c == AgentCmd::StatusApp {
            terminal: id(t),
            app: "demo".into(),
        }
    });
    c.type_str(t, "printf '\\033]7501;state=clear\\033\\\\'\n");
    h.wait_cmd("no app", |c| {
        *c == AgentCmd::StatusApp {
            terminal: id(t),
            app: String::new(),
        }
    });
}

#[test]
fn closing_a_terminal_tells_the_host_at_once_and_only_once() {
    let h = Harness::start(None, None);
    let (mut c, _) = attach(&h.server);
    c.send(&ClientMsg::NewTab { cwd_from: None });
    let view = c.wait_workspace(|w| w.tabs.len() == 2);
    let t = leaves(&view.tabs[1])[0];
    // The shell ignores SIGHUP, so its exit (and the reader's report of it)
    // comes only with the SIGKILL 2 s after the close.
    c.type_str(t, "trap '' HUP; echo trapped-$((40+2))\n");
    c.wait_screen(t, "trapped-42");
    // Only what follows the close counts.
    while h.cmds.try_recv().is_ok() {}
    c.send(&ClientMsg::CloseTerminal {
        term: TerminalId::from(t),
    });
    c.send(&ClientMsg::NewTab { cwd_from: None });
    // The router handles the close before the new tab: the host hears the
    // end before the next start, not after the delayed exit.
    let mut seen = Vec::new();
    let deadline = Instant::now() + LIVENESS;
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        let cmd = h
            .cmds
            .recv_timeout(left)
            .expect("the next terminal's start");
        let next = matches!(&cmd, AgentCmd::TerminalStarted { .. });
        seen.push(cmd);
        if next {
            break;
        }
    }
    assert!(
        seen.contains(&AgentCmd::TerminalEnded { terminal: id(t) }),
        "TerminalEnded before the next start: {seen:?}"
    );
    // The delayed exit tells it nothing more.
    let deadline = Instant::now() + Duration::from_secs(4);
    while let Some(left) = deadline.checked_duration_since(Instant::now()) {
        if let Ok(cmd) = h.cmds.recv_timeout(left) {
            assert_ne!(
                cmd,
                AgentCmd::TerminalEnded { terminal: id(t) },
                "told twice"
            );
        }
    }
}

#[test]
fn oversize_consent_request_is_dropped() {
    let h = Harness::start(None, None);
    let (mut c, t) = attach(&h.server);
    let long = "/x".repeat(jetty_protocol::MAX_CONSENT_TEXT / 2 + 1);
    h.inject(consent_needed(t, &long));
    h.inject(consent_needed(t, "/home/me/.claude/settings.json"));
    c.wait_until("a request", |c| !c.consents.is_empty());
    c.drain_quiet(QUIET);
    let paths: Vec<&str> = c.consents.iter().map(|r| r.path.as_str()).collect();
    assert_eq!(paths, ["/home/me/.claude/settings.json"]);
}
