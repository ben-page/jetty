//! Jetty server orchestration: wires the model (`jetty-core`), terminals
//! (`jetty-pty`, `jetty-term`), the wire protocol and the platform socket
//! into a running server.
//!
//! Threads (ADR "server threading: no async runtime"):
//! - **accept**: accepts connections; one short-lived **handshake** thread
//!   per connection (peer check, 2 s `Hello` timeout). The router stops it
//!   as soon as it decides to exit, before it closes any window.
//! - per client, a **reader** (decode, validate, forward) and a **session**
//!   thread (feedback-paced pushes, the client's queries of terminal text,
//!   and every socket write for that client).
//! - one **router** thread that owns the [`jetty_core::Model`] and the
//!   terminal handles.
//!
//! This crate holds no OS-specific code (that is `jetty-platform`) and does no
//! construction of concrete adapters: [`ServerConfig`] receives them from the
//! composition root (`apps/server`).
//!
//! It does not depend on `jetty-config` and never reads `config.toml`:
//! `apps/server` loads and watches the file and maps the server's settings into
//! [`ServerConfig`] at start and [`LiveSettings`] on each reload. Profiles are
//! resolved by the client and arrive as launch specs.
#![forbid(unsafe_code)]

mod client;
mod copy;
mod damage;
mod error;
mod helper;
mod join;
mod latency;
mod layout_saver;
mod listener;
mod output_activity;
mod overview_view;
mod persist;
mod query;
mod router;
mod session;
mod view;

use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, unbounded};
use jetty_agents::AgentService;
use jetty_core::{
    ContextKey, ContextService, ContextSink, ContextSpawner, LayoutStore, SavedLayout,
    SessionStore, StatusThresholds, StoreError, TerminalId,
};
use jetty_platform::{Listener, shutdown_listener};
use jetty_pty::{IntegrationDir, TerminalSpawner};

pub use client::QueueBudget;
pub use copy::MAX_SELECTION_BYTES;
pub use error::ServerError;
pub use helper::{HelperEnd, HelperExit, HelperLauncher};
pub use listener::HANDSHAKE_TIMEOUT;
pub use persist::STORE_WAIT;
pub use router::{AgentEvents, NoAgents};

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
    pub store: Box<dyn SessionStore>,
    /// Where the workspace layouts are saved, and restored from at start (ADR-0032).
    pub layouts: Box<dyn LayoutStore>,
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
    /// This machine's host name ([`jetty_platform::host_name`] in
    /// production): a folder a shell reports (OSC 7) from any other host,
    /// such as a shell over ssh, is not taken as the terminal's folder.
    /// `None` takes only an empty host and `localhost`.
    pub host_name: Option<String>,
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
    /// Settings that change while the server runs. The router applies the newest pending value;
    /// `crossbeam_channel::never()` for none.
    pub live: Receiver<LiveSettings>,
    /// What `LiveSettings::helper_wanted` is at start, so a reload that leaves it on is not a change.
    pub helper_wanted: bool,
}

/// What the server applies while it runs when `config.toml` changes.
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
    /// `[notifications] enabled || [tray] enabled`.
    pub helper_wanted: bool,
}

/// How long the exit path waits for what the server does not control.
/// [`ExitWaits::default`] in production.
#[derive(Clone, Copy, Debug)]
pub struct ExitWaits {
    /// The store's last save of Recently closed ([`STORE_WAIT`]). Then the
    /// server returns anyway and logs at `error` that Recently closed may be
    /// stale.
    pub store: Duration,
    /// How long a server that no client has reached waits for one
    /// ([`NO_CLIENT_EXIT`]). Then, holding no terminals, it exits as when
    /// its last client and terminal are gone.
    pub no_client: Duration,
    /// How long a connection has for its whole handshake
    /// ([`HANDSHAKE_TIMEOUT`]). After the exit decision, the server waits
    /// at most this long for windows welcomed before it, to close them.
    pub handshake: Duration,
}

/// How long a server that no client has reached (a window, the tray helper,
/// an empty window, or a refused attach) waits for one before it exits: its
/// launch gave up or died.
pub const NO_CLIENT_EXIT: Duration = Duration::from_secs(30);

impl Default for ExitWaits {
    fn default() -> Self {
        Self {
            store: STORE_WAIT,
            no_client: NO_CLIENT_EXIT,
            handshake: HANDSHAKE_TIMEOUT,
        }
    }
}

/// A [`LayoutStore`] that keeps nothing: no layouts are saved or restored. For tests and tools that do not need
/// them.
pub struct NoLayouts;

impl LayoutStore for NoLayouts {
    fn load(&self) -> Result<SavedLayout, StoreError> {
        Ok(SavedLayout::default())
    }

    fn save(&self, _layout: &SavedLayout) -> Result<(), StoreError> {
        Ok(())
    }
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
/// live terminals and no clients, after at least one client attached), or
/// until no client has reached it within [`NO_CLIENT_EXIT`] (its launch gave
/// up or died) while it holds no terminals.
///
/// Once the router decides to exit, and before it closes any window, no
/// window is welcomed any more, the accept loop is stopped and the listener
/// is dropped (removing its socket file), so a new server can start on the
/// same path while this one finishes. If the accept loop cannot be stopped,
/// its thread is left running and the listener is kept open, its file left
/// for the next `listen_at` to replace. Then every window is closed, the
/// last save of Recently closed is waited for (at most [`STORE_WAIT`]) and
/// remaining terminals are told to end. Every wait on the way is bounded.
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
/// on `SIGTERM`) ends everything for a restart: the terminals' folders are
/// noted, the workspace layouts are saved for the next server to restore
/// (ADR-0032), every terminal ends without a Recently closed record, every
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
    run_with(listener, cfg, shutdown, ExitWaits::default())
}

/// Like [`run_with_shutdown`], with the exit path's waits given (a test
/// holds a server in its exit with a long store wait).
///
/// # Errors
/// As [`run`].
pub fn run_with(
    listener: Listener,
    cfg: ServerConfig,
    shutdown: Receiver<()>,
    waits: ExitWaits,
) -> Result<(), ServerError> {
    run_inner(listener, cfg, shutdown, waits, shutdown_listener)
}

/// [`run_with`], with the call that stops the accept loop given: a test
/// injects its failure.
fn run_inner(
    listener: Listener,
    cfg: ServerConfig,
    shutdown: Receiver<()>,
    waits: ExitWaits,
    stop_accepting: listener::ShutdownListener,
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
        Arc::clone(&latency),
        waits,
    )?;
    // The router stops it once it decides to exit; dropped with the router
    // if that thread never starts.
    let listening = listener::Listening::start(
        listener,
        tx,
        epoch,
        queue_budget,
        latency,
        stop_accepting,
        waits.handshake,
    )
    .map_err(|source| ServerError::Thread {
        what: "accept",
        source,
    })?;
    thread::Builder::new()
        .name("jetty-router".into())
        .spawn(move || state.run(listening))
        .map_err(|source| ServerError::Thread {
            what: "router",
            source,
        })
        .and_then(|h| match h.join() {
            Ok(RouterEnd::Clean) => Ok(()),
            // Ended after a panic no terminal could be blamed for, or a
            // panic escaped the router's own containment.
            Ok(RouterEnd::Panicked) | Err(_) => Err(ServerError::RouterPanicked),
        })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used)]

    use super::*;
    use crate::router::test_support::LIVENESS;

    fn refuse_shutdown(_listener: &Listener) -> std::io::Result<()> {
        Err(std::io::Error::other(
            "injected: the listener cannot be shut down",
        ))
    }

    /// The accept loop cannot be woken: the server still returns, without
    /// joining the accept thread (still blocked in `accept`).
    #[test]
    fn the_server_returns_when_the_listener_cannot_be_stopped() {
        let dir = tempfile::tempdir().expect("dir");
        let listener = jetty_platform::listen_at(&dir.path().join("s.sock")).expect("listen");
        let (shutdown_tx, shutdown) = crossbeam_channel::bounded(1);
        let (done_tx, done) = crossbeam_channel::bounded(1);
        thread::spawn(move || {
            let cfg = router::test_support::config();
            let r = run_inner(
                listener,
                cfg,
                shutdown,
                ExitWaits::default(),
                refuse_shutdown,
            );
            let _ = done_tx.send(r);
        });
        shutdown_tx.send(()).expect("signal shutdown");
        let r = done
            .recv_timeout(LIVENESS)
            .expect("the server returned although its listener could not be stopped");
        assert!(r.is_ok(), "{r:?}");
    }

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
