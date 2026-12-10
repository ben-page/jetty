//! The Jetty server's services, composed in one place: the git context host,
//! the agent host with its adapters, consent store and hook socket, and the
//! shell integration folder.
//!
//! `jetty-server` (`src/main.rs`) runs them, and so does
//! `jetty-drainbench --services`, so a benchmark times the composition that
//! ships. What differs between the two is a [`Composition`] field: the
//! runtime and state folders, Claude Code's config (its folder from
//! `ClaudeConfig::from_env`, and the hook command: the bench passes none, so
//! no `settings.json` change is ever offered or made), and [`OnFailure`].
//!
//! Prints nothing; failures the server survives are logged through `tracing`.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::Context;
use jetty_agents::{
    AgentHost, AgentHostError, AgentService, ClaudeCodeAdapter, ClaudeConfig, GenericAdapter,
};
use jetty_context::{GitProvider, HostConfig, HostSpawner};
use jetty_core::{AgentAdapter, ContextSpawner};
use jetty_persist::JsonConsentStore;
use jetty_pty::{IntegrationDir, install_shell_integration};
use jetty_server::{AgentEvents, NoAgents};

/// The hook socket's file name in the runtime folder.
pub const HOOK_SOCKET: &str = "hooks.sock";
/// The shell integration folder's name in the runtime folder.
pub const SHELL_INTEGRATION: &str = "shell-integration";

/// What [`compose`] does when a service cannot start.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OnFailure {
    /// `jetty-server`: log it and run without that service (no shell
    /// integration, no hook socket, or no agent host at all).
    RunWithout,
    /// `jetty-drainbench`: fail, since a bench that quietly ran a different
    /// server would report numbers for something else.
    Fail,
}

/// What differs between the callers of [`compose`].
#[derive(Clone, Debug)]
pub struct Composition {
    /// The runtime folder: the hook socket and the shell integration folder go here.
    pub runtime: PathBuf,
    /// The state folder: the consent store goes here.
    pub state: PathBuf,
    /// Claude Code's config folder and hook command ([`hook_command`]);
    /// `None` for no Claude Code adapter. An empty hook command leaves the
    /// Claude Code adapter without a global integration, so the agent host
    /// never offers or writes a `settings.json` change.
    pub claude: Option<ClaudeConfig>,
    /// What happens when a service cannot start.
    pub on_failure: OnFailure,
}

impl Composition {
    /// `jetty-drainbench --services`'s composition: the runtime and state
    /// folders given (the run's temporary ones), Claude Code's real config
    /// folder from the environment (`ClaudeConfig::from_env`), no hook
    /// command (so the agent host never offers or writes a `settings.json`
    /// change) and [`OnFailure::Fail`].
    #[must_use]
    pub fn bench(runtime: &Path, state: &Path) -> Self {
        Self::bench_with(runtime, state, ClaudeConfig::from_env(Vec::new()))
    }

    /// [`bench`](Self::bench) with Claude Code's config `claude`, whose hook
    /// command it drops, whatever it is.
    fn bench_with(runtime: &Path, state: &Path, claude: Option<ClaudeConfig>) -> Self {
        Self {
            runtime: runtime.to_path_buf(),
            state: state.to_path_buf(),
            claude: claude.map(|c| ClaudeConfig {
                hook_command: Vec::new(),
                ..c
            }),
            on_failure: OnFailure::Fail,
        }
    }
}

/// The composed services, for the matching `jetty_server::ServerConfig` fields.
pub struct Services {
    /// Resolves terminals' contexts: the git provider.
    pub context: Box<dyn ContextSpawner>,
    /// The agent host, or [`NoAgents`] when it did not start.
    pub agents: Arc<dyn AgentService>,
    /// The agent host's sink, bound to the router when the server starts.
    pub agent_events: AgentEvents,
    /// The hook socket's path for the terminals' environment.
    pub hook_socket: Option<String>,
    /// The installed shell integration scripts.
    pub integration_dir: Option<IntegrationDir>,
}

/// Builds the server's services as `c` says: the shell integration folder in
/// `c.runtime`, the agent host (Claude Code and generic adapters, the consent
/// store in `c.state`, the hook socket in `c.runtime`) and the git context
/// host.
///
/// # Errors
/// Under [`OnFailure::Fail`], when the shell integration cannot be installed,
/// the hook socket cannot be bound, or the agent host cannot start. Under
/// [`OnFailure::RunWithout`] it does not fail.
pub fn compose(c: &Composition) -> anyhow::Result<Services> {
    let integration_dir = match install_shell_integration(&c.runtime.join(SHELL_INTEGRATION)) {
        Ok(dir) => Some(dir),
        Err(e) if c.on_failure == OnFailure::Fail => {
            return Err(e).context("install shell integration");
        }
        Err(e) => {
            tracing::warn!(error = %e, "could not install shell integration; shells start without it");
            None
        }
    };
    let agent_events = AgentEvents::default();
    let (agents, hook_socket) = start_agents(c, &agent_events)?;
    Ok(Services {
        context: Box::new(HostSpawner::new(
            vec![Box::new(GitProvider::new())],
            HostConfig::default(),
        )),
        agents,
        agent_events,
        hook_socket,
        integration_dir,
    })
}

/// Every adapter the server registers: Claude Code when its config folder is
/// known (`claude`), then the generic adapter. The agent host and the hook
/// client both take this list, so a hook names only an adapter the host runs.
#[must_use]
pub fn registered_adapters(claude: Option<ClaudeConfig>) -> Vec<Arc<dyn AgentAdapter>> {
    let mut adapters: Vec<Arc<dyn AgentAdapter>> = Vec::new();
    if let Some(config) = claude {
        adapters.push(Arc::new(ClaudeCodeAdapter::new(config)));
    }
    adapters.push(Arc::new(GenericAdapter::new()));
    adapters
}

/// Starts the agent host with the [`registered_adapters`] for `c.claude`,
/// the consent store in `c.state`, the hook socket in `c.runtime`, and
/// `events` as its sink. Returns the service and the hook socket's path for
/// the terminals' environment; with no host (under [`OnFailure::RunWithout`]: logged, and
/// terminals then run without agent features) the service does nothing and
/// there is no hook socket.
fn start_agents(
    c: &Composition,
    events: &AgentEvents,
) -> anyhow::Result<(Arc<dyn AgentService>, Option<String>)> {
    let adapters = registered_adapters(c.claude.clone());
    let start = |socket| {
        AgentHost::start(
            adapters.clone(),
            Box::new(JsonConsentStore::new(&c.state)),
            socket,
            Arc::new(events.clone()),
        )
    };
    Ok(
        match start_host(&c.runtime.join(HOOK_SOCKET), c.on_failure, start)? {
            Some((host, socket)) => (host, socket),
            None => (Arc::new(NoAgents), None),
        },
    )
}

/// Starts the agent host through `start` with the hook socket at `socket`.
/// Returns the host and the socket's path for the terminals' environment
/// (none when the path is not UTF-8: hooks then stay silent, the transcript
/// feed still works). Under [`OnFailure::RunWithout`], a socket that cannot
/// be bound (logged) leaves the host running without one, and `None` means
/// the host cannot start at all (logged).
///
/// # Errors
/// Under [`OnFailure::Fail`], when the socket cannot be bound or the host
/// cannot start.
fn start_host(
    socket: &Path,
    on_failure: OnFailure,
    start: impl Fn(Option<PathBuf>) -> Result<Arc<AgentHost>, AgentHostError>,
) -> anyhow::Result<Option<(Arc<AgentHost>, Option<String>)>> {
    let not_started = |e: AgentHostError| {
        tracing::warn!(error = %e, "agent host not started; no agent features");
        Ok(None)
    };
    match start(Some(socket.to_path_buf())) {
        Ok(host) => Ok(Some((host, socket.to_str().map(str::to_owned)))),
        Err(e) if on_failure == OnFailure::Fail => {
            Err(e).context("start the agent host with its hook socket")
        }
        Err(e @ AgentHostError::Listen { .. }) => {
            tracing::warn!(error = %e, "no hook socket; agents are followed without hooks");
            start(None).map_or_else(not_started, |host| Ok(Some((host, None))))
        }
        Err(e) => not_started(e),
    }
}

/// What Linux appends to `/proc/self/exe` once the running executable was
/// replaced or removed (an upgrade in place).
const DELETED_MARK: &str = " (deleted)";

/// The executable the hook command runs, from `exe` (`current_exe`): `exe`
/// itself, or, when Linux marks it [`DELETED_MARK`] after an upgrade in
/// place, the same path without the mark if `exists` finds a file there now
/// (the new build). `None` otherwise: no hook command, so no launch plan and
/// no consent offer, rather than hooks naming a file that is gone.
fn hook_exe(exe: &Path, exists: impl Fn(&Path) -> bool) -> Option<PathBuf> {
    match exe.to_str().and_then(|s| s.strip_suffix(DELETED_MARK)) {
        Some(live) => exists(Path::new(live)).then(|| PathBuf::from(live)),
        None => Some(exe.to_path_buf()),
    }
}

/// The hook client's command line before the adapter id: `exe` by absolute
/// path (ADR-0019), then `hook`, with `exe` from [`hook_exe`]. Empty, so no
/// hooks, when there is no `exe`, when it was removed, or when its path is
/// not UTF-8.
#[must_use]
pub fn hook_command(exe: Option<&Path>) -> Vec<String> {
    exe.and_then(|p| hook_exe(p, Path::exists))
        .and_then(|p| p.to_str().map(|s| vec![s.to_owned(), "hook".to_owned()]))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    use jetty_core::AgentIntegration;
    use jetty_platform::listen_at;

    /// Creates `base`/`run` and `base`/`state`; returns them.
    fn folders(base: &Path, run: &str) -> (PathBuf, PathBuf) {
        let (runtime, state) = (base.join(run), base.join("state"));
        fs::create_dir_all(&runtime).unwrap();
        fs::create_dir_all(&state).unwrap();
        (runtime, state)
    }

    /// Claude Code's config in `dir` as the server builds it: with a hook
    /// command, which offers a `settings.json` change.
    fn claude_at(dir: &Path) -> ClaudeConfig {
        ClaudeConfig {
            config_dir: dir.to_path_buf(),
            hook_command: vec!["/opt/jetty/jetty-server".into(), "hook".into()],
        }
    }

    /// Review focus 3: `jetty-drainbench --services` reads the owner's real
    /// Claude Code config folder; it must never offer or write a
    /// `settings.json` change.
    #[test]
    fn bench_services_offer_no_settings_edit() {
        let tmp = tempfile::tempdir().unwrap();
        let claude = tmp.path().join("claude");
        fs::create_dir(&claude).unwrap();
        let settings = claude.join("settings.json");
        // Without Jetty's hooks: a file the server would offer to change.
        let original: &[u8] = br#"{"model":"opus","hooks":{}}"#;
        fs::write(&settings, original).unwrap();
        let (runtime, state) = folders(tmp.path(), "run");
        // The exact composition jetty-drainbench runs, given a Claude config
        // that has a hook command: the bench drops it.
        let spec = Composition::bench_with(&runtime, &state, Some(claude_at(&claude)));
        let config = spec.claude.as_ref().expect("a Claude Code config");
        assert_eq!(config.config_dir, claude);
        assert_eq!(config.hook_command, Vec::<String>::new());

        // The agent host offers a change only for an adapter's global
        // integration (`Consent::offer`), and writes only that.
        let adapters = registered_adapters(spec.claude.clone());
        assert_eq!(adapters.len(), 2, "Claude Code and generic");
        for a in &adapters {
            let Some(integration) = a.integration() else {
                continue;
            };
            assert!(
                integration.global_integration().is_none(),
                "{} offers a change",
                a.id()
            );
            assert!(
                integration.apply_integration(Some(original)).is_err(),
                "{}",
                a.id()
            );
        }
        // The check can see an offer: the server's hook command offers one, for this very file.
        assert!(
            registered_adapters(Some(claude_at(&claude)))
                .iter()
                .any(|a| {
                    a.integration()
                        .and_then(AgentIntegration::global_integration)
                        .is_some_and(|g| Path::new(&g.path) == settings)
                })
        );

        let services = compose(&spec).expect("the bench's services");
        assert_eq!(
            services.hook_socket.as_deref(),
            runtime.join(HOOK_SOCKET).to_str()
        );
        assert_eq!(
            services.integration_dir.as_ref().map(IntegrationDir::path),
            Some(runtime.join(SHELL_INTEGRATION).as_path())
        );
        drop(services);
        assert_eq!(
            fs::read(&settings).unwrap(),
            original,
            "settings.json changed"
        );
        let names: Vec<_> = fs::read_dir(&claude)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, ["settings.json"], "the config folder gained files");

        // No Claude Code config folder at all: the generic adapter alone.
        let (run_none, _) = folders(tmp.path(), "run-none");
        let none = Composition::bench_with(&run_none, &state, None);
        assert_eq!(none.claude, None);
        assert_eq!(registered_adapters(none.claude.clone()).len(), 1);
        drop(compose(&none).expect("services without Claude Code"));
        // A config folder that does not exist is not created.
        let missing = tmp.path().join("no-claude");
        let (missing_run, _) = folders(tmp.path(), "run-gone");
        let gone = Composition::bench_with(&missing_run, &state, Some(claude_at(&missing)));
        drop(compose(&gone).expect("services with a missing config folder"));
        assert!(!missing.exists(), "the config folder was created");

        // A hook socket another server holds, under each policy.
        let (held, _) = folders(tmp.path(), "run-held");
        let _other = listen_at(&held.join(HOOK_SOCKET)).unwrap();
        let fail = Composition::bench_with(&held, &state, Some(claude_at(&claude)));
        assert!(
            compose(&fail).is_err(),
            "the bench runs without its hook socket"
        );
        let lenient = Composition {
            on_failure: OnFailure::RunWithout,
            ..fail
        };
        let services = compose(&lenient).expect("the server runs without the hook socket");
        assert_eq!(services.hook_socket, None);
        drop(services);
        assert_eq!(
            fs::read(&settings).unwrap(),
            original,
            "settings.json changed"
        );
    }

    /// The shell integration folder cannot be made (a file is in its place):
    /// the server runs without it, the bench fails.
    #[test]
    fn integration_folder_follows_the_failure_policy() {
        let tmp = tempfile::tempdir().unwrap();
        let (runtime, state) = folders(tmp.path(), "run");
        let spec = Composition {
            on_failure: OnFailure::RunWithout,
            ..Composition::bench_with(&runtime, &state, None)
        };
        fs::write(runtime.join(SHELL_INTEGRATION), b"not a folder").unwrap();
        let services = compose(&spec).expect("the server runs without shell integration");
        assert!(services.integration_dir.is_none());
        assert!(services.hook_socket.is_some());
        drop(services);
        let (run2, _) = folders(tmp.path(), "run2");
        let spec = Composition::bench_with(&run2, &state, None);
        fs::write(spec.runtime.join(SHELL_INTEGRATION), b"not a folder").unwrap();
        assert!(compose(&spec).is_err());
    }

    /// After an upgrade in place `/proc/self/exe` reads
    /// "<path> (deleted)"; the hook command names the new file at `<path>`,
    /// and no file there means no hook command at all.
    #[test]
    fn hook_exe_strips_the_deleted_mark_only_for_a_live_file() {
        let live = Path::new("/opt/jetty/jetty-server");
        let deleted = Path::new("/opt/jetty/jetty-server (deleted)");
        let there = |p: &Path| p == live;
        let gone = |_: &Path| false;
        assert_eq!(hook_exe(live, gone), Some(live.to_path_buf()));
        assert_eq!(hook_exe(deleted, there), Some(live.to_path_buf()));
        assert_eq!(hook_exe(deleted, gone), None);
        assert_eq!(hook_command(None), Vec::<String>::new());
        let removed = Path::new("/no/such/jetty-server (deleted)");
        assert_eq!(hook_command(Some(removed)), Vec::<String>::new());
        assert_eq!(hook_command(Some(live)), [live.to_str().unwrap(), "hook"]);
    }

    /// m32: a hook socket that cannot be bound leaves the agent host running
    /// without one (transcripts still feed the activity) instead of no agent
    /// features at all; the bench's policy fails instead.
    #[test]
    fn agent_host_starts_without_a_hook_socket_it_cannot_bind() {
        let dir = tempfile::tempdir().unwrap();
        let start = |socket| {
            AgentHost::start(
                vec![Arc::new(GenericAdapter::new())],
                Box::new(JsonConsentStore::new(dir.path())),
                socket,
                Arc::new(AgentEvents::default()),
            )
        };
        let unbindable = dir.path().join("missing-dir").join(HOOK_SOCKET);
        let (_host, socket) = start_host(&unbindable, OnFailure::RunWithout, start)
            .unwrap()
            .expect("a host without the socket");
        assert_eq!(socket, None, "no socket for the terminals' environment");
        assert!(start_host(&unbindable, OnFailure::Fail, start).is_err());
        let good = dir.path().join(HOOK_SOCKET);
        let (_host, socket) = start_host(&good, OnFailure::Fail, start)
            .unwrap()
            .expect("a host");
        assert_eq!(socket.as_deref(), good.to_str());
    }
}
