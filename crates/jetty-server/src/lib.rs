//! Jetty server orchestration: wires the model (`jetty-core`), terminals
//! (`jetty-pty`, `jetty-term`), the wire protocol and the platform socket
//! into a running server.
//!
//! Threads (ADR "server threading: no async runtime"):
//! - **accept**: accepts connections; one short-lived **handshake** thread
//!   per connection (peer check, 2 s `Hello` timeout).
//! - per client, a **reader** (decode, validate, forward) and a **session**
//!   thread (feedback-paced pushes, the client's queries of terminal text,
//!   and every socket write for that client).
//! - one **router** thread that owns the [`jetty_core::Model`] and the
//!   terminal handles.
//!
//! This crate holds no OS-specific code (that is `jetty-platform`) and does no
//! construction of concrete adapters: [`ServerConfig`] receives them from the
//! composition root (`apps/server`).
#![forbid(unsafe_code)]

mod client;
mod copy;
mod damage;
mod error;
mod helper;
mod latency;
mod listener;
mod output_activity;
mod overview_view;
mod persist;
mod query;
mod router;
mod session;
mod view;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, unbounded};
use jetty_agents::AgentService;
use jetty_core::{
    ContextKey, ContextService, ContextSink, ContextSpawner, SessionStore, StatusThresholds,
    TerminalId,
};
use jetty_platform::{Listener, shutdown_listener};
use jetty_pty::{IntegrationDir, TerminalSpawner};

pub use client::QueueBudget;
pub use copy::MAX_SELECTION_BYTES;
pub use error::ServerError;
pub use helper::{HelperEnd, HelperExit, HelperLauncher};
pub use router::{AgentEvents, NoAgents};

use crate::damage::DamageMap;
use crate::latency::KeyStamps;
use crate::router::{Router, RouterEnd};

/// What the server needs from its composition root.
#[allow(clippy::struct_excessive_bools)] // independent switches, as the settings file has them
pub struct ServerConfig {
    /// Program and arguments started in every new terminal (see
    /// [`shell_choice`]).
    pub shell: Vec<String>,
    /// Tried in order when `shell` cannot be started; the first that starts
    /// replaces `shell` until the next reload of the settings, and every client is
    /// told (a `Notice` naming the `shell` setting).
    pub fallback_shells: Vec<Vec<String>>,
    /// Scrollback lines kept per terminal.
    pub scrollback: usize,
    /// Whether new terminals speak the kitty keyboard protocol
    /// (`[keyboard] kitty_protocol`).
    pub kitty_keyboard: bool,
    /// Where Recently closed is persisted.
    pub store: Box<dyn SessionStore + Send>,
    /// Starts terminals.
    pub spawner: Arc<dyn TerminalSpawner>,
    /// What one client may have queued before it is dropped
    /// (`QueueBudget::default()` in production).
    pub queue_budget: QueueBudget,
    /// The installed shell integration scripts; `None` when they could not
    /// be installed (shells then start without them).
    pub integration_dir: Option<IntegrationDir>,
    /// Whether shells get integration when a launch does not say: an
    /// `Attach` without a launch, a plain new tab or split, the scratch
    /// terminal, a reopened session.
    pub shell_integration: bool,
    /// How long a re-run waits for the reopened shell's first prompt before
    /// it is dropped with a notice.
    pub rerun_prompt_timeout: Duration,
    /// Longest selection (bytes) answered in full; a longer one is answered
    /// empty with a notice. Production: [`MAX_SELECTION_BYTES`]. Tests set a
    /// small one, since filling a real 63 MiB takes gigabytes of cells.
    pub selection_limit: usize,
    /// Resolves terminals' contexts; [`NoContext`] for none.
    pub context: Box<dyn ContextSpawner>,
    /// The time limits of every terminal's status (`[status]` in
    /// `config.toml`; a reload (`live`) replaces them).
    pub status: StatusThresholds,
    /// The agent host ([`NoAgents`] for none).
    pub agents: Arc<dyn AgentService>,
    /// The sink the agent host was given; bound to the router when the
    /// server starts.
    pub agent_events: AgentEvents,
    /// The agent hook socket's path, given to every terminal as
    /// `JETTY_HOOK_SOCKET`; `None` when there is none (the variable is then
    /// set empty, so one inherited from the server's environment never
    /// leaks through).
    pub hook_socket: Option<String>,
    /// Starts the tray helper once the first window with a workspace
    /// attaches, and again when it leaves unannounced (bounded) or when a
    /// reload of `config.toml` turns it back on after a goodbye; `None` for
    /// no helper.
    pub helper: Option<Arc<dyn HelperLauncher>>,
    /// Log the latency split trace's server half: for each key, the update that answered it, at `info` on
    /// target `jetty_latency` (`JETTY_LATENCY_TRACE=1`; see `crate::latency`). Off, nothing is recorded.
    pub latency_trace: bool,
    /// Settings that change while the server runs (D9). The router applies the newest pending value;
    /// `crossbeam_channel::never()` for none.
    pub live: Receiver<LiveSettings>,
    /// What `LiveSettings::helper_wanted` is at start, so a reload that leaves it on is not a change.
    pub helper_wanted: bool,
}

/// What the server applies while it runs when `config.toml` changes (D9).
///
/// `status` reaches every terminal at once; the rest applies to terminals started after the change.
#[derive(Clone, Debug)]
pub struct LiveSettings {
    /// Program and arguments started in new terminals (see [`shell_choice`]).
    pub shell: Vec<String>,
    /// Tried in order when `shell` cannot be started.
    pub fallback_shells: Vec<Vec<String>>,
    /// Scrollback lines kept per new terminal.
    pub scrollback: usize,
    /// Whether new terminals speak the kitty keyboard protocol.
    pub kitty_keyboard: bool,
    /// Whether new shells get integration when a launch does not say.
    pub shell_integration: bool,
    /// The time limits of every terminal's status.
    pub status: StatusThresholds,
    /// `[notifications] enabled || [tray] enabled` (Task 7).
    pub helper_wanted: bool,
}

/// A [`ContextSpawner`] whose service resolves nothing: terminals never get
/// a context. For tests and tools that do not need one.
pub struct NoContext;

impl ContextSpawner for NoContext {
    fn start(self: Box<Self>, _sink: Arc<dyn ContextSink>) -> Box<dyn ContextService> {
        Box::new(NoContextService)
    }
}

/// The service [`NoContext`] starts: every request is ignored.
struct NoContextService;

impl ContextService for NoContextService {
    fn locate(&self, _key: ContextKey, _cwd: String) {}

    fn refresh(&self, _terminal: TerminalId) {}

    fn forget(&self, _terminal: TerminalId) {}
}

/// The shell to start and its fallbacks: the `shell` setting if set (and not
/// empty), then the user's login shell from the user database (`login_shell`),
/// then `$SHELL` (`env_shell`), then `/bin/sh`, without repeats. The login
/// shell comes before `$SHELL` because the server outlives whoever started it:
/// `$SHELL` is the launcher's environment, not the user's choice.
/// Returns `(shell, fallback_shells)` for [`ServerConfig`].
#[must_use]
pub fn shell_choice(
    configured: Option<Vec<String>>,
    login_shell: Option<String>,
    env_shell: Option<String>,
) -> (Vec<String>, Vec<Vec<String>>) {
    let mut all: Vec<Vec<String>> = Vec::new();
    let candidates = [
        configured.filter(|s| !s.is_empty()),
        login_shell.filter(|s| !s.is_empty()).map(|s| vec![s]),
        env_shell.filter(|s| !s.is_empty()).map(|s| vec![s]),
        Some(vec!["/bin/sh".to_owned()]),
    ];
    for c in candidates.into_iter().flatten() {
        if !all.contains(&c) {
            all.push(c);
        }
    }
    let mut all = all.into_iter();
    let shell = all.next().unwrap_or_else(|| vec!["/bin/sh".to_owned()]);
    (shell, all.collect())
}

/// Serves clients on `listener` until the model says the server may exit (no
/// live terminals and no clients, after at least one client attached). On
/// return the accept loop has stopped and the listener is dropped (removing
/// its socket file); remaining terminals have been told to end.
///
/// # Errors
/// [`ServerError::Thread`] if the accept or router thread cannot start;
/// [`ServerError::RouterPanicked`] if the router panics with no terminal to
/// blame (a panic blamed on a terminal ends only that terminal); everything
/// is ended first, as on `shutdown`.
pub fn run(listener: Listener, cfg: ServerConfig) -> Result<(), ServerError> {
    run_with_shutdown(listener, cfg, crossbeam_channel::never())
}

/// Like [`run`], and a message on `shutdown` (the composition root sends one
/// on `SIGTERM`) ends everything as Quit and End Everything does: the
/// terminals' folders are noted, their sessions go to Recently closed, every
/// window is told `WindowClosed`, and the server returns. A disconnected
/// `shutdown` is ignored.
///
/// # Errors
/// As [`run`].
pub fn run_with_shutdown(
    listener: Listener,
    cfg: ServerConfig,
    shutdown: Receiver<()>,
) -> Result<(), ServerError> {
    let epoch = Instant::now();
    let queue_budget = cfg.queue_budget;
    let latency = Arc::new(KeyStamps::new(cfg.latency_trace));
    let (tx, rx) = unbounded();
    cfg.agent_events.bind(tx.clone());
    // Built before the accept thread so a failed writer spawn leaks nothing.
    let state = Router::new(
        cfg,
        epoch,
        rx,
        tx.clone(),
        shutdown,
        Arc::new(DamageMap::default()),
        Arc::clone(&latency),
    )?;
    let listener = Arc::new(listener);
    let stop = Arc::new(AtomicBool::new(false));
    let accept_thread = thread::Builder::new()
        .name("jetty-accept".into())
        .spawn({
            let listener = Arc::clone(&listener);
            let stop = Arc::clone(&stop);
            move || listener::accept_loop(&listener, &tx, &stop, epoch, queue_budget, &latency)
        })
        .map_err(|source| ServerError::Thread {
            what: "accept",
            source,
        })?;
    let outcome = thread::Builder::new()
        .name("jetty-router".into())
        .spawn(move || state.run())
        .map_err(|source| ServerError::Thread {
            what: "router",
            source,
        })
        .and_then(|h| match h.join() {
            Ok(RouterEnd::Clean) => Ok(()),
            // Ended after a panic no terminal could be blamed for, or a
            // panic escaped the router's own containment.
            Ok(RouterEnd::Panicked) | Err(_) => Err(ServerError::RouterPanicked),
        });

    stop.store(true, Ordering::Release);
    if let Err(e) = shutdown_listener(&listener) {
        tracing::warn!(error = %e, "could not stop the accept loop");
    }
    if accept_thread.join().is_err() {
        tracing::error!("the accept thread panicked");
    }
    outcome
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(s: &[&str]) -> Vec<String> {
        s.iter().map(|x| (*x).to_owned()).collect()
    }

    #[test]
    fn shell_choice_prefers_setting_then_login_shell_then_env_then_sh() {
        let fish = Some("/bin/fish".to_owned());
        let bash = Some("/bin/bash".to_owned());

        let (shell, rest) = shell_choice(Some(v(&["nu"])), fish.clone(), bash.clone());
        assert_eq!(shell, v(&["nu"]));
        assert_eq!(
            rest,
            vec![v(&["/bin/fish"]), v(&["/bin/bash"]), v(&["/bin/sh"])]
        );

        // The login shell wins over $SHELL: the server outlives whoever started
        // it, so $SHELL is the launcher's environment, not the user's choice.
        let (shell, rest) = shell_choice(None, fish.clone(), bash.clone());
        assert_eq!(shell, v(&["/bin/fish"]));
        assert_eq!(rest, vec![v(&["/bin/bash"]), v(&["/bin/sh"])]);

        // No passwd entry (or an empty one): $SHELL, then /bin/sh.
        let (shell, rest) = shell_choice(None, None, bash.clone());
        assert_eq!(shell, v(&["/bin/bash"]));
        assert_eq!(rest, vec![v(&["/bin/sh"])]);
        let (shell, _) = shell_choice(None, Some(String::new()), bash);
        assert_eq!(shell, v(&["/bin/bash"]));

        let (shell, rest) = shell_choice(Some(Vec::new()), None, Some(String::new()));
        assert_eq!(shell, v(&["/bin/sh"]));
        assert_eq!(rest, Vec::<Vec<String>>::new());

        // No repeats.
        let (shell, rest) = shell_choice(None, fish.clone(), fish);
        assert_eq!(shell, v(&["/bin/fish"]));
        assert_eq!(rest, vec![v(&["/bin/sh"])]);
    }
}

#[cfg(test)]
mod wire_cap_pins {
    /// The wire's notification caps equal the core's, so a notification the
    /// parser accepts is never rejected by `validate_server_msg`.
    #[test]
    fn notification_caps_match_core() {
        assert_eq!(
            jetty_protocol::MAX_NOTIFY_TITLE,
            jetty_core::MAX_NOTIFY_TITLE
        );
        assert_eq!(jetty_protocol::MAX_NOTIFY_BODY, jetty_core::MAX_NOTIFY_BODY);
    }

    /// The session store's profile-name cap equals the wire's, so a profile
    /// name the store keeps never fails a client's `ClosedSessions`
    /// validation (`SessionView.profile` is checked against `MAX_TITLE`).
    #[test]
    fn profile_name_cap_matches_wire() {
        assert_eq!(jetty_persist::MAX_PROFILE_NAME, jetty_protocol::MAX_TITLE);
    }
}
