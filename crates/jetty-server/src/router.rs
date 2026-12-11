//! The router thread: sole owner of the domain [`Model`] and the terminal
//! handles. It applies client commands, executes the model's [`Effect`]s,
//! publishes visibility for damage routing and sends workspace views, the
//! list of every workspace and the Overview.
//!
//! It never writes to a socket: everything for a client goes through that
//! client's `Outbox` (views and busy flags coalesced, the rest budgeted), so a
//! stuck client cannot stall it and one that stops reading is dropped.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::panic::{self, AssertUnwindSafe};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crossbeam_channel::{Receiver, Sender, never, select};
use jetty_core::{
    ContextKey, ContextService, Effect, Model, TerminalContext, TerminalId, UnixSeconds, WindowId,
    WorkspaceId,
};
use jetty_protocol::{
    AttachTo, ClientMsg, ClientPrefs, DesktopServicesView, OverviewView, ServerMsg,
    WorkspaceSummary,
};
use jetty_pty::{IntegrationDir, TerminalIo, TerminalSink, TerminalSpawner};
use jetty_term::TermEvent;

mod agents;
mod commands;
mod context;
mod end_workspace;
mod exit;
mod handoff;
mod held_presses;
mod input;
mod launch;
mod layout;
mod live_settings;
mod observers;
mod overview_actions;
mod panics;
mod queries;
mod rerun;
mod restore;
mod status;
#[cfg(test)]
pub(crate) mod test_support;
mod windows;
mod workspaces;

use agents::Agents;
pub use agents::{AgentEvents, NoAgents};
use held_presses::HeldPresses;
pub(crate) use panics::panic_text;
pub(crate) use status::StatusBoard;
use status::publish_visibility;

use crate::client::{ClientLink, Outbox, Shown};
use crate::damage::{DamageMap, PendingEvents, ServerSink};
use crate::helper::{Helper, HelperEnd};
use crate::latency::KeyStamps;
use crate::layout_saver::{LayoutSaver, SAVE_DELAY};
use crate::listener::Listening;
use crate::output_activity::OutputActivity;
use crate::persist::PersistWriter;
use crate::view::{
    StatusParts, ViewInputs, session_views, tab_title, terminal_cwd, workspace_view,
};
use crate::{ExitWaits, LiveSettings, ServerConfig, ServerError};
use context::ContextToRouter;
use launch::{launch_of, path_of};
use observers::{Observer, shown_elsewhere};
use queries::LinkLookup;
use rerun::PendingInput;
use windows::PendingDrop;
use workspaces::PendingTab;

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
    /// A terminal's reader left events in its pending slot (see
    /// [`PendingEvents`]): sent once per empty-to-pending change.
    TermEvents(TerminalId),
    /// A terminal's process ended (with its exit code; `None` for a signal)
    /// and its output is drained.
    TermExited(TerminalId, Option<i32>),
    /// An answer from the context service.
    Context(ContextKey, TerminalContext),
    /// An event from the agent host.
    Agent(jetty_agents::AgentEvent),
    /// The tray helper process of a launch ended.
    HelperEnded(u64, HelperEnd),
    /// Work on a terminal off the router thread panicked (a session's
    /// snapshot or query; the `&'static str` says which): the terminal is
    /// stopped as after a router-side panic (see `panics`).
    TermPanicked(TerminalId, &'static str),
}

/// How [`Router::run`] ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RouterEnd {
    /// The model allowed the exit, the inbox closed, or shutdown was asked.
    Clean,
    /// A panic no terminal could be blamed for ended everything.
    Panicked,
}

/// What a loop turn of the router came to.
enum Turn {
    Continue,
    Exit,
}

/// Why the router's wait ended.
enum Wake {
    Msg(RouterMsg),
    /// A timer is due (or nothing happened).
    Timeout,
    /// End everything and exit.
    Shutdown,
    /// A changed `config.toml` arrived.
    Live(LiveSettings),
    /// The live settings channel's sender is gone.
    LiveGone,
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
    /// The listener, from [`run`](Self::run) until the router decides to
    /// exit (see `exit`). Declared first, so a router dropped without that
    /// stop (a panic escaped `run`) stops listening before anything else
    /// drops: the store's writer waits for its last save.
    listening: Option<Listening>,
    model: Model,
    persist: PersistWriter,
    /// When the workspace layouts are saved (ADR-0034).
    layouts: LayoutSaver,
    /// The layouts loaded at start, restored when the router starts.
    to_restore: Option<jetty_core::SavedLayout>,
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
    /// Everything is ending (Quit All, a shutdown, a panic): an empty window
    /// no longer keeps the server (`keeping_alive`).
    ending: bool,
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
    /// Settings that change while the server runs; see `live_settings`.
    live: Receiver<LiveSettings>,
    sink: Arc<dyn TerminalSink>,
    damage: Arc<DamageMap>,
    /// Each terminal's events not yet applied, shared with the sink.
    pending: Arc<PendingEvents>,
    /// A taken slot's events while they are applied, kept for its capacity.
    taken: Vec<TermEvent>,
    /// A client has come (a refused one counts): until then the server
    /// waits for one, at most until `no_client_until`, rather than exit when
    /// it holds nothing.
    had_client: bool,
    /// Until when a server no client has reached waits for one (see
    /// `exit`); `None` for ever.
    no_client_until: Option<Instant>,
    /// Sessions of clients told `WindowClosed`; joined before the router
    /// returns so the message is written before the server exits.
    closing: Vec<thread::JoinHandle<()>>,
    /// A tab dropped outside its window, offered to the others.
    pending_drop: Option<PendingDrop>,
    /// The installed integration scripts, if any.
    integration_dir: Option<IntegrationDir>,
    /// Integration for launches that do not say.
    shell_integration: bool,
    /// This machine's host name: an OSC 7 folder from any other host is
    /// not a local folder.
    host_name: Option<String>,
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
    /// Busy polls since the last look at unshown terminals' folders.
    unshown_polls: u8,
    /// For each terminal a preview resized, the window whose preview resize was applied last: when its hold
    /// ends, the window showing the terminal is told so (see `observers`). No sizes are kept.
    preview_holds: HashMap<TerminalId, WindowId>,
    /// Terminals stopped after a panic: their events are dropped until they
    /// exit (see `panics`).
    stopped: HashSet<TerminalId>,
    /// Mouse presses reported to terminals and not yet released: released
    /// by the router once their window cannot reach their terminal.
    held_presses: HeldPresses,
    /// Starts a closing window's watchdog (see `exit`).
    spawn_watchdog: exit::SpawnThread,
    /// How long the exit waits for windows welcomed before it
    /// (`ExitWaits::handshake`; see `exit`).
    welcomed_wait: Duration,
    /// What answering `LinkAt` keeps between requests.
    links: LinkLookup,
}

fn now_unix() -> UnixSeconds {
    UnixSeconds(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs()),
    )
}

impl Router {
    pub(crate) fn new(
        cfg: ServerConfig,
        epoch: Instant,
        rx: Receiver<RouterMsg>,
        tx: Sender<RouterMsg>,
        shutdown: Receiver<()>,
        latency: Arc<KeyStamps>,
        waits: ExitWaits,
    ) -> Result<Self, ServerError> {
        let damage = Arc::new(DamageMap::default());
        let recent = cfg.store.load().unwrap_or_else(|e| {
            tracing::warn!(error = %e, "could not load Recently closed; starting empty");
            Vec::new()
        });
        let to_restore = cfg.layouts.load().unwrap_or_else(|e| {
            tracing::warn!(error = %e, "could not load the workspace layouts; restoring none");
            jetty_core::SavedLayout::default()
        });
        let context = cfg
            .context
            .start(Arc::new(ContextToRouter { tx: tx.clone() }));
        let persist =
            PersistWriter::spawn(cfg.store, cfg.layouts, waits.store).map_err(|source| {
                ServerError::Thread {
                    what: "persist",
                    source,
                }
            })?;
        let activity = Arc::new(OutputActivity::default());
        let pending = Arc::new(PendingEvents::default());
        let helper = Helper::new(cfg.helper, tx.clone(), cfg.helper_wanted);
        Ok(Self {
            listening: None,
            model: Model::new(recent).with_name_seed(name_seed()),
            persist,
            layouts: LayoutSaver::new(SAVE_DELAY),
            to_restore: Some(to_restore),
            spawner: cfg.spawner,
            shell: cfg.shell,
            fallback_shells: cfg.fallback_shells.into(),
            scrollback: cfg.scrollback,
            kitty_keyboard: cfg.kitty_keyboard,
            terms: HashMap::new(),
            clients: BTreeMap::new(),
            observers: BTreeMap::new(),
            overview_dirty: false,
            ending: false,
            last_overview: None,
            fresh_overview: Vec::new(),
            desktop: DesktopServicesView::default(),
            held_hint: None,
            rx,
            shutdown,
            live: cfg.live,
            sink: Arc::new(ServerSink::new(
                Arc::clone(&damage),
                Arc::clone(&activity),
                Arc::clone(&pending),
                tx,
            )),
            damage,
            pending,
            taken: Vec::new(),
            had_client: false,
            no_client_until: Instant::now().checked_add(waits.no_client),
            closing: Vec::new(),
            pending_drop: None,
            integration_dir: cfg.integration_dir,
            shell_integration: cfg.shell_integration,
            host_name: cfg.host_name,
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
            unshown_polls: 0,
            preview_holds: HashMap::new(),
            stopped: HashSet::new(),
            held_presses: HeldPresses::default(),
            spawn_watchdog: exit::spawn_thread,
            welcomed_wait: waits.handshake,
            links: LinkLookup::new(
                jetty_platform::home_dir().and_then(|p| p.into_os_string().into_string().ok()),
            ),
        })
    }

    /// Handles messages until the model allows the server to exit. A panic
    /// in a loop turn is contained (see `panics`): blamed on a terminal the
    /// router holds, it stops that terminal and the router goes on;
    /// otherwise everything is ended and the router returns
    /// [`RouterEnd::Panicked`]. Once it decides to exit, it stops
    /// `listening` before it closes any window (see `exit`); then every
    /// window is closed (those welcomed before the stop too), the store is
    /// flushed (bounded) and every terminal is killed before it returns,
    /// each step run even if one before it panicked
    /// ([`finish_exit`](Self::finish_exit)).
    pub(crate) fn run(mut self, listening: Listening) -> RouterEnd {
        let _span = tracing::info_span!("router").entered();
        self.listening = Some(listening);
        self.restore_layouts();
        let mut next_poll = Instant::now() + BUSY_POLL;
        let mut end = loop {
            let wake = self.next(next_poll);
            let mut blame = None;
            // Going on after a panic is safe only when it is blamed on a
            // terminal the router holds (`contain`): that terminal is killed
            // and its events dropped, and its exit then clears what the model
            // holds for it; the emulator lock is a `parking_lot` mutex, which
            // unlocks on unwind and does not poison. Any other panic ends
            // everything, reading the model only to record and close it.
            let turn = panic::catch_unwind(AssertUnwindSafe(|| {
                self.turn(wake, &mut blame, &mut next_poll)
            }));
            match turn {
                Ok(Turn::Continue) => {}
                Ok(Turn::Exit) => break RouterEnd::Clean,
                Err(p) => {
                    if !self.after_panic(blame, &*p) {
                        break RouterEnd::Panicked;
                    }
                }
            }
        };
        if !self.finish_exit() {
            end = RouterEnd::Panicked;
        }
        end
    }

    /// One loop turn: handles `wake`, then the timers. While a message is
    /// handled, `blame` names the terminal a panic would be blamed on.
    fn turn(
        &mut self,
        wake: Wake,
        blame: &mut Option<panics::Blame>,
        next_poll: &mut Instant,
    ) -> Turn {
        match wake {
            Wake::Msg(m) => {
                *blame = panics::blamed(&m);
                if self.dropped(*blame) {
                    self.discard(&m);
                } else {
                    self.handle(m);
                }
                *blame = None;
            }
            Wake::Live(s) => self.apply_live(s),
            // A disconnected channel is ready on every wait: stop watching it.
            Wake::LiveGone => self.live = never(),
            Wake::Timeout => {}
            Wake::ShutdownGone => {
                // Nobody can signal any more: stop watching (a
                // disconnected channel is ready on every wait).
                self.shutdown = never();
            }
            Wake::Shutdown => {
                tracing::info!("shutdown requested; ending everything, keeping the layouts");
                let fx = self.end_for_restart();
                self.apply(fx);
                return Turn::Exit;
            }
        }
        self.expire_drop();
        self.expire_placements();
        self.service_reruns();
        self.save_layouts_if_due();
        // After the message and the timers above, any of which can move a
        // terminal out of a window's reach (an expired tab drop, for one).
        self.release_lost_presses();
        self.tick_status();
        if Instant::now() >= *next_poll {
            self.poll_status();
            self.poll_busy_all();
            self.observe_unshown_cwds();
            *next_poll = Instant::now() + BUSY_POLL;
        }
        // `publish_overview` takes the flag, so read it first: attention and
        // status changes set it, and they are what the count follows.
        let stale = self.overview_dirty;
        self.publish_overview();
        if stale {
            self.publish_needs_you();
        }
        if self.had_client && self.nothing_left() {
            tracing::info!("no terminals and no windows left; exiting");
            return Turn::Exit;
        }
        if self.nobody_came() {
            tracing::info!("no client came; exiting");
            return Turn::Exit;
        }
        Turn::Continue
    }

    /// Waits for the next message, the shutdown signal, or (with clients
    /// attached, tabs waiting for placement or terminals alive) the next
    /// timer; with none of those, the end of the wait for a first client.
    ///
    /// A closed inbox cannot happen (the router holds senders of its own
    /// inbox); it takes the shutdown path.
    fn next(&self, next_poll: Instant) -> Wake {
        let idle = self.clients.is_empty()
            && self.pending_tabs.is_empty()
            && self.terms.is_empty()
            && self.layouts.deadline().is_none();
        let until = if idle {
            self.no_client_wait()
        } else {
            Some(self.next_wake(next_poll))
        };
        let Some(until) = until else {
            return select! {
                recv(self.rx) -> m => m.map_or(Wake::Shutdown, Wake::Msg),
                recv(self.shutdown) -> s => s.map_or(Wake::ShutdownGone, |()| Wake::Shutdown),
                recv(self.live) -> s => s.map_or(Wake::LiveGone, Wake::Live),
            };
        };
        let left = until.saturating_duration_since(Instant::now());
        select! {
            recv(self.rx) -> m => m.map_or(Wake::Shutdown, Wake::Msg),
            recv(self.shutdown) -> s => s.map_or(Wake::ShutdownGone, |()| Wake::Shutdown),
            recv(self.live) -> s => s.map_or(Wake::LiveGone, Wake::Live),
            default(left) => Wake::Timeout,
        }
    }

    /// Quit and End Everything: stops listening (it always ends in an exit,
    /// see `exit`), notes every terminal's folder, then ends them all
    /// (sessions go to Recently closed; the windows are closed when the
    /// returned effects are applied). The user's Quit and End Everything
    /// also clears the saved layouts ([`quit_all_clearing`](Self::quit_all_clearing)).
    fn end_everything(&mut self, now: UnixSeconds) -> Vec<Effect> {
        self.ending = true;
        self.stop_listening();
        let ts: Vec<TerminalId> = self.terms.keys().copied().collect();
        self.observe_cwds(&ts);
        self.model.quit_all(now)
    }

    fn handle(&mut self, msg: RouterMsg) {
        // Any message may change the layouts; the saver writes only real changes, at most once per delay.
        self.layouts.changed(Instant::now());
        match msg {
            RouterMsg::Attach(link) => self.attach(link),
            RouterMsg::FromClient(w, m) => self.command(w, m),
            RouterMsg::ClientGone(w) => self.detach(w),
            RouterMsg::TermEvents(t) => self.term_events(t),
            RouterMsg::TermExited(t, code) => {
                // Its reader sent every events wake before its exit, so
                // nothing is left pending here.
                self.pending.remove(t);
                if self.model.terminal(t).is_some() {
                    self.layouts.ended_on_its_own();
                }
                self.terms.remove(&t);
                self.stopped.remove(&t);
                self.forget_previews(t);
                self.context.forget(t);
                self.terminal_ended(t, code);
                let fx = self.model.terminal_exited(t, now_unix());
                self.apply(fx);
            }
            RouterMsg::Context(key, ctx) => self.on_context(key, ctx),
            RouterMsg::Agent(ev) => self.agent_event(ev),
            RouterMsg::HelperEnded(launch, end) => self.helper.ended(launch, end, Instant::now()),
            RouterMsg::TermPanicked(t, what) => self.term_panicked(t, what),
        }
    }

    fn attach(&mut self, mut link: ClientLink) {
        // Every window says which session bus it lives on, whether or not a window carries its request out.
        if link.attach != AttachTo::Tray {
            self.helper
                .session_bus_seen(Instant::now(), link.session_bus.as_deref());
        }
        if let AttachTo::Handoff {
            request,
            activation_token,
        } = &link.attach
        {
            let request = *request;
            // A launch in single window mode: the window used most recently
            // carries it out; with no window open it attaches as asked.
            if let Some(target) = self.last_focused_window() {
                let token = activation_token.clone();
                self.hand_off(target, request, token, link);
                return;
            }
            link.attach = request.attach_to();
        }
        let w = link.window;
        let launch = link.launch.as_deref().map_or_default(launch_of);
        let launch_path = link.launch.as_deref().and_then(path_of);
        let mut notice = None;
        let attached = match &link.attach {
            AttachTo::Workspace(id) => {
                let id = WorkspaceId::from(id.0);
                self.model.attach_window_to(w, id).map(|fx| (id, fx))
            }
            AttachTo::NewWorkspace { cwd_from, name } => {
                let cwd = self.new_workspace_cwd(link.launch.as_deref(), *cwd_from);
                self.new_named_workspace(name.as_deref(), |m| {
                    m.attach_window_to_new(w, cwd, launch)
                })
            }
            AttachTo::Overview | AttachTo::Tray => {
                self.attach_observer(link);
                return;
            }
            _ => self
                .attach_default(w, launch_path, launch)
                .map(|(ws, fx, said)| {
                    notice = said;
                    (ws, fx)
                }),
        };
        // A new connection's window id is fresh, so only a workspace shown elsewhere or gone is refused here.
        let Some((ws, fx)) = attached else {
            tracing::info!(window = w.get(), attach = ?link.attach, "attach refused");
            self.had_client = true;
            self.close_link(w, link);
            return;
        };
        self.register_client(w, link, ws, fx, Carried::default());
        if let Some(text) = notice {
            self.send(w, ServerMsg::Notice { text });
        }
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
            self.model.detach_window(w, now_unix());
            // The workspace is detached now: other windows' lists and the Overview show it so.
            self.overview_dirty = true;
            self.publish_workspaces();
        }
    }

    /// Forgets a client and closes its connection. Returns whether it existed.
    fn remove_client(&mut self, w: WindowId) -> bool {
        let Some(c) = self.clients.remove(&w) else {
            return false;
        };
        self.end_preview_holds_of(w);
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
        self.end_preview_holds_of(w);
        self.damage
            .set_shown(&c.link.damage, &c.streamed, &[], None);
        let now = self.since_start();
        let elsewhere = shown_elsewhere(&self.clients, &self.observers, w);
        publish_visibility(&mut self.status, elsewhere, (&c.shown, &[]), now);
        self.close_link(w, c.link);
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
                self.layouts.changed(Instant::now());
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
        if self.is_tray(w) {
            self.helper.connection_dropped();
        }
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

/// Seed for new workspace names: the start time's nanoseconds XOR the process id, so servers differ.
#[allow(clippy::cast_possible_truncation)] // Only the low bits matter for a seed.
fn name_seed() -> u64 {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos() as u64);
    nanos ^ u64::from(std::process::id())
}
