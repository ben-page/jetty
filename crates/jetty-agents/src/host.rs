//! The agent host: one thread (`jetty-agents`) that detects agents, runs their monitors, does
//! every file read and watch they ask for, takes hook events, and asks for and performs the
//! consented settings write.
//!
//! The server talks to it through [`AgentService`] and hears back through an [`AgentSink`];
//! nothing here runs on the router, a PTY reader or the render loop.

mod consent;
mod foreground;
mod terminal;

use std::collections::{HashMap, VecDeque};
use std::io;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use crossbeam_channel::{Receiver, Sender, never, select, tick, unbounded};
use jetty_core::TerminalId;
use jetty_core::{
    AdapterId, AgentAdapter, AgentInput, AgentSessionId, ConsentChoiceCore, DetectContext,
    Detection, ForegroundProcess, LaunchPlan, LaunchRequest, MonitorContext,
};
use jetty_core::{ConsentState, ConsentStore};
use jetty_platform::PlatformError;

use self::consent::Consent;
use self::terminal::{Agent, Terminal, drive};
use crate::files::Watch;
use crate::guard::guarded;
use crate::hook_listener::HOOK_LINE_TIMEOUT;
use crate::hook_listener::HookListener;
use crate::paths::lexical;
use crate::service::{AgentCmd, AgentEvent, AgentService, AgentSink};
use crate::{TICK_INTERVAL, settings_write};

/// How often watched files are checked.
pub(crate) const POLL_INTERVAL: Duration = Duration::from_millis(250);
/// The shortest interval the host runs at: a zero one would make its timers fire without pause.
const MIN_INTERVAL: Duration = Duration::from_millis(1);
/// The host thread's name.
const THREAD_NAME: &str = "jetty-agents";

/// The agent host's intervals.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct AgentHostConfig {
    /// How often watched files are checked.
    pub poll_interval: Duration,
    /// How often the host sends `AgentInput::Tick`.
    pub tick_interval: Duration,
    /// How long a hook peer has to send its whole line.
    pub hook_line_timeout: Duration,
}

impl AgentHostConfig {
    /// A configuration polling every `poll_interval`, ticking every `tick_interval`, and giving a
    /// hook peer `hook_line_timeout` for its line.
    #[must_use]
    pub const fn new(
        poll_interval: Duration,
        tick_interval: Duration,
        hook_line_timeout: Duration,
    ) -> Self {
        Self {
            poll_interval,
            tick_interval,
            hook_line_timeout,
        }
    }
}

impl Default for AgentHostConfig {
    /// Polls every 250 ms, ticks every 2 s and gives a hook peer 2 s for its line.
    fn default() -> Self {
        Self::new(POLL_INTERVAL, TICK_INTERVAL, HOOK_LINE_TIMEOUT)
    }
}

/// Why the agent host could not start.
#[derive(Debug, thiserror::Error)]
pub enum AgentHostError {
    /// The hook socket could not be bound.
    #[error("cannot listen for hooks at {path}: {source}")]
    Listen {
        /// The socket path.
        path: PathBuf,
        /// The cause.
        source: PlatformError,
    },
    /// A thread could not be started.
    #[error("cannot start thread {name}: {source}")]
    Thread {
        /// The thread's name.
        name: String,
        /// The cause.
        source: io::Error,
    },
}

/// Looks up the processes of a terminal's foreground. The host calls it on its own thread only.
pub trait ProcessLookup: Send {
    /// The identity of process `pid` (no environment), or `None` if it is gone.
    fn foreground(&self, pid: u32) -> Option<ForegroundProcess>;
    /// The processes of process group `pgid`, its leader first. Default: the leader alone.
    fn group(&self, pgid: u32) -> Vec<u32> {
        vec![pgid]
    }
    /// Environment variable `name` of process `pid`, if set. Default: none.
    fn env_var(&self, pid: u32, name: &str) -> Option<String> {
        let _ = (pid, name);
        None
    }
}

/// [`ProcessLookup`] from the OS (`/proc`).
#[derive(Debug)]
pub(crate) struct SystemProcesses {
    proc: jetty_platform::ProcFs,
}

impl Default for SystemProcesses {
    fn default() -> Self {
        Self {
            proc: jetty_platform::ProcFs::system(),
        }
    }
}

impl ProcessLookup for SystemProcesses {
    fn foreground(&self, pid: u32) -> Option<ForegroundProcess> {
        self.proc.identity(pid).map(|p| ForegroundProcess {
            pid,
            name: p.name,
            argv: p.argv,
            start_ticks: p.start_ticks,
            exe: p.exe,
            env: Vec::new(),
        })
    }

    fn group(&self, pgid: u32) -> Vec<u32> {
        self.proc.group(pgid)
    }

    fn env_var(&self, pid: u32, name: &str) -> Option<String> {
        self.proc.env_var(pid, name)
    }
}

/// An adapter with the id, name and file roots read once at start, so no later lookup can reach
/// a panicking adapter.
#[derive(Clone)]
pub(crate) struct Registered {
    pub(crate) adapter: Arc<dyn AgentAdapter>,
    pub(crate) id: AdapterId,
    pub(crate) name: String,
    /// The folders its monitors may read and watch (ADR-0019), normalised and absolute; a root that is relative, holds
    /// a NUL or climbs above `/` is dropped. None if reading them panicked.
    pub(crate) roots: Arc<[PathBuf]>,
}

/// `roots` normalised ([`lexical`]) once, so a read or watch compares against them as they are.
/// A root that is relative, holds a NUL or climbs above `/` is dropped, with a warning.
fn normalise_roots(id: &AdapterId, roots: Vec<String>) -> Arc<[PathBuf]> {
    roots
        .into_iter()
        .filter_map(|root| {
            let norm = lexical(&root);
            if norm.is_none() {
                tracing::warn!(
                    adapter = %id,
                    root = %root.escape_debug(),
                    "file root is not a usable absolute folder; ignored"
                );
            }
            norm
        })
        .collect()
}

impl Registered {
    /// Reads `adapter`'s id, name and file roots; `None` (logged) if it panics reading the id or
    /// the name. A panic reading the roots leaves it with none.
    fn read(adapter: Arc<dyn AgentAdapter>) -> Option<Self> {
        let (id, name) = guarded("adapter identity", || {
            (adapter.id(), adapter.display_name())
        })?;
        let roots = guarded("file roots", || adapter.file_roots()).unwrap_or_default();
        let roots = normalise_roots(&id, roots);
        Some(Self {
            adapter,
            id,
            name,
            roots,
        })
    }

    /// Writes the adapter's global integration into its settings file: the path written, or
    /// why not; `None` if the adapter offers no integration now. A panic in the adapter is a
    /// failed write.
    fn write_integration(&self) -> Option<Result<String, settings_write::WriteError>> {
        let panicked = || Some(Err(settings_write::WriteError::AdapterPanicked));
        let Some(integration) = guarded("integration", || self.adapter.integration()) else {
            return panicked();
        };
        let integration = integration?;
        let Some(global) = guarded("global integration", || integration.global_integration())
        else {
            return panicked();
        };
        let global = global?;
        Some(settings_write::apply(Path::new(&global.path), integration).map(|()| global.path))
    }
}

/// What reaches the host thread.
pub(crate) enum HostMsg {
    Cmd(AgentCmd),
    /// A hook line for a terminal: the adapter it names, if any, and the event's JSON.
    Hook {
        terminal: TerminalId,
        adapter: Option<AdapterId>,
        json: Vec<u8>,
    },
    Stop,
}

/// The running agent host. Dropping the last handle stops its thread and its hook socket.
pub struct AgentHost {
    tx: Sender<HostMsg>,
    adapters: Vec<Registered>,
    _hooks: Option<HookListener>,
}

impl AgentHost {
    /// Starts the host thread, and the hook socket at `hook_socket` if given. Foreground
    /// processes are read from the OS.
    ///
    /// # Errors
    /// [`AgentHostError::Listen`] if the hook socket cannot be bound (another server holds it);
    /// [`AgentHostError::Thread`] if a thread cannot start.
    pub fn start(
        adapters: Vec<Arc<dyn AgentAdapter>>,
        consent: Box<dyn ConsentStore>,
        hook_socket: Option<PathBuf>,
        sink: Arc<dyn AgentSink>,
    ) -> Result<Arc<Self>, AgentHostError> {
        Self::start_with(
            adapters,
            consent,
            hook_socket,
            sink,
            Box::new(SystemProcesses::default()),
            AgentHostConfig::default(),
        )
    }

    /// [`start`](Self::start) with the foreground processes from `processes` (the seam tests use
    /// to put a claude in the foreground) and the intervals in `cfg`. An interval under 1 ms is
    /// raised to 1 ms.
    ///
    /// # Errors
    /// As [`start`](Self::start).
    pub fn start_with(
        adapters: Vec<Arc<dyn AgentAdapter>>,
        consent: Box<dyn ConsentStore>,
        hook_socket: Option<PathBuf>,
        sink: Arc<dyn AgentSink>,
        processes: Box<dyn ProcessLookup>,
        cfg: AgentHostConfig,
    ) -> Result<Arc<Self>, AgentHostError> {
        let (tx, rx) = unbounded();
        let hooks = hook_socket
            .map(|p| HookListener::start(&p, tx.clone(), cfg.hook_line_timeout.max(MIN_INTERVAL)))
            .transpose()?;
        let adapters: Vec<Registered> = adapters.into_iter().filter_map(Registered::read).collect();
        let host = HostThread::new(adapters.clone(), consent, Arc::clone(&sink), processes, cfg);
        thread::Builder::new()
            .name(THREAD_NAME.to_owned())
            .spawn(move || run_guarded(host, &rx, &*sink))
            .map_err(|source| AgentHostError::Thread {
                name: THREAD_NAME.to_owned(),
                source,
            })?;
        Ok(Arc::new(Self {
            tx,
            adapters,
            _hooks: hooks,
        }))
    }
}

/// Runs the host; if it ends by a panic anyway, logs it and tells the sink once that agent
/// features stopped. The thread is not restarted: its terminals' state is gone.
fn run_guarded(host: HostThread, rx: &Receiver<HostMsg>, sink: &dyn AgentSink) {
    if catch_unwind(AssertUnwindSafe(|| host.run(rx))).is_err() {
        tracing::error!("agent host thread panicked; agent features are off until a restart");
        // A sink that panics in turn loses the notice, not the process.
        let _ = catch_unwind(AssertUnwindSafe(|| {
            sink.event(AgentEvent::Notice(
                "Agent features stopped because of an internal error and stay off until the server restarts."
                    .to_owned(),
            ));
        }));
    }
}

impl Drop for AgentHost {
    fn drop(&mut self) {
        let _ = self.tx.send(HostMsg::Stop);
    }
}

impl AgentService for AgentHost {
    fn send(&self, cmd: AgentCmd) {
        let _ = self.tx.send(HostMsg::Cmd(cmd));
    }

    fn launch_plan(&self, adapter: &AdapterId, req: &LaunchRequest) -> Option<LaunchPlan> {
        let a = self.adapters.iter().find(|a| a.id == *adapter)?;
        guarded("launch plan", || a.adapter.launch_plan(req)).flatten()
    }

    fn resume_command(&self, adapter: &AdapterId, session: &AgentSessionId) -> Option<Vec<String>> {
        let a = self.adapters.iter().find(|a| a.id == *adapter)?;
        guarded("resume command", || a.adapter.resume_command(session)).flatten()
    }
}

/// The state the host thread owns.
struct HostThread {
    /// In registration order: detection asks them in turn and the first to claim wins.
    adapters: Vec<Registered>,
    sink: Arc<dyn AgentSink>,
    processes: Box<dyn ProcessLookup>,
    consent: Consent,
    terminals: HashMap<TerminalId, Terminal>,
    cfg: AgentHostConfig,
}

impl HostThread {
    fn new(
        adapters: Vec<Registered>,
        consent: Box<dyn ConsentStore>,
        sink: Arc<dyn AgentSink>,
        processes: Box<dyn ProcessLookup>,
        cfg: AgentHostConfig,
    ) -> Self {
        Self {
            adapters,
            sink,
            processes,
            consent: Consent::new(consent),
            terminals: HashMap::new(),
            cfg,
        }
    }

    fn run(mut self, rx: &Receiver<HostMsg>) {
        let (poll, wake, idle) = (
            tick(self.cfg.poll_interval.max(MIN_INTERVAL)),
            tick(self.cfg.tick_interval.max(MIN_INTERVAL)),
            never(),
        );
        loop {
            // Polls run for monitors and for programs in their recheck window, ticks for monitors
            // and for unrecognised programs (an `exec` is looked for on ticks). With none of them
            // the thread sleeps until a command.
            let monitors = self.terminals.values().any(|t| t.agent.is_some());
            let rechecking = self
                .terminals
                .values()
                .any(|t| t.unrecognised_program() && t.recheck_poll.is_some());
            let watching = self.terminals.values().any(Terminal::unrecognised_program);
            let poll = if monitors || rechecking { &poll } else { &idle };
            let wake = if monitors || watching { &wake } else { &idle };
            select! {
                recv(rx) -> msg => match msg {
                    Ok(HostMsg::Cmd(cmd)) => self.on_cmd(cmd),
                    Ok(HostMsg::Hook { terminal, adapter, json }) => {
                        self.on_hook(terminal, adapter.as_ref(), json);
                    }
                    Ok(HostMsg::Stop) | Err(_) => break,
                },
                recv(poll) -> _ => {
                    self.recheck_foregrounds();
                    self.poll_watches();
                }
                recv(wake) -> _ => self.tick(),
            }
        }
    }

    fn on_cmd(&mut self, cmd: AgentCmd) {
        match cmd {
            AgentCmd::TerminalStarted {
                terminal,
                cwd,
                profile_adapter,
            } => {
                self.terminals.insert(
                    terminal,
                    Terminal {
                        cwd,
                        profile_adapter,
                        ..Terminal::default()
                    },
                );
                self.detect(terminal, false);
            }
            AgentCmd::Foreground {
                terminal,
                pid,
                shell,
            } => {
                let Some(t) = self.terminals.get_mut(&terminal) else {
                    return;
                };
                t.foreground_pid = pid;
                t.foreground_shell = shell;
                t.recheck_poll = Some(0);
                if shell {
                    // The agent the hooks came from has left.
                    t.hook_seen = false;
                }
                self.resolve_foreground(terminal);
                self.detect(terminal, true);
            }
            AgentCmd::StatusApp { terminal, app } => {
                if let Some(t) = self.terminals.get_mut(&terminal) {
                    t.status_app = (!app.is_empty()).then_some(app);
                    self.detect(terminal, false);
                }
            }
            AgentCmd::TerminalEnded { terminal } => {
                self.terminals.remove(&terminal);
            }
            AgentCmd::Consent { adapter, choice } => self.on_consent(&adapter, choice),
        }
    }

    /// Re-runs detection for `terminal`: starts, replaces or ends its monitor, or tells the
    /// running one about a new foreground process.
    fn detect(&mut self, terminal: TerminalId, foreground_changed: bool) {
        let Some(t) = self.terminals.get(&terminal) else {
            return;
        };
        let cx = DetectContext {
            profile_adapter: t.profile_adapter.clone(),
            foreground: t.foreground.clone(),
            status_app: t.status_app.clone(),
            identity_files: t.identity_files.clone(),
            hook_seen: t.hook_seen,
        };
        let found = self.adapters.iter().enumerate().find_map(|(i, a)| {
            let d = guarded("detect", || a.adapter.detect(&cx)).unwrap_or(Detection::No);
            (d != Detection::No).then_some((i, d))
        });
        let current = t.agent.as_ref().map(|a| (a.adapter, a.detection));
        match (current, found) {
            (Some(cur), Some(new)) if cur == new => {
                if foreground_changed {
                    self.feed(terminal, AgentInput::Foreground(cx.foreground));
                }
            }
            // The same adapter now claims the terminal by status app alone, as when its process
            // exits to a shell: the monitor and its activity stay. A status record never earns
            // read rights, so the reverse change (to a trusted kind) restarts below.
            (Some((cur_adapter, _)), Some((adapter, Detection::ByStatusApp)))
                if cur_adapter == adapter =>
            {
                if foreground_changed {
                    self.feed(terminal, AgentInput::Foreground(cx.foreground));
                }
            }
            (cur, Some((adapter, detection))) => {
                self.start_monitor(terminal, adapter, detection, cur.is_some());
            }
            (Some(_), None) => {
                if let Some(t) = self.terminals.get_mut(&terminal) {
                    t.agent = None;
                }
                self.sink.event(AgentEvent::Ended { terminal });
            }
            (None, None) => {}
        }
    }

    fn start_monitor(
        &mut self,
        terminal: TerminalId,
        adapter: usize,
        detection: Detection,
        replacing: bool,
    ) {
        let Some(t) = self.terminals.get_mut(&terminal) else {
            return;
        };
        let a = self.adapters[adapter].clone();
        t.agent = None;
        if replacing {
            // The new monitor reads its sources again from the start.
            self.sink.event(AgentEvent::ActivityReset { terminal });
        }
        let cx = MonitorContext {
            terminal,
            cwd: t.cwd.clone(),
            detection,
            foreground: t.foreground.clone(),
        };
        let Some((monitor, first)) = guarded("monitor", || a.adapter.monitor(cx)) else {
            return;
        };
        t.agent = Some(Agent {
            adapter,
            detection,
            monitor,
            roots: Arc::clone(&a.roots),
            watches: Vec::new(),
        });
        self.sink.event(AgentEvent::Detected {
            terminal,
            adapter: a.id.clone(),
            name: a.name.clone(),
        });
        drive(&*self.sink, terminal, t, VecDeque::new(), first);
        if detection == Detection::ByProcess
            && let Some(ask) = self.consent.offer(terminal, &a)
        {
            self.sink.event(ask);
        }
    }

    /// The user's answer to the consent question about `id`. `Add` is honoured only as the
    /// answer to a question asked in this run and not yet answered; "Not now" and "Never" only
    /// ever ask less, so they count either way.
    fn on_consent(&mut self, id: &AdapterId, choice: ConsentChoiceCore) {
        if !self.consent.answer(id) && choice == ConsentChoiceCore::Add {
            tracing::warn!(adapter = %id, "Add with no consent question pending ignored");
            return;
        }
        match choice {
            ConsentChoiceCore::NotNow => self.consent.not_now(id),
            ConsentChoiceCore::Never => self.consent.remember(id, ConsentState::Never),
            ConsentChoiceCore::Add => {
                let Some(adapter) = self.adapters.iter().find(|a| a.id == *id).cloned() else {
                    tracing::warn!(adapter = %id, "consent for an unknown adapter ignored");
                    return;
                };
                let Some(result) = adapter.write_integration() else {
                    tracing::warn!(adapter = %id, "consent for an adapter with no integration");
                    return;
                };
                match result {
                    Ok(path) => {
                        tracing::info!(adapter = %id, %path, "agent integration added");
                        self.consent.added(id);
                    }
                    Err(e) => {
                        tracing::warn!(adapter = %id, error = %e, "agent integration not added");
                        self.consent.add_failed(id);
                        self.sink.event(AgentEvent::Notice(format!(
                            "Could not add the {} integration: {e}",
                            adapter.name
                        )));
                    }
                }
            }
        }
    }

    /// A hook event for `terminal`. The first since its shell had the foreground lets the
    /// adapters look again: the foreground is sampled again unless an agent process is already
    /// recognised (the agent may be recognisable by now), and failing that an adapter may claim
    /// the terminal by the hook alone ([`Detection::ByHook`]). The event then reaches the
    /// terminal's monitor only if the line names that monitor's adapter, or names none (a hook
    /// client from a build before lines named their adapter).
    fn on_hook(&mut self, terminal: TerminalId, adapter: Option<&AdapterId>, json: Vec<u8>) {
        let Some(t) = self.terminals.get_mut(&terminal) else {
            return;
        };
        if !t.hook_seen {
            t.hook_seen = true;
            if !t.matched {
                self.resolve_foreground(terminal);
            }
            self.detect(terminal, true);
        }
        if let Some(id) = adapter {
            let ours = self
                .terminals
                .get(&terminal)
                .and_then(|t| t.agent.as_ref())
                .is_some_and(|a| self.adapters[a.adapter].id == *id);
            if !ours {
                tracing::debug!(adapter = %id, "hook for another adapter's terminal dropped");
                return;
            }
        }
        self.feed(terminal, AgentInput::Hook { json });
    }

    /// Hands `input` to `terminal`'s monitor, if it has one.
    fn feed(&mut self, terminal: TerminalId, input: AgentInput) {
        if let Some(t) = self.terminals.get_mut(&terminal) {
            drive(
                &*self.sink,
                terminal,
                t,
                VecDeque::from([input]),
                Vec::new(),
            );
        }
    }

    fn poll_watches(&mut self) {
        for (&terminal, t) in &mut self.terminals {
            let Some(agent) = t.agent.as_mut() else {
                continue;
            };
            let inputs: VecDeque<AgentInput> =
                agent.watches.iter_mut().flat_map(Watch::poll).collect();
            if !inputs.is_empty() {
                drive(&*self.sink, terminal, t, inputs, Vec::new());
            }
        }
    }

    fn tick(&mut self) {
        self.watch_execs();
        for (&terminal, t) in &mut self.terminals {
            if t.agent.is_some() {
                drive(
                    &*self.sink,
                    terminal,
                    t,
                    VecDeque::from([AgentInput::Tick]),
                    Vec::new(),
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_defaults_are_the_documented_intervals() {
        let cfg = AgentHostConfig::default();
        assert_eq!(cfg.poll_interval, Duration::from_millis(250));
        assert_eq!(cfg.tick_interval, Duration::from_secs(2));
        assert_eq!(cfg.hook_line_timeout, Duration::from_secs(2));
    }

    #[test]
    fn roots_are_normalised_once_and_a_relative_one_is_dropped() {
        let id = AdapterId::generic();
        let roots = normalise_roots(&id, vec!["/c/x/../projects/".into(), "projects".into()]);
        assert_eq!(&*roots, [PathBuf::from("/c/projects")]);
    }
}
