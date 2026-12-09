//! The router thread: sole owner of the domain [`Model`] and the terminal
//! handles. It applies client commands, executes the model's [`Effect`]s,
//! publishes visibility for damage routing and sends workspace views, the
//! list of every workspace and the Overview.
//!
//! It never writes to a socket: everything for a client goes through that
//! client's `Outbox` (views and busy flags coalesced, the rest budgeted), so a
//! stuck client cannot stall it and one that stops reading is dropped.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crossbeam_channel::{Receiver, Sender, never, select};
use jetty_core::{
    ContextKey, ContextService, Effect, Launch, Model, TerminalContext, TerminalId, WindowId,
    WorkspaceId,
};
use jetty_protocol::{
    AttachTo, ClientMsg, ClientPrefs, DesktopServicesView, OverviewView, ServerMsg,
    WorkspaceSummary,
};
use jetty_pty::{IntegrationDir, PtyError, SpawnSpec, TerminalIo, TerminalSink, TerminalSpawner};
use jetty_term::TermEvent;

mod agents;
mod commands;
mod context;
mod input;
mod launch;
mod observers;
mod overview_actions;
mod queries;
mod rerun;
mod status;
#[cfg(test)]
mod test_support;
mod windows;
mod workspaces;

use agents::Agents;
pub use agents::{AgentEvents, NoAgents};
pub(crate) use status::StatusBoard;
use status::publish_visibility;

use crate::client::{ClientLink, Outbox, Shown};
use crate::damage::{DamageMap, ServerSink};
use crate::helper::{Helper, HelperEnd};
use crate::latency::KeyStamps;
use crate::output_activity::OutputActivity;
use crate::persist::PersistWriter;
use crate::view::{
    StatusParts, ViewInputs, session_views, tab_title, terminal_cwd, workspace_view,
};
use crate::{ServerConfig, ServerError};
use context::ContextToRouter;
use launch::{launch_of, path_of};
use observers::{Observer, shown_elsewhere};
use rerun::PendingInput;
use windows::PendingDrop;
use workspaces::PendingTab;

/// How long a closing client gets to read its last message before the
/// connection is cut.
const CLOSE_GRACE: Duration = Duration::from_secs(2);
/// How often every live terminal's output and foreground process are sampled
/// for its status, and each attached client's terminals (every tab) for busy
/// flags (and folder-derived tab titles for changes).
const BUSY_POLL: Duration = Duration::from_millis(500);
/// Size of a new terminal until its client sends `Resize`.
const INITIAL_SIZE: (u16, u16) = (80, 24);

/// Messages into the router.
pub(crate) enum RouterMsg {
    /// A client completed the handshake.
    Attach(ClientLink),
    /// A validated command from a client.
    FromClient(WindowId, ClientMsg),
    /// A client's connection ended.
    ClientGone(WindowId),
    /// Title / cwd / bell events from a terminal's reader.
    TermEvents(TerminalId, Vec<TermEvent>),
    /// A terminal's process ended (with its exit code; `None` for a signal)
    /// and its output is drained.
    TermExited(TerminalId, Option<i32>),
    /// An answer from the context service.
    Context(ContextKey, TerminalContext),
    /// An event from the agent host.
    Agent(jetty_agents::AgentEvent),
    /// The tray helper process of a launch ended.
    HelperEnded(u64, HelperEnd),
}

/// Why the router's wait ended.
enum Wake {
    Msg(RouterMsg),
    /// A timer is due (or nothing happened).
    Timeout,
    /// Every sender of the inbox is gone.
    Disconnected,
    /// End everything and exit.
    Shutdown,
    /// The shutdown channel's sender is gone.
    ShutdownGone,
}

/// What the router knows about an attached client.
struct Client {
    link: ClientLink,
    workspace: WorkspaceId,
    /// Every terminal in the client's workspace (commands are limited to these).
    terms: Vec<TerminalId>,
    /// Terminals of the active tab, plus the scratch terminal while shown.
    visible: Vec<TerminalId>,
    /// What its session streams: `visible` plus the preview (see
    /// [`streamed_set`]).
    streamed: Vec<TerminalId>,
    /// What counts as shown for statuses (`Visible`) and looking: `visible`,
    /// or only the preview while its Overview is open (see [`shown_set`]).
    shown: Vec<TerminalId>,
    /// The preview while the window does not also show it: its session does
    /// not consume its damage (see `crate::damage`).
    preview_only: Option<TerminalId>,
    /// Last `ForegroundBusy` sent per terminal.
    busy: HashMap<TerminalId, bool>,
    /// Tab titles of the last workspace view sent.
    titles: Vec<String>,
    /// The window's workspace preferences (`ClientMsg::SetPrefs`).
    prefs: ClientPrefs,
    /// Statuses of the last workspace view sent.
    sent_status: StatusParts,
    /// The window receives the Overview (`ClientMsg::SubscribeOverview`).
    subscribed: bool,
    /// The terminal its open Overview previews, if any (only while
    /// subscribed).
    preview: Option<TerminalId>,
    /// Whether the window has focus (`ClientMsg::WindowFocused`).
    focused: bool,
    /// When the window last gained focus.
    focused_at: Option<Instant>,
}

/// What a new client starts with: defaults for a window that attached, the
/// state of an empty window that chose a workspace.
#[derive(Default)]
struct Carried {
    prefs: ClientPrefs,
    subscribed: bool,
    preview: Option<TerminalId>,
    focused: bool,
    focused_at: Option<Instant>,
}

/// The terminals a window streams: those it shows (`visible`) and the one
/// its Overview previews, once each; and the preview when only previewed.
/// A preview of a terminal it shows is not streamed again.
fn streamed_set(
    visible: &[TerminalId],
    preview: Option<TerminalId>,
) -> (Vec<TerminalId>, Option<TerminalId>) {
    let only = preview.filter(|p| !visible.contains(p));
    let mut streamed = visible.to_vec();
    streamed.extend(only);
    (streamed, only)
}

/// The terminals a window counts as shown (statuses and looking): those it
/// shows (`visible`), or while `subscribed` only the one its Overview
/// previews, since the Overview covers its panes (#128).
fn shown_set(
    visible: &[TerminalId],
    preview: Option<TerminalId>,
    subscribed: bool,
) -> Vec<TerminalId> {
    if subscribed {
        preview.into_iter().collect()
    } else {
        streamed_set(visible, preview).0
    }
}

#[allow(clippy::struct_excessive_bools)] // independent switches: config copies and dirty flags
pub(crate) struct Router {
    model: Model,
    persist: PersistWriter,
    spawner: Arc<dyn TerminalSpawner>,
    shell: Vec<String>,
    /// Shells to try when `shell` cannot be started.
    fallback_shells: VecDeque<Vec<String>>,
    scrollback: usize,
    kitty_keyboard: bool,
    terms: HashMap<TerminalId, Box<dyn TerminalIo>>,
    clients: BTreeMap<WindowId, Client>,
    /// Connections without a workspace: empty windows and the tray helper.
    observers: BTreeMap<WindowId, Observer>,
    /// Something the Overview shows may have changed since it was last
    /// published.
    overview_dirty: bool,
    /// The Overview last published to subscribers.
    last_overview: Option<OverviewView>,
    /// Subscribers that asked for the Overview (they just attached or
    /// subscribed): the next publish sends them its view even when it equals
    /// the last one.
    fresh_overview: Vec<WindowId>,
    /// What the tray helper last reported about the desktop.
    desktop: DesktopServicesView,
    /// The tray helper's hint, held until a window attaches.
    held_hint: Option<String>,
    rx: Receiver<RouterMsg>,
    /// A message here ends everything (`SIGTERM`); replaced by `never()`
    /// once its sender is gone.
    shutdown: Receiver<()>,
    sink: Arc<dyn TerminalSink>,
    damage: Arc<DamageMap>,
    /// No exit before the first client: the server is started for one. A
    /// refused client counts, so a server started for it does not idle.
    had_client: bool,
    /// Sessions of clients told `WindowClosed`; joined before the router
    /// returns so the message is written before the server exits.
    closing: Vec<thread::JoinHandle<()>>,
    /// A tab dropped outside its window, offered to the others.
    pending_drop: Option<PendingDrop>,
    /// The installed integration scripts, if any.
    integration_dir: Option<IntegrationDir>,
    /// Integration for launches that do not say.
    shell_integration: bool,
    /// How long a re-run waits for the first prompt.
    rerun_prompt_timeout: Duration,
    /// Longest selection answered in full.
    selection_limit: usize,
    /// Commands to type at a reopened shell's first prompt.
    pending_input: HashMap<TerminalId, PendingInput>,
    /// Launched commands (not shells): when they started and how a notice
    /// names them, for the notice when one fails at once.
    started: HashMap<TerminalId, (Instant, String)>,
    /// Resolves terminals' contexts off this thread; answers come back as
    /// [`RouterMsg::Context`].
    context: Box<dyn ContextService>,
    /// The workspace list last given to every client.
    sent_workspaces: Vec<WorkspaceSummary>,
    /// The needs-you count last sent to the windows; `None` before the first.
    sent_needs_you: Option<u32>,
    /// The id of the next context probe.
    next_probe: u64,
    /// New tabs waiting for their folder's repo, by probe id.
    pending_tabs: HashMap<u64, PendingTab>,
    /// When the server started: the status clock counts from here.
    epoch: Instant,
    /// Every live terminal's status.
    status: StatusBoard,
    /// Output counters the PTY readers bump, sampled by the status poll.
    activity: Arc<OutputActivity>,
    /// The agent host and the activity feed.
    agents: Agents,
    /// The tray helper's launcher and launch bookkeeping.
    helper: Helper,
    /// The latency trace's key stamps (see `crate::latency`).
    latency: Arc<KeyStamps>,
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

impl Router {
    pub(crate) fn new(
        cfg: ServerConfig,
        epoch: Instant,
        rx: Receiver<RouterMsg>,
        tx: Sender<RouterMsg>,
        shutdown: Receiver<()>,
        damage: Arc<DamageMap>,
        latency: Arc<KeyStamps>,
    ) -> Result<Self, ServerError> {
        let recent = cfg.store.load().unwrap_or_else(|e| {
            tracing::warn!(error = %e, "could not load Recently closed; starting empty");
            Vec::new()
        });
        let context = cfg
            .context
            .start(Arc::new(ContextToRouter { tx: tx.clone() }));
        let persist = PersistWriter::spawn(cfg.store).map_err(|source| ServerError::Thread {
            what: "persist",
            source,
        })?;
        let activity = Arc::new(OutputActivity::default());
        let helper = Helper::new(cfg.helper, tx.clone());
        Ok(Self {
            model: Model::new(recent),
            persist,
            spawner: cfg.spawner,
            shell: cfg.shell,
            fallback_shells: cfg.fallback_shells.into(),
            scrollback: cfg.scrollback,
            kitty_keyboard: cfg.kitty_keyboard,
            terms: HashMap::new(),
            clients: BTreeMap::new(),
            observers: BTreeMap::new(),
            overview_dirty: false,
            last_overview: None,
            fresh_overview: Vec::new(),
            desktop: DesktopServicesView::default(),
            held_hint: None,
            rx,
            shutdown,
            sink: Arc::new(ServerSink::new(
                Arc::clone(&damage),
                Arc::clone(&activity),
                tx,
            )),
            damage,
            had_client: false,
            closing: Vec::new(),
            pending_drop: None,
            integration_dir: cfg.integration_dir,
            shell_integration: cfg.shell_integration,
            rerun_prompt_timeout: cfg.rerun_prompt_timeout,
            selection_limit: cfg.selection_limit,
            pending_input: HashMap::new(),
            started: HashMap::new(),
            context,
            sent_workspaces: Vec::new(),
            sent_needs_you: None,
            next_probe: 0,
            pending_tabs: HashMap::new(),
            epoch,
            status: StatusBoard::new(cfg.status),
            activity,
            agents: Agents::new(cfg.agents, cfg.hook_socket),
            helper,
            latency,
        })
    }

    /// Handles messages until the model allows the server to exit.
    pub(crate) fn run(mut self) {
        let _span = tracing::info_span!("router").entered();
        let mut next_poll = Instant::now() + BUSY_POLL;
        loop {
            match self.next(next_poll) {
                Wake::Msg(m) => self.handle(m),
                Wake::Timeout => {}
                Wake::ShutdownGone => {
                    // Nobody can signal any more: stop watching (a
                    // disconnected channel is ready on every wait).
                    self.shutdown = never();
                }
                Wake::Disconnected => break,
                Wake::Shutdown => {
                    tracing::info!("shutdown requested; ending everything");
                    let fx = self.end_everything(now_unix());
                    self.apply(fx);
                    break;
                }
            }
            self.expire_drop();
            self.expire_placements();
            self.service_reruns();
            self.tick_status();
            if Instant::now() >= next_poll {
                self.poll_status();
                self.poll_busy_all();
                next_poll = Instant::now() + BUSY_POLL;
            }
            // `publish_overview` takes the flag, so read it first: attention and
            // status changes set it, and they are what the count follows.
            let stale = self.overview_dirty;
            self.publish_overview();
            if stale {
                self.publish_needs_you();
            }
            if self.had_client && self.model.should_exit(self.clients.len()) {
                tracing::info!("no terminals and no clients left; exiting");
                break;
            }
        }
        let windows: Vec<WindowId> = self.clients.keys().copied().collect();
        for w in windows {
            self.remove_client(w);
        }
        self.close_observers();
        for h in self.closing.drain(..) {
            // Bounded: `close_window` arms a watchdog that shuts a stuck
            // client's socket down.
            let _ = h.join();
        }
        // The last Recently closed list is on disk before the server exits.
        self.persist.finish();
        // Sessions may share a handle, so dropping the router's copy need
        // not be the last: end every process explicitly.
        for h in self.terms.values() {
            h.kill();
        }
        self.terms.clear();
    }

    /// Waits for the next message, the shutdown signal, or (with clients
    /// attached, tabs waiting for placement or terminals alive) the next
    /// timer.
    fn next(&self, next_poll: Instant) -> Wake {
        if self.clients.is_empty() && self.pending_tabs.is_empty() && self.terms.is_empty() {
            select! {
                recv(self.rx) -> m => m.map_or(Wake::Disconnected, Wake::Msg),
                recv(self.shutdown) -> s => s.map_or(Wake::ShutdownGone, |()| Wake::Shutdown),
            }
        } else {
            let left = self
                .next_wake(next_poll)
                .saturating_duration_since(Instant::now());
            select! {
                recv(self.rx) -> m => m.map_or(Wake::Disconnected, Wake::Msg),
                recv(self.shutdown) -> s => s.map_or(Wake::ShutdownGone, |()| Wake::Shutdown),
                default(left) => Wake::Timeout,
            }
        }
    }

    /// Quit and End Everything: notes every terminal's folder, then ends
    /// them all (sessions go to Recently closed, every window is closed).
    fn end_everything(&mut self, now: u64) -> Vec<Effect> {
        let ts: Vec<TerminalId> = self.terms.keys().copied().collect();
        self.observe_cwds(&ts);
        self.model.quit_all(now)
    }

    fn handle(&mut self, msg: RouterMsg) {
        match msg {
            RouterMsg::Attach(link) => self.attach(link),
            RouterMsg::FromClient(w, m) => self.command(w, m),
            RouterMsg::ClientGone(w) => self.detach(w),
            RouterMsg::TermEvents(t, ev) => self.term_events(t, ev),
            RouterMsg::TermExited(t, code) => {
                self.terms.remove(&t);
                self.forget_previews(t);
                self.context.forget(t);
                self.terminal_ended(t, code);
                let fx = self.model.terminal_exited(t, now_unix());
                self.apply(fx);
            }
            RouterMsg::Context(key, ctx) => self.on_context(key, ctx),
            RouterMsg::Agent(ev) => self.agent_event(ev),
            RouterMsg::HelperEnded(launch, end) => self.helper.ended(launch, end, Instant::now()),
        }
    }

    fn attach(&mut self, link: ClientLink) {
        let w = link.window;
        let launch = link.launch.as_deref().map_or_default(launch_of);
        let launch_path = link.launch.as_deref().and_then(path_of);
        let (ws, fx) = match &link.attach {
            AttachTo::Workspace(id) => {
                let id = WorkspaceId::from(id.0);
                let Some(fx) = self.model.attach_window_to(w, id) else {
                    tracing::info!(window = w.get(), workspace = id.get(), "attach refused");
                    self.had_client = true;
                    self.close_link(w, link);
                    return;
                };
                (id, fx)
            }
            AttachTo::NewWorkspace { cwd_from } => {
                let cwd = self.new_workspace_cwd(link.launch.as_deref(), *cwd_from);
                self.model.attach_window_to_new(w, cwd, launch)
            }
            AttachTo::Overview | AttachTo::Tray => {
                self.attach_observer(link);
                return;
            }
            _ => self
                .model
                .attach_window_with(w, now_unix(), launch_path, launch),
        };
        self.register_client(w, link, ws, fx, Carried::default());
    }

    /// Registers window `w`, which the model shows `ws` in, applies `fx` and
    /// gives it what a window gets on attach: the workspace list, Recently
    /// closed, busy flags and a held desktop hint.
    fn register_client(
        &mut self,
        w: WindowId,
        link: ClientLink,
        ws: WorkspaceId,
        fx: Vec<Effect>,
        carried: Carried,
    ) {
        self.clients.insert(
            w,
            Client {
                link,
                workspace: ws,
                terms: Vec::new(),
                visible: Vec::new(),
                // An empty window's session already streams its preview,
                // which alone counts as shown while its Overview is open.
                streamed: carried.preview.into_iter().collect(),
                shown: carried.preview.into_iter().collect(),
                preview_only: carried.preview,
                busy: HashMap::new(),
                titles: Vec::new(),
                prefs: carried.prefs,
                sent_status: StatusParts::default(),
                subscribed: carried.subscribed,
                preview: carried.preview,
                focused: carried.focused,
                focused_at: carried.focused_at,
            },
        );
        self.had_client = true;
        tracing::info!(window = w.get(), workspace = ws.get(), "client attached");
        self.helper.window_attached(Instant::now());
        self.apply(fx);
        self.give_workspaces(w);
        self.give_needs_you(w);
        let closed = session_views(self.model.recently_closed());
        self.send(w, ServerMsg::ClosedSessions(closed));
        self.poll_busy(w);
        self.give_held_hint(w);
    }

    /// The client left (`Detach` or connection end): its workspace stays.
    /// An observer is just forgotten.
    fn detach(&mut self, w: WindowId) {
        if self.remove_observer(w) {
            return;
        }
        self.cancel_drop_from(w);
        // The terminals stay unobserved while detached: note their folders now.
        let terms = self.clients.get(&w).map_or_default(|c| c.terms.clone());
        self.observe_cwds(&terms);
        if self.remove_client(w) {
            let fx = self.model.detach_window(w, now_unix());
            self.apply(fx);
        }
    }

    /// Forgets a client and closes its connection. Returns whether it existed.
    fn remove_client(&mut self, w: WindowId) -> bool {
        let Some(c) = self.clients.remove(&w) else {
            return false;
        };
        self.damage
            .set_shown(&c.link.damage, &c.streamed, &[], None);
        let now = self.since_start();
        let elsewhere = shown_elsewhere(&self.clients, &self.observers, w);
        publish_visibility(&mut self.status, elsewhere, (&c.shown, &[]), now);
        // Also unblocks a session thread stuck writing to a client that
        // stopped reading.
        c.link.stream.shutdown();
        tracing::info!(window = w.get(), "client removed");
        true
    }

    /// Closes a client's window on purpose: tells it so, after everything
    /// already queued for it, and lets its session end the connection.
    fn close_window(&mut self, w: WindowId) {
        let Some(c) = self.clients.remove(&w) else {
            return;
        };
        self.damage
            .set_shown(&c.link.damage, &c.streamed, &[], None);
        let now = self.since_start();
        let elsewhere = shown_elsewhere(&self.clients, &self.observers, w);
        publish_visibility(&mut self.status, elsewhere, (&c.shown, &[]), now);
        self.close_link(w, c.link);
    }

    /// Tells a client (registered or refused) its window is closed and lets
    /// its session end the connection.
    fn close_link(&mut self, w: WindowId, link: ClientLink) {
        let ClientLink {
            out,
            stream,
            session,
            ..
        } = link;
        out.close(ServerMsg::WindowClosed);
        // A client that stopped reading would keep its session stuck in the
        // write: cut the connection after a grace period.
        let spawned = thread::Builder::new()
            .name(format!("jetty-close-{}", w.get()))
            .spawn(move || {
                thread::sleep(CLOSE_GRACE);
                stream.shutdown();
            });
        if let Err(e) = spawned {
            tracing::warn!(error = %e, "could not start close watchdog");
        }
        self.closing.retain(|h| !h.is_finished());
        self.closing.push(session);
        tracing::info!(window = w.get(), "window closed");
    }

    /// Executes effects in order; effects produced while doing so (a failed
    /// spawn ends its terminal) are appended. Views are sent once at the end.
    fn apply(&mut self, fx: Vec<Effect>) {
        self.overview_dirty = true;
        let mut queue: VecDeque<Effect> = fx.into();
        let mut changed: Vec<WorkspaceId> = Vec::new();
        let mut persisted = false;
        while let Some(effect) = queue.pop_front() {
            match effect {
                Effect::SpawnTerminal { id, cwd, launch } => {
                    self.track_status(id);
                    match self.spawn(id, cwd.as_deref(), &launch) {
                        Ok(()) => {
                            self.locate_terminal(id);
                            self.agent_terminal_started(id, cwd.as_deref());
                        }
                        Err(e) => {
                            self.untrack_status(id);
                            tracing::error!(terminal = id.get(), error = %e, "could not start terminal");
                            self.broadcast(&ServerMsg::Notice {
                                text: format!("Could not start a terminal: {e}"),
                            });
                            queue.extend(self.model.terminal_exited(id, now_unix()));
                        }
                    }
                }
                Effect::TypeAtFirstPrompt { id, text } => self.type_at_first_prompt(id, text),
                Effect::KillTerminal(t) => {
                    self.forget_previews(t);
                    self.forget_terminal(t);
                    self.context.forget(t);
                    if let Some(h) = self.terms.remove(&t) {
                        h.kill();
                    }
                }
                Effect::PersistRecentlyClosed => {
                    self.persist.save(self.model.recently_closed().to_vec());
                    persisted = true;
                }
                Effect::WorkspaceChanged(ws) => {
                    if !changed.contains(&ws) {
                        changed.push(ws);
                    }
                }
                Effect::CloseWindow(w) => self.close_window(w),
                // Checked after every message in `run`.
                Effect::ServerMayExit => {}
            }
        }
        for ws in changed {
            self.refresh(ws);
        }
        if persisted {
            let msg = ServerMsg::ClosedSessions(session_views(self.model.recently_closed()));
            self.broadcast(&msg);
            self.tell_observers(&msg);
        }
        self.publish_workspaces();
    }

    /// Starts terminal `id`: `launch.command` if it has one, else the shell
    /// with a fresh integration nonce. If the shell cannot be started, the
    /// fallback shells are tried in order; the first that starts becomes the
    /// shell from then on, and every client gets a notice naming the `shell`
    /// setting.
    fn spawn(
        &mut self,
        id: TerminalId,
        cwd: Option<&str>,
        launch: &Launch,
    ) -> Result<(), PtyError> {
        if !launch.command.is_empty() {
            return self.spawn_command(id, cwd, launch);
        }
        let nonce = jetty_platform::random_nonce()
            .inspect_err(|e| tracing::warn!(error = %e, "no integration nonce"))
            .ok();
        let spec = self.shell_spec(id, &self.shell, cwd, launch, nonce.as_deref());
        let first = match self.spawn_with(id, spec) {
            Ok(handle) => {
                self.terms.insert(id, handle);
                self.arm(id, nonce);
                return Ok(());
            }
            Err(e) => e,
        };
        while let Some(shell) = self.fallback_shells.pop_front() {
            let spec = self.shell_spec(id, &shell, cwd, launch, nonce.as_deref());
            match self.spawn_with(id, spec) {
                Ok(handle) => {
                    tracing::warn!(bad = ?self.shell, using = ?shell, error = %first, "shell fell back");
                    let text = format!(
                        "Could not start the shell {} ({first}); using {} instead. \
                         Check the `shell` setting in config.toml.",
                        self.shell.join(" "),
                        shell.join(" "),
                    );
                    self.shell = shell;
                    self.broadcast(&ServerMsg::Notice { text });
                    self.terms.insert(id, handle);
                    self.arm(id, nonce);
                    return Ok(());
                }
                Err(e) => tracing::debug!(shell = ?shell, error = %e, "fallback shell failed"),
            }
        }
        Err(first)
    }

    /// A spec running `shell` in `cwd` at the initial size.
    fn base_spec(&self, shell: Vec<String>, cwd: Option<&str>) -> SpawnSpec {
        SpawnSpec {
            shell,
            cwd: cwd.map(str::to_owned),
            cols: INITIAL_SIZE.0,
            rows: INITIAL_SIZE.1,
            scrollback: self.scrollback,
            kitty_keyboard: self.kitty_keyboard,
            ..SpawnSpec::default()
        }
    }

    /// Starts `spec` for terminal `id`; if a remembered folder is gone,
    /// starts it in the server's folder instead.
    fn spawn_with(&self, id: TerminalId, spec: SpawnSpec) -> Result<Box<dyn TerminalIo>, PtyError> {
        let retry = spec.cwd.is_some().then(|| SpawnSpec {
            cwd: None,
            ..spec.clone()
        });
        match (self.spawner.spawn(id, spec, Arc::clone(&self.sink)), retry) {
            (Err(e), Some(retry)) => {
                tracing::debug!(terminal = id.get(), error = %e, "retrying without cwd");
                self.spawner.spawn(id, retry, Arc::clone(&self.sink))
            }
            (r, _) => r,
        }
    }

    /// Sends workspace `ws`'s view to the client showing it and updates what
    /// that client sees. A workspace removed meanwhile is skipped.
    fn refresh(&mut self, ws: WorkspaceId) {
        // Titles that follow a folder change through here without `apply`.
        self.overview_dirty = true;
        let Some(wk) = self.model.workspace(ws) else {
            return;
        };
        let Some(w) = wk.shown_in else {
            return;
        };
        // The active tab's terminals, plus the scratch while it is shown.
        let mut visible = wk
            .tabs
            .get(wk.active_tab)
            .map_or_default(|t| t.layout.terminals());
        visible.extend(wk.scratch.iter().filter(|s| s.shown).map(|s| s.terminal));
        let Some(c) = self.clients.get(&w) else {
            return;
        };
        let (streamed, only) = streamed_set(&visible, c.preview);
        let shown = shown_set(&visible, c.preview, c.subscribed);
        // Before the view, so a status timer this lets fire is in it.
        self.publish_shown(w, shown);
        let (Some(wk), Some(c)) = (self.model.workspace(ws), self.clients.get_mut(&w)) else {
            return;
        };
        let terms = &self.terms;
        let inputs = ViewInputs {
            cwd_of: &|t| terms.get(&t).and_then(|h| h.cwd()),
            status: &self.status,
        };
        let view = workspace_view(wk, &self.model, &inputs);
        c.titles = view.tabs.iter().map(|t| t.title.clone()).collect();
        c.sent_status = StatusParts::of(&view);
        c.link.out.msg(ServerMsg::Workspace(view));
        let terms = wk.terminals();
        let entered: Vec<TerminalId> = terms
            .iter()
            .filter(|t| !c.terms.contains(t))
            .copied()
            .collect();
        c.terms = terms;
        let reshown = visible != c.visible;
        c.visible = visible;
        self.stream(w, streamed, only);
        // After the view, so the window knows the terminals first.
        self.terminals_entered(w, &entered);
        if reshown {
            self.poll_busy(w);
        }
    }

    /// Window `w` now counts `shown` as shown (see [`shown_set`]): tells the
    /// status engines what it stopped and started showing.
    fn publish_shown(&mut self, w: WindowId, shown: Vec<TerminalId>) {
        let Some(c) = self.clients.get(&w) else {
            return;
        };
        let now = self.since_start();
        let elsewhere = shown_elsewhere(&self.clients, &self.observers, w);
        publish_visibility(&mut self.status, elsewhere, (&c.shown, &shown), now);
        if let Some(c) = self.clients.get_mut(&w) {
            c.shown = shown;
        }
    }

    /// Makes window `w`'s session stream `streamed`, with `only` (the
    /// preview, when only previewed) in full (see [`streamed_set`]).
    /// Statuses are the caller's ([`publish_shown`](Self::publish_shown)).
    fn stream(&mut self, w: WindowId, streamed: Vec<TerminalId>, only: Option<TerminalId>) {
        let Some(c) = self.clients.get_mut(&w) else {
            return;
        };
        if streamed == c.streamed && only == c.preview_only {
            return;
        }
        stream(
            &self.damage,
            &self.terms,
            &c.link,
            (&c.streamed, &streamed),
            only,
        );
        c.streamed = streamed;
        c.preview_only = only;
    }

    /// Sends `ForegroundBusy` for every terminal in client `w`'s workspace
    /// (all tabs, so closing a background tab can ask first) whose state
    /// changed or was never sent.
    fn poll_busy(&mut self, w: WindowId) {
        let Some(c) = self.clients.get_mut(&w) else {
            return;
        };
        let mut overflowed = false;
        for t in &c.terms {
            let Some(h) = self.terms.get(t) else {
                continue;
            };
            // The status poll's sample when there is one (one ioctl per
            // terminal per poll), else asked now.
            let shell = self.status.foreground_is_shell(*t).unwrap_or_else(|| {
                self.status
                    .shell_owns(*t, h.foreground_pid(), h.shell_pid())
            });
            let busy = !shell;
            if c.busy.insert(*t, busy) != Some(busy) {
                let msg = ServerMsg::ForegroundBusy {
                    term: (*t).into(),
                    busy,
                };
                if !c.link.out.msg(msg) {
                    overflowed = true;
                    break;
                }
            }
        }
        let terms = &c.terms;
        c.busy.retain(|t, _| terms.contains(t));
        c.link.out.retain_busy(terms);
        if overflowed {
            self.drop_overflowed(w);
        }
    }

    /// Every [`BUSY_POLL`]: busy flags, and tab titles that follow a folder
    /// only the OS knows (a shell without OSC 7 changing directory).
    fn poll_busy_all(&mut self) {
        let windows: Vec<WindowId> = self.clients.keys().copied().collect();
        for w in windows {
            self.poll_busy(w);
            // One `/proc` read per terminal not reporting OSC 7, per poll.
            let terms = self.clients.get(&w).map_or_default(|c| c.terms.clone());
            self.observe_cwds(&terms);
            if self.titles_changed(w)
                && let Some(ws) = self.clients.get(&w).map(|c| c.workspace)
            {
                self.refresh(ws);
            }
        }
    }

    /// Whether client `w`'s tab titles differ from the last view it was sent.
    fn titles_changed(&self, w: WindowId) -> bool {
        let Some(c) = self.clients.get(&w) else {
            return false;
        };
        let Some(wk) = self.model.workspace(c.workspace) else {
            return false;
        };
        let cwd_of = |t| self.io_cwd(t);
        let inputs = ViewInputs {
            cwd_of: &cwd_of,
            status: &self.status,
        };
        wk.tabs.len() != c.titles.len()
            || wk
                .tabs
                .iter()
                .zip(&c.titles)
                .any(|(tab, sent)| tab_title(tab, &self.model, &inputs) != *sent)
    }

    /// The folder the OS reports for terminal `t`.
    fn io_cwd(&self, t: TerminalId) -> Option<String> {
        self.terms.get(&t).and_then(|h| h.cwd())
    }

    /// The folder known for terminal `t`: reported by its shell (OSC 7),
    /// else as the OS reports it now, else as last observed.
    fn known_cwd(&self, t: TerminalId) -> Option<String> {
        terminal_cwd(t, &self.model, &|t| self.io_cwd(t))
    }

    /// Records the folders the OS reports for `ts` (one `/proc` read each),
    /// so titles, Recently closed records and reopening have a folder even
    /// when the shell reports none. A reported folder is never replaced. A
    /// changed folder is located again.
    fn observe_cwds(&mut self, ts: &[TerminalId]) {
        for &t in ts {
            if self.model.terminal(t).is_some_and(|i| !i.cwd.is_reported())
                && let Some(cwd) = self.io_cwd(t)
                && self.model.observe_cwd(t, cwd)
            {
                self.locate_terminal(t);
            }
        }
    }

    /// Like [`observe_cwds`](Self::observe_cwds) for `ws`'s scratch terminal,
    /// when every tab left passes `closing`: the close or move retires the
    /// workspace, which ends its scratch terminal too.
    fn record_scratch_cwd_if_emptied(
        &mut self,
        ws: WorkspaceId,
        closing: impl Fn(&jetty_core::Tab) -> bool,
    ) {
        let scratch = self
            .model
            .workspace(ws)
            .filter(|wk| wk.tabs.iter().all(&closing))
            .and_then(|wk| wk.scratch)
            .map(|s| s.terminal);
        if let Some(s) = scratch {
            self.observe_cwds(&[s]);
        }
    }

    /// Answers a selection: the text (or an empty one over the limit), then
    /// the notice if there is one.
    fn send_selection(&mut self, w: WindowId, text: String) {
        let limit = self.selection_limit;
        if self
            .clients
            .get(&w)
            .is_some_and(|c| !crate::copy::queue_selection(&c.link.out, text, limit))
        {
            self.drop_overflowed(w);
        }
    }

    /// The outbox of connection `w`: a window or an observer.
    fn outbox(&self, w: WindowId) -> Option<&Outbox> {
        match (self.clients.get(&w), self.observers.get(&w)) {
            (Some(c), _) => Some(&c.link.out),
            (None, Some(o)) => Some(&o.link.out),
            (None, None) => None,
        }
    }

    /// Queues `msg` for connection `w` (a window or an observer); one over
    /// its backlog budget is dropped like a lost connection.
    fn send(&mut self, w: WindowId, msg: ServerMsg) {
        if self.outbox(w).is_some_and(|out| !out.msg(msg)) {
            self.drop_overflowed(w);
        }
    }

    fn broadcast(&mut self, msg: &ServerMsg) {
        let full: Vec<WindowId> = self
            .clients
            .iter()
            .filter(|(_, c)| !c.link.out.msg(msg.clone()))
            .map(|(w, _)| *w)
            .collect();
        for w in full {
            self.drop_overflowed(w);
        }
    }

    /// Drops a client whose queue refused a message (it stopped reading and
    /// is over its budget, or its session already ended): closes its
    /// connection and detaches it, so its workspace survives.
    fn drop_overflowed(&mut self, w: WindowId) {
        tracing::warn!(
            window = w.get(),
            "client's queue refused a message (over budget or session ended); dropping it"
        );
        self.detach(w);
    }
}

/// Tells connection `link`'s damage routing and session that it streams
/// `new` instead of `old`: newly streamed terminals get a full update, then
/// updates on damage. It consumes the damage of each except `preview_only`
/// (see `crate::damage`). The damage map learns it before the session, so
/// no damage is missed: the session treats newly shown terminals as fully
/// dirty anyway.
fn stream(
    damage: &DamageMap,
    terms: &HashMap<TerminalId, Box<dyn TerminalIo>>,
    link: &ClientLink,
    (old, new): (&[TerminalId], &[TerminalId]),
    preview_only: Option<TerminalId>,
) {
    damage.set_shown(&link.damage, old, new, preview_only);
    let shown = new
        .iter()
        .filter_map(|t| {
            terms.get(t).map(|h| Shown {
                id: *t,
                state: Arc::clone(h.state()),
            })
        })
        .collect();
    link.out.show(shown);
}
