//! Shared harness: a real server on a temp runtime dir plus a protocol-level
//! test client. Every wait is deadline-based ([`LIVENESS`]) and only guards
//! against hangs; no test relies on it for timing.
#![allow(dead_code, clippy::expect_used, clippy::match_wild_err_arm)]

mod context;
mod helpers;

use std::collections::HashMap;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, RecvTimeoutError, Sender, bounded, never, unbounded};
use jetty_core::{
    LayoutStore, SavedLayout, SessionRecord, SessionStore, StatusThresholds, StoreError,
};
use jetty_persist::{JsonLayoutStore, JsonSessionStore};
use jetty_platform::{
    Stream, connect_at, listen_at, runtime_dir_in, set_read_timeout, shutdown_stream,
    socket_path_in,
};
use jetty_protocol::{
    ActivityEntryView, AttachTo, ClientEnv, ClientMsg, ClientPrefs, ConsentView, FrameReader,
    LaunchSpec, LayoutNode, LinkView, NotificationView, OverviewRequest, OverviewView,
    PROTO_VERSION, Pos, PosRange, ScreenView, SearchOutcome, ServerMsg, SessionView, SpanKind,
    TabView, TermUpdate, TerminalId, WindowModeView, WorkspaceSummary, WorkspaceView, write_msg,
};
use jetty_pty::{PtyError, PtySpawner, SpawnSpec, TerminalIo, TerminalSink, TerminalSpawner};
use jetty_server::{
    AgentEvents, ExitWaits, HelperExit, HelperLauncher, LiveSettings, NoAgents, NoContext,
    QueueBudget, ServerConfig, ServerError, run_with,
};
use tempfile::TempDir;

#[allow(unused_imports)] // only some test binaries use the fake
pub use context::{Call, FakeContext, FakeGate, FakeLog, FakeMap};
#[allow(unused_imports)] // only some test binaries use the helpers
pub use helpers::{RecordingSpawner, StateSpawner, run_kitty_child};

/// A launcher that hands each launch's exit reporter to the test, or
/// refuses to launch while `fail` is set.
pub struct FakeLauncher {
    pub launches: Sender<HelperExit>,
    /// The session bus address each launch was given, sent before its `launches` entry.
    pub buses: Sender<Option<String>>,
    pub fail: Arc<AtomicBool>,
}

impl HelperLauncher for FakeLauncher {
    fn launch(&self, exit: HelperExit, session_bus: Option<&str>) -> io::Result<()> {
        if self.fail.load(Ordering::SeqCst) {
            return Err(io::ErrorKind::NotFound.into());
        }
        let _ = self.buses.send(session_bus.map(str::to_owned));
        let _ = self.launches.send(exit);
        Ok(())
    }
}

/// Upper bound for any wait. Generous so loaded machines don't flake.
pub const LIVENESS: Duration = Duration::from_secs(20);

/// Polls `cond` until it holds, failing with `what` after [`LIVENESS`]. The
/// sleep is only a polling interval, never a synchronisation point.
pub fn poll_until(what: &str, mut cond: impl FnMut() -> bool) {
    let deadline = Instant::now() + LIVENESS;
    while !cond() {
        assert!(Instant::now() < deadline, "{what}: not within {LIVENESS:?}");
        thread::sleep(Duration::from_millis(10));
    }
}

/// Whether [`process_running`] can tell; tests that depend on it skip their
/// check where it cannot (only Linux reads `/proc` so far).
pub const CAN_CHECK_PROCESSES: bool = cfg!(target_os = "linux");

/// Whether process `pid` is running (a zombie is not).
#[cfg(target_os = "linux")]
pub fn process_running(pid: u32) -> bool {
    let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat")) else {
        return false;
    };
    // The state follows the parenthesised command name.
    stat.rsplit_once(')')
        .is_some_and(|(_, rest)| !rest.trim_start().starts_with('Z'))
}

/// Not implemented here: check [`CAN_CHECK_PROCESSES`] first.
#[cfg(not(target_os = "linux"))]
pub fn process_running(_pid: u32) -> bool {
    false
}

/// A server running `run` on its own thread.
pub struct TestServer {
    _runtime: TempDir,
    state_tmp: Option<TempDir>,
    /// The state dir (Recently closed lives here).
    pub state: PathBuf,
    /// The socket path.
    pub sock: PathBuf,
    /// Ends the server and its terminals; `Drop` signals it, which no queue
    /// budget can lose (a window's `QuitAll` can be). `None` for a server
    /// whose caller holds the only sender (`start_with_shutdown`), so that
    /// dropping it really disconnects the channel.
    shutdown: Option<Sender<()>>,
    done: Receiver<Result<(), ServerError>>,
    exited: bool,
}

impl TestServer {
    /// A server with fresh runtime and state dirs.
    pub fn start() -> Self {
        let state = tempfile::tempdir().expect("state dir");
        let mut s = Self::start_with_state(state.path());
        s.state_tmp = Some(state);
        s
    }

    /// A server with a fresh runtime dir and the given state dir.
    pub fn start_with_state(state: &Path) -> Self {
        Self::start_inner(state, |_| {}, ExitWaits::default(), None)
    }

    /// A server with fresh dirs that ends everything, as on `SIGTERM`, when
    /// the returned sender sends.
    pub fn start_with_shutdown() -> (Self, Sender<()>) {
        Self::start_with_shutdown_and(|_| {}, ExitWaits::default())
    }

    /// Like [`start_with_shutdown`](Self::start_with_shutdown), with a
    /// configuration changed by `tweak` and the exit path's waits given.
    pub fn start_with_shutdown_and(
        tweak: impl FnOnce(&mut ServerConfig),
        waits: ExitWaits,
    ) -> (Self, Sender<()>) {
        let state = tempfile::tempdir().expect("state dir");
        let (tx, rx) = bounded(1);
        let mut s = Self::start_inner(state.path(), tweak, waits, Some(rx));
        s.state_tmp = Some(state);
        (s, tx)
    }

    /// A server with fresh dirs and a configuration changed by `tweak`
    /// (the default runs `/bin/sh` with real PTYs).
    pub fn start_with_config(tweak: impl FnOnce(&mut ServerConfig)) -> Self {
        Self::start_with_waits(tweak, ExitWaits::default())
    }

    /// Like [`start_with_config`](Self::start_with_config), with the exit
    /// path's waits given (a long store wait holds a server in its exit
    /// while a [`GatedStore`] is closed).
    pub fn start_with_waits(tweak: impl FnOnce(&mut ServerConfig), waits: ExitWaits) -> Self {
        let state = tempfile::tempdir().expect("state dir");
        let mut s = Self::start_inner(state.path(), tweak, waits, None);
        s.state_tmp = Some(state);
        s
    }

    /// A server whose settings follow the returned sender; the
    /// configuration is changed by `tweak` first. The channel is a rendezvous: `send` returns once the
    /// router has taken the value, so what a test sends afterwards is handled under it.
    pub fn start_live(tweak: impl FnOnce(&mut ServerConfig)) -> (Self, Sender<LiveSettings>) {
        let state = tempfile::tempdir().expect("state dir");
        let (tx, rx) = bounded(0);
        let mut s = Self::start_inner(
            state.path(),
            |cfg| {
                tweak(cfg);
                cfg.live = rx;
            },
            ExitWaits::default(),
            None,
        );
        s.state_tmp = Some(state);
        (s, tx)
    }

    fn start_inner(
        state: &Path,
        tweak: impl FnOnce(&mut ServerConfig),
        waits: ExitWaits,
        caller_shutdown: Option<Receiver<()>>,
    ) -> Self {
        let (shutdown_tx, shutdown) = if let Some(rx) = caller_shutdown {
            (None, rx)
        } else {
            let (tx, rx) = bounded(1);
            (Some(tx), rx)
        };
        let runtime = tempfile::Builder::new()
            .permissions(std::os::unix::fs::PermissionsExt::from_mode(0o700))
            .tempdir()
            .expect("runtime dir");
        let dir = runtime_dir_in(runtime.path()).expect("runtime_dir_in");
        let sock = socket_path_in(&dir);
        let listener = listen_at(&sock).expect("listen_at");
        let mut cfg = ServerConfig {
            shell: vec!["/bin/sh".into()],
            fallback_shells: Vec::new(),
            scrollback: 1000,
            kitty_keyboard: true,
            store: Box::new(JsonSessionStore::new(state)),
            layouts: Box::new(JsonLayoutStore::new(state)),
            spawner: Arc::new(PtySpawner),
            queue_budget: QueueBudget::default(),
            integration_dir: None,
            shell_integration: true,
            host_name: None,
            rerun_prompt_timeout: Duration::from_secs(5),
            selection_limit: jetty_server::MAX_SELECTION_BYTES,
            context: Box::new(NoContext),
            status: StatusThresholds::default(),
            agents: Arc::new(NoAgents),
            agent_events: AgentEvents::default(),
            hook_socket: None,
            helper: None,
            latency_trace: false,
            live: never(),
            helper_wanted: false,
        };
        tweak(&mut cfg);
        let (tx, done) = unbounded();
        thread::Builder::new()
            .name("test-server".into())
            .spawn(move || {
                let _ = tx.send(run_with(listener, cfg, shutdown, waits));
            })
            .expect("spawn server thread");
        Self {
            _runtime: runtime,
            state_tmp: None,
            state: state.to_path_buf(),
            sock,
            shutdown: shutdown_tx,
            done,
            exited: false,
        }
    }

    /// Connects, completes the handshake and sends `Pace`.
    pub fn connect(&self) -> TestClient {
        TestClient::connect(&self.sock, ClientOptions::default())
    }

    /// Like [`connect`](Self::connect) with options.
    pub fn connect_with(&self, opts: ClientOptions) -> TestClient {
        TestClient::connect(&self.sock, opts)
    }

    /// A connected socket with no handshake.
    pub fn raw_stream(&self) -> Stream {
        connect_at(&self.sock).expect("connect_at")
    }

    /// Waits for `run` to return and asserts it returned `Ok`.
    pub fn wait_exit(&mut self) {
        self.wait_result().expect("server returned an error");
    }

    /// Whether `run` is still running: has not returned. Never blocks.
    pub fn running(&self) -> bool {
        !self.exited && self.done.is_empty()
    }

    /// Waits for `run` to return and returns what it returned.
    pub fn wait_result(&mut self) -> Result<(), ServerError> {
        match self.done.recv_timeout(LIVENESS) {
            Ok(r) => {
                self.exited = true;
                r
            }
            Err(_) => panic!("server did not exit within {LIVENESS:?}"),
        }
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        if self.exited {
            return;
        }
        // End every terminal so no shell outlives the test, and wait for the
        // server to return: a test that holds the server in its exit (a closed
        // gate) must release it before the server drops.
        if let Some(shutdown) = &self.shutdown {
            // Not a window's `QuitAll`: under a tiny queue budget the server
            // drops that window for overflow before it handles the quit, and
            // the drop would wait out `LIVENESS`.
            let _ = shutdown.try_send(());
        } else if let Ok(s) = connect_at(&self.sock) {
            // The caller holds the shutdown sender: end it as a window would.
            let _ = write_msg(&mut &s, &hello());
            let attach = ClientMsg::Attach {
                to: AttachTo::Default,
                launch: None,
                env: Box::default(),
            };
            let _ = write_msg(&mut &s, &attach);
            let _ = write_msg(&mut &s, &ClientMsg::QuitAll);
        }
        // A server already in its exit has no listener to connect to; one
        // that returned makes this return at once.
        let _ = self.done.recv_timeout(LIVENESS);
    }
}

/// How a [`TestClient`] behaves.
#[derive(Clone, Debug)]
pub struct ClientOptions {
    /// Acknowledge every `TermUpdate` with `FrameDone` as it arrives.
    pub auto_ack: bool,
    /// `draw_ms` reported in each `FrameDone`.
    pub draw_ms: f32,
    /// Read the socket at all (false: read up to the first `Workspace`, then never again).
    pub read: bool,
    /// The workspace to attach to.
    pub attach: AttachTo,
    /// What the first tab runs when the attach creates a workspace.
    pub launch: Option<LaunchSpec>,
    /// The session variables the client sends.
    pub env: ClientEnv,
}

impl Default for ClientOptions {
    fn default() -> Self {
        Self {
            auto_ack: true,
            draw_ms: 1.0,
            read: true,
            attach: AttachTo::Default,
            launch: None,
            env: ClientEnv::default(),
        }
    }
}

/// One message from the server and when the client decoded it.
#[derive(Debug, Clone)]
pub struct Received {
    /// Decode time.
    pub at: Instant,
    /// The message.
    pub msg: ServerMsg,
}

struct ArcStream(Arc<Stream>);

impl Read for ArcStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        (&*self.0).read(buf)
    }
}

#[derive(Default)]
struct Screen {
    cols: u16,
    rows: Vec<String>,
}

/// A protocol-level client that mirrors the screen as text.
pub struct TestClient {
    stream: Arc<Stream>,
    write_lock: Arc<Mutex<()>>,
    rx: Receiver<Received>,
    acking: Arc<AtomicBool>,
    /// The latest workspace view.
    pub workspace: Option<WorkspaceView>,
    /// The latest Recently closed list.
    pub closed: Option<Vec<SessionView>>,
    /// Notices received.
    pub notices: Vec<String>,
    /// The latest selected text.
    pub selected: Option<String>,
    /// `Span` answers as `(request, range)`, in order.
    pub spans: Vec<(u32, Option<PosRange>)>,
    /// `SearchResult` answers as `(request, outcome)`, in order.
    pub searches: Vec<(u32, SearchOutcome)>,
    /// `SearchMatches` answers as `(request, matches)`, in order.
    pub visible_matches: Vec<(u32, Vec<PosRange>)>,
    /// `Link` answers as `(request, link)`, in order.
    pub links: Vec<(u32, Option<LinkView>)>,
    /// The latest `ForegroundBusy` per terminal.
    pub busy: HashMap<u64, bool>,
    screens: HashMap<u64, Screen>,
    /// The row starts of the latest update for each terminal.
    pub row_starts: HashMap<u64, Vec<Pos>>,
    /// The first position each terminal's screen still holds, as of its latest update.
    pub oldest: HashMap<u64, Pos>,
    /// The server closed the connection.
    pub eof: bool,
    /// `WindowClosed` arrived (the window was closed on purpose).
    pub window_closed: bool,
    /// Workspaces from `OpenWindow`, in order.
    pub opened: Vec<u64>,
    /// Tabs from `TabDropOffered`, in order.
    pub offers: Vec<u64>,
    /// How many `TermUpdate`s arrived per terminal.
    pub updates: HashMap<u64, usize>,
    /// The latest list of every workspace.
    pub workspaces: Option<Vec<WorkspaceSummary>>,
    /// `RepoOffer`s as `(terminal, repo, repo_name)`, in order.
    pub repo_offers: Vec<(u64, String, String)>,
    /// `TerminalNotification`s, in order.
    pub notifications: Vec<NotificationView>,
    /// `Activity` messages as `(terminal, reset, entries)`, in order.
    pub activity: Vec<(u64, bool, Vec<ActivityEntryView>)>,
    /// `ActivityOutput` answers as `(terminal, entry, text, truncated)`, in order.
    pub activity_outputs: Vec<(u64, u64, String, bool)>,
    /// `ConsentRequest`s, in order.
    pub consents: Vec<ConsentView>,
    /// The latest Overview.
    pub overview: Option<OverviewView>,
    /// How many Overviews arrived.
    pub overviews: usize,
    /// The last needs-you count received.
    pub needs_you: Option<u32>,
    /// Activation tokens of `Raise`s, in order.
    pub raises: Vec<Option<String>>,
    /// Requests of `OverviewRequest`s, in order.
    pub overview_requests: Vec<OverviewRequest>,
    /// Requests of `OpenOverview`s, in order.
    pub open_overviews: Vec<OverviewRequest>,
    /// Terminals named by `SizeReleased`, in arrival order.
    pub size_released: Vec<u64>,
    /// `HandedOff` arrived (a handoff attach was carried out in another window).
    pub handed_off: bool,
}

fn send_on(stream: &Stream, lock: &Mutex<()>, msg: &ClientMsg) -> io::Result<()> {
    let _guard = lock.lock().expect("write lock");
    write_msg(&mut &*stream, msg)
}

impl TestClient {
    fn connect(sock: &Path, opts: ClientOptions) -> Self {
        let stream = Arc::new(connect_at(sock).expect("connect_at"));
        let write_lock = Arc::new(Mutex::new(()));
        let hello = ClientMsg::Hello {
            proto: PROTO_VERSION,
            client_version: "test".into(),
        };
        send_on(&stream, &write_lock, &hello).expect("send Hello");
        let attach = ClientMsg::Attach {
            to: opts.attach,
            launch: opts.launch,
            env: Box::new(opts.env),
        };
        send_on(&stream, &write_lock, &attach).expect("send Attach");
        set_read_timeout(&stream, Some(LIVENESS)).expect("timeout");
        let mut reader = FrameReader::new(ArcStream(Arc::clone(&stream)));
        match reader.read_msg::<ServerMsg>().expect("read Welcome") {
            Some(ServerMsg::Welcome { proto, .. }) => assert_eq!(proto, PROTO_VERSION),
            other => panic!("expected Welcome, got {other:?}"),
        }
        let acking = Arc::new(AtomicBool::new(opts.auto_ack));
        let (tx, rx) = unbounded();
        let mut client = Self {
            stream: Arc::clone(&stream),
            write_lock: Arc::clone(&write_lock),
            rx,
            acking: Arc::clone(&acking),
            workspace: None,
            closed: None,
            notices: Vec::new(),
            selected: None,
            spans: Vec::new(),
            searches: Vec::new(),
            visible_matches: Vec::new(),
            links: Vec::new(),
            busy: HashMap::new(),
            screens: HashMap::new(),
            row_starts: HashMap::new(),
            oldest: HashMap::new(),
            eof: false,
            window_closed: false,
            opened: Vec::new(),
            offers: Vec::new(),
            updates: HashMap::new(),
            workspaces: None,
            repo_offers: Vec::new(),
            notifications: Vec::new(),
            activity: Vec::new(),
            activity_outputs: Vec::new(),
            consents: Vec::new(),
            overview: None,
            overviews: 0,
            needs_you: None,
            raises: Vec::new(),
            overview_requests: Vec::new(),
            open_overviews: Vec::new(),
            size_released: Vec::new(),
            handed_off: false,
        };
        // A refused attach may already have ended the connection: the
        // write can fail, and the reader still sees `WindowClosed`, then EOF.
        let _ = send_on(&stream, &write_lock, &ClientMsg::Pace { refresh_hz: 60.0 });
        if !opts.read {
            // Read up to the first workspace view (the first Overview for a
            // connection without a workspace), then stop reading forever.
            while client.workspace.is_none() && client.overview.is_none() {
                let msg = reader
                    .read_msg::<ServerMsg>()
                    .expect("read")
                    .expect("eof before workspace");
                client.apply(&msg);
            }
            drop(tx);
            return client;
        }
        set_read_timeout(&stream, None).expect("clear timeout");
        let draw_ms = opts.draw_ms;
        thread::Builder::new()
            .name("test-client-read".into())
            .spawn(move || read_loop(reader, &tx, &stream, &write_lock, &acking, draw_ms))
            .expect("spawn reader");
        client
    }

    /// Drops the connection without a `Detach`, as a crashed process does.
    pub fn disconnect(&self) {
        let _ = shutdown_stream(&self.stream);
    }

    /// Sends `msg`, panicking on failure.
    pub fn send(&self, msg: &ClientMsg) {
        send_on(&self.stream, &self.write_lock, msg).expect("send");
    }

    /// Sends `msg`; an error once the server has closed the connection.
    pub fn try_send(&self, msg: &ClientMsg) -> io::Result<()> {
        send_on(&self.stream, &self.write_lock, msg)
    }

    /// Types `s` into terminal `t`.
    pub fn type_str(&self, t: u64, s: &str) {
        self.send(&ClientMsg::Input {
            term: TerminalId::from(t),
            bytes: s.as_bytes().to_vec(),
        });
    }

    /// Turns automatic `FrameDone` on or off.
    pub fn set_acking(&self, on: bool) {
        self.acking.store(on, Ordering::SeqCst);
    }

    fn apply(&mut self, msg: &ServerMsg) {
        match msg {
            ServerMsg::Workspace(w) => self.workspace = Some(w.clone()),
            ServerMsg::ClosedSessions(s) => self.closed = Some(s.clone()),
            ServerMsg::Notice { text } => self.notices.push(text.clone()),
            ServerMsg::SelectedText { text } => self.selected = Some(text.clone()),
            ServerMsg::Span { request, range, .. } => self.spans.push((*request, *range)),
            ServerMsg::SearchResult {
                request, outcome, ..
            } => self.searches.push((*request, outcome.clone())),
            ServerMsg::SearchMatches {
                request, matches, ..
            } => self.visible_matches.push((*request, matches.clone())),
            ServerMsg::Link { request, link, .. } => self.links.push((*request, link.clone())),
            ServerMsg::WindowClosed => self.window_closed = true,
            ServerMsg::OpenWindow { workspace } => self.opened.push(workspace.0),
            ServerMsg::TabDropOffered { tab } => self.offers.push(tab.0),
            ServerMsg::Workspaces(list) => self.workspaces = Some(list.clone()),
            ServerMsg::RepoOffer {
                term,
                repo,
                repo_name,
            } => self
                .repo_offers
                .push((term.0, repo.clone(), repo_name.clone())),
            ServerMsg::TerminalNotification(n) => self.notifications.push(n.clone()),
            ServerMsg::Activity {
                term,
                reset,
                entries,
            } => self.activity.push((term.0, *reset, entries.clone())),
            ServerMsg::ActivityOutput {
                term,
                entry,
                text,
                truncated,
            } => self
                .activity_outputs
                .push((term.0, *entry, text.clone(), *truncated)),
            ServerMsg::ConsentRequest(c) => self.consents.push(c.clone()),
            ServerMsg::Overview(v) => {
                self.overview = Some(v.clone());
                self.overviews += 1;
            }
            ServerMsg::Raise { activation_token } => self.raises.push(activation_token.clone()),
            ServerMsg::OverviewRequest(r) => self.overview_requests.push(*r),
            ServerMsg::OpenOverview { request } => self.open_overviews.push(*request),
            ServerMsg::NeedsYou { count } => self.needs_you = Some(*count),
            ServerMsg::SizeReleased { term } => self.size_released.push(term.0),
            ServerMsg::HandedOff => self.handed_off = true,
            ServerMsg::ForegroundBusy { term, busy } => {
                self.busy.insert(term.0, *busy);
            }
            ServerMsg::TermUpdate(u) => {
                *self.updates.entry(u.term.0).or_default() += 1;
                self.row_starts.insert(u.term.0, u.row_starts.clone());
                self.oldest.insert(u.term.0, u.oldest);
                let s = self.screens.entry(u.term.0).or_default();
                s.cols = u.cols;
                if u.full || s.rows.len() != usize::from(u.rows) {
                    s.rows = vec![String::new(); usize::from(u.rows)];
                }
                for row in &u.changed {
                    let text: String = row.runs.iter().map(|r| r.text.as_str()).collect();
                    if let Some(slot) = s.rows.get_mut(usize::from(row.index)) {
                        *slot = text;
                    }
                }
            }
            _ => {}
        }
    }

    /// The next message within `timeout`, applied to the mirrored state.
    /// `None` on timeout or end of stream (then `eof` is set).
    pub fn next(&mut self, timeout: Duration) -> Option<Received> {
        match self.rx.recv_timeout(timeout) {
            Ok(r) => {
                self.apply(&r.msg);
                Some(r)
            }
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => {
                self.eof = true;
                None
            }
        }
    }

    /// Reads until a message satisfies `pred` (checked after applying it).
    pub fn wait_for(
        &mut self,
        what: &str,
        mut pred: impl FnMut(&Self, &ServerMsg) -> bool,
    ) -> Received {
        let deadline = Instant::now() + LIVENESS;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            assert!(!left.is_zero(), "timed out waiting for {what}");
            match self.next(left) {
                Some(r) if pred(self, &r.msg) => return r,
                Some(_) => {}
                None => assert!(!self.eof, "connection closed while waiting for {what}"),
            }
        }
    }

    /// Reads until `cond` holds for the mirrored state (checked first).
    pub fn wait_until(&mut self, what: &str, mut cond: impl FnMut(&Self) -> bool) {
        if cond(self) {
            return;
        }
        self.wait_for(what, |c, _| cond(c));
    }

    /// Waits for a workspace view satisfying `cond` and returns it.
    pub fn wait_workspace(&mut self, cond: impl Fn(&WorkspaceView) -> bool) -> WorkspaceView {
        self.wait_until("workspace view", |c| {
            c.workspace.as_ref().is_some_and(&cond)
        });
        self.workspace.clone().expect("workspace")
    }

    /// Waits for an Overview satisfying `cond` and returns it.
    pub fn wait_overview(&mut self, cond: impl Fn(&OverviewView) -> bool) -> OverviewView {
        self.wait_until("overview", |c| c.overview.as_ref().is_some_and(&cond));
        self.overview.clone().expect("overview")
    }

    /// Waits until terminal `t`'s screen contains `needle`.
    pub fn wait_screen(&mut self, t: u64, needle: &str) {
        let what = format!("{needle:?} on terminal {t}");
        self.wait_until(&what, |c| c.screen_text(t).contains(needle));
    }

    /// Waits for an update of terminal `t` satisfying `cond`.
    pub fn wait_update(
        &mut self,
        t: u64,
        cond: impl Fn(&TermUpdate) -> bool,
    ) -> (Instant, TermUpdate) {
        let r = self.wait_for(
            "term update",
            |_, m| matches!(m, ServerMsg::TermUpdate(u) if u.term.0 == t && cond(u)),
        );
        match r.msg {
            ServerMsg::TermUpdate(u) => (r.at, u),
            _ => unreachable!("predicate matched a TermUpdate"),
        }
    }

    /// Waits until the server closes the connection.
    pub fn wait_eof(&mut self) {
        let deadline = Instant::now() + LIVENESS;
        while !self.eof {
            let left = deadline.saturating_duration_since(Instant::now());
            assert!(!left.is_zero(), "connection was not closed");
            self.next(left);
        }
    }

    /// Reads until nothing arrives for `quiet`.
    pub fn drain_quiet(&mut self, quiet: Duration) {
        let deadline = Instant::now() + LIVENESS;
        while self.next(quiet).is_some() {
            assert!(Instant::now() < deadline, "terminal never went quiet");
        }
    }

    /// Terminal `t`'s mirrored screen, rows joined by newlines.
    pub fn screen_text(&self, t: u64) -> String {
        self.screens.get(&t).map_or_default(|s| s.rows.join("\n"))
    }

    /// Terminal `t`'s rows.
    pub fn screen_rows(&self, t: u64) -> Vec<String> {
        self.screens.get(&t).map_or_default(|s| s.rows.clone())
    }

    /// Terminal `t`'s size as `(cols, rows)` from its last update.
    pub fn size_of(&self, t: u64) -> Option<(u16, u16)> {
        self.screens
            .get(&t)
            .and_then(|s| u16::try_from(s.rows.len()).ok().map(|r| (s.cols, r)))
    }
}

fn read_loop(
    mut reader: FrameReader<ArcStream>,
    tx: &Sender<Received>,
    stream: &Stream,
    lock: &Mutex<()>,
    acking: &AtomicBool,
    draw_ms: f32,
) {
    while let Ok(Some(msg)) = reader.read_msg::<ServerMsg>() {
        let at = Instant::now();
        if let ServerMsg::TermUpdate(u) = &msg
            && acking.load(Ordering::SeqCst)
        {
            let _ = send_on(
                stream,
                lock,
                &ClientMsg::FrameDone {
                    seq: u.seq,
                    draw_ms,
                },
            );
        }
        if tx.send(Received { at, msg }).is_err() {
            return;
        }
    }
}

/// Terminal ids of a tab, in layout order.
pub fn leaves(tab: &TabView) -> Vec<u64> {
    tab.layout
        .nodes
        .iter()
        .filter_map(|n| match n {
            LayoutNode::Leaf(t) => Some(t.0),
            _ => None,
        })
        .collect()
}

/// Terminal ids of the active tab.
pub fn active_terms(ws: &WorkspaceView) -> Vec<u64> {
    ws.tabs.get(ws.active_tab as usize).map_or_default(leaves)
}

/// Connects and attaches, returning the client and its first terminal.
pub fn attach(server: &TestServer) -> (TestClient, u64) {
    let mut c = server.connect();
    let ws = c.wait_workspace(|w| !w.tabs.is_empty());
    let t = active_terms(&ws)[0];
    (c, t)
}

/// Waits until the router has handled everything window `c` (one with a workspace) sent, and `c` has read
/// every message the router queued for it before: the router hands the span query (for terminal 0, refused)
/// to the session after them, and the session answers it in its turn, after writing everything queued
/// before it and answering every query handed over before it.
pub fn flush(c: &mut TestClient) {
    let request = u32::try_from(c.spans.len()).expect("few spans");
    c.send(&ClientMsg::Span {
        term: TerminalId::from(0),
        request,
        at: Pos::new(ScreenView::Primary, 0, 0),
        kind: SpanKind::Word,
        word_chars: String::new(),
    });
    c.wait_until("the span answer", |c| {
        c.spans.iter().any(|(r, _)| *r == request)
    });
}

/// Tells the server window `c`'s window mode (its prefs, auto workspace per
/// repo off).
pub fn set_mode(c: &TestClient, mode: WindowModeView) {
    let mut p = ClientPrefs::default();
    p.window_mode = mode;
    c.send(&ClientMsg::SetPrefs(p));
}

/// Sends `SubscribeOverview { on: true }` and waits for the fresh view: every
/// message `c` sent before has been handled, and `c` has read what the router
/// queued for it before (the barrier for the tray and an empty window).
pub fn round_trip(c: &mut TestClient) {
    let before = c.overviews;
    c.send(&ClientMsg::SubscribeOverview { on: true });
    c.wait_until("a fresh Overview", |c| c.overviews > before);
}

/// Connects with `to` (an empty window or the tray, say) and the default
/// options otherwise.
pub fn attach_with(server: &TestServer, to: AttachTo) -> TestClient {
    server.connect_with(ClientOptions {
        attach: to,
        ..ClientOptions::default()
    })
}

/// The `Hello` a test client sends.
pub fn hello() -> ClientMsg {
    ClientMsg::Hello {
        proto: PROTO_VERSION,
        client_version: "test".into(),
    }
}

/// Sends `Hello` on a raw connection.
pub fn send_hello(s: &Stream) {
    write_msg(&mut &*s, &hello()).expect("send Hello");
}

/// Whether a new connection to `sock` is welcomed: it connects, sends
/// `Hello` and reads `Welcome`. A refused connect, a write or read that
/// fails, or any other answer is `false`.
pub fn welcomed(sock: &Path) -> bool {
    let Ok(s) = connect_at(sock) else {
        return false;
    };
    if write_msg(&mut &s, &hello()).is_err() || set_read_timeout(&s, Some(LIVENESS)).is_err() {
        return false;
    }
    matches!(
        FrameReader::new(&s).read_msg::<ServerMsg>(),
        Ok(Some(ServerMsg::Welcome { .. }))
    )
}

/// Shell text printing an OSC 7 report of folder `path`.
pub fn osc7(path: &str) -> String {
    format!("printf '\\033]7;file://localhost%s\\007' '{path}'\n")
}

/// A canonical temp dir (so `pwd` prints exactly this path).
pub fn canonical_tempdir() -> (TempDir, String) {
    let d = tempfile::tempdir().expect("tempdir");
    let p = d.path().canonicalize().expect("canonicalize");
    let s = p.to_str().expect("utf-8 path").to_owned();
    (d, s)
}

/// A view's scratch terminal as `(terminal, shown)`.
pub fn scratch_of(ws: &WorkspaceView) -> Option<(u64, bool)> {
    ws.scratch.as_ref().map(|s| (s.term.0, s.shown))
}

/// Starts terminals on real PTYs with `HOME` set to `home`, so a shell reads
/// no startup files of the user running the tests.
pub struct HomeSpawner {
    /// The `HOME` every terminal gets.
    pub home: PathBuf,
}

impl TerminalSpawner for HomeSpawner {
    fn spawn(
        &self,
        id: jetty_core::TerminalId,
        mut spec: SpawnSpec,
        sink: Arc<dyn TerminalSink>,
    ) -> Result<Box<dyn TerminalIo>, PtyError> {
        let home = self.home.to_str().expect("utf-8 home").to_owned();
        // Pin everything zsh and fish read config from to the temp HOME, so an
        // inherited ZDOTDIR or XDG_*_HOME cannot reach the user's own files.
        // The injection already set ZDOTDIR (to ours); zsh's original goes in
        // JETTY_ZSH_ZDOTDIR.
        spec.env.retain(|(k, _)| k != "JETTY_ZSH_ZDOTDIR");
        spec.env.push(("JETTY_ZSH_ZDOTDIR".into(), home.clone()));
        for (key, sub) in [
            ("XDG_CONFIG_HOME", ".config"),
            ("XDG_DATA_HOME", ".local/share"),
            ("XDG_STATE_HOME", ".local/state"),
            ("XDG_CACHE_HOME", ".cache"),
        ] {
            spec.env.push((key.into(), format!("{home}/{sub}")));
        }
        spec.env.push(("HOME".into(), home));
        PtySpawner.spawn(id, spec, sink)
    }
}

#[derive(Default)]
struct GateState {
    open: bool,
    saved: Vec<Vec<SessionRecord>>,
    layout_saves: usize,
}

type Shared = Arc<(Mutex<GateState>, Condvar)>;

/// A [`SessionStore`] and [`LayoutStore`] whose `save` blocks until its [`Gate`] is released. A layout save is
/// counted in [`Gate::layout_saves`]; only Recently closed lists are kept.
pub struct GatedStore(Shared);

/// Opens a [`GatedStore`] and reads what it has saved.
pub struct Gate(Shared);

/// Releases its [`GatedStore`] when dropped.
pub struct ReleaseOnDrop(Shared);

impl GatedStore {
    /// A store and the gate that controls it.
    pub fn new() -> (GatedStore, Gate) {
        let shared: Shared = Arc::default();
        (GatedStore(Arc::clone(&shared)), Gate(shared))
    }
}

impl SessionStore for GatedStore {
    fn load(&self) -> Result<Vec<SessionRecord>, StoreError> {
        Ok(Vec::new())
    }

    fn save(&self, items: &[SessionRecord]) -> Result<(), StoreError> {
        let (lock, cond) = &*self.0;
        let mut state = lock.lock().expect("gate");
        while !state.open {
            state = cond.wait(state).expect("gate wait");
        }
        state.saved.push(items.to_vec());
        Ok(())
    }
}

impl LayoutStore for GatedStore {
    fn load(&self) -> Result<SavedLayout, StoreError> {
        Ok(SavedLayout::default())
    }

    fn save(&self, _layout: &SavedLayout) -> Result<(), StoreError> {
        let (lock, cond) = &*self.0;
        let mut state = lock.lock().expect("gate");
        state.layout_saves += 1;
        while !state.open {
            state = cond.wait(state).expect("gate wait");
        }
        Ok(())
    }
}

impl Gate {
    /// Lets every blocked and future `save` through.
    pub fn release(&self) {
        let (lock, cond) = &*self.0;
        lock.lock().expect("gate").open = true;
        cond.notify_all();
    }

    /// The lists written so far, in order.
    pub fn saved(&self) -> Vec<Vec<SessionRecord>> {
        self.0.0.lock().expect("gate").saved.clone()
    }

    /// How many layout saves have started, finished or not.
    pub fn layout_saves(&self) -> usize {
        self.0.0.lock().expect("gate").layout_saves
    }
}

impl Gate {
    /// A guard that releases the store when dropped. Bind it after the
    /// [`TestServer`] so that, when a test fails early, it drops first and
    /// the server can exit instead of waiting on the blocked writer.
    pub fn release_on_drop(&self) -> ReleaseOnDrop {
        ReleaseOnDrop(Arc::clone(&self.0))
    }
}

impl Drop for ReleaseOnDrop {
    fn drop(&mut self) {
        Gate(Arc::clone(&self.0)).release();
    }
}
