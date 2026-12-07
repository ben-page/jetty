//! `jetty-server`: the composition root of the Jetty server.
//!
//! Without arguments it starts itself again in the background
//! (`--foreground`, in its own process group, output appended to
//! `$XDG_STATE_HOME/jetty/server.log`) and returns at once. With
//! `--foreground` it serves until no terminals and no clients remain.
//!
//! `SIGTERM` (also `SIGINT` and `SIGHUP`) ends everything as Quit and End
//! Everything does: sessions go to Recently closed and the server exits. A
//! newer client relies on this to restart an older server (ADR-0015). A
//! later `SIGINT` or `SIGTERM` exits at once (130 or 143); a later `SIGHUP`
//! is ignored.
//!
//! Log level: `JETTY_LOG` (`error`, `warn`, `info`, `debug`, `trace`;
//! default `info`). Terminal content is only ever logged at `trace`.

use std::fs::{File, OpenOptions};
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, ExitCode, Stdio};
use std::sync::Arc;
use std::time::Duration;

use anyhow::Context;
use jetty_config::StatusSettings;
use jetty_context::{GitProvider, HostConfig, HostSpawner};
use jetty_core::StatusThresholds;
use jetty_persist::JsonSessionStore;
use jetty_platform::{
    PlatformError, config_path, create_private_dir_all, listen_at, lock_server, runtime_dir,
    socket_path_in, state_dir,
};
use jetty_pty::{PtySpawner, install_shell_integration};
use jetty_server::{QueueBudget, ServerConfig, run_with_shutdown, shell_choice};

const USAGE: &str = "usage: jetty-server [--foreground]";
/// How long a re-run waits for the reopened shell's first prompt.
const RERUN_PROMPT_TIMEOUT: Duration = Duration::from_secs(5);

/// The status engine's time limits from the `[status]` settings.
fn status_thresholds(s: &StatusSettings) -> StatusThresholds {
    let secs = |v: u32| Duration::from_secs(u64::from(v));
    StatusThresholds {
        long_running: secs(s.long_running_secs),
        quiet_after: secs(s.quiet_after_secs),
        busy_min: secs(s.busy_min_secs),
    }
}

fn main() -> anyhow::Result<ExitCode> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.as_slice() {
        [] => daemonize().map(|()| ExitCode::SUCCESS),
        [flag] if flag == "--foreground" => serve().map(|()| ExitCode::SUCCESS),
        _ => {
            eprintln!("{USAGE}");
            Ok(ExitCode::from(2))
        }
    }
}

/// Opens `path` for appending, creating it private to the user.
fn open_log(path: &Path) -> anyhow::Result<File> {
    OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(path)
        .with_context(|| format!("open log {}", path.display()))
}

/// Starts `jetty-server --foreground` detached from this process and the
/// caller's terminal job control, with its output going to the log file.
fn daemonize() -> anyhow::Result<()> {
    let dir = state_dir();
    create_private_dir_all(&dir).with_context(|| format!("create {}", dir.display()))?;
    let log = open_log(&dir.join("server.log"))?;
    let exe = std::env::current_exe().context("locate own executable")?;
    Command::new(exe)
        .arg("--foreground")
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(log.try_clone().context("duplicate log handle")?)
        .stderr(log)
        .spawn()
        .context("start background server")?;
    Ok(())
}

fn init_tracing() {
    let level = std::env::var("JETTY_LOG")
        .ok()
        .and_then(|v| v.parse::<tracing::Level>().ok())
        .unwrap_or(tracing::Level::INFO);
    tracing_subscriber::fmt()
        .with_max_level(level)
        .with_writer(std::io::stderr)
        .with_ansi(false)
        .with_thread_names(true)
        .init();
}

/// A termination signal the server handles.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Sig {
    Int,
    Term,
    Hup,
}

/// What the signals thread does with one signal.
#[derive(Debug, PartialEq, Eq)]
enum SigAction {
    /// Start the graceful quit.
    Quit,
    /// Exit the process at once with this code.
    Exit(u8),
    /// Do nothing.
    Ignore,
}

/// The first signal of any kind quits gracefully; afterwards SIGINT exits
/// with 130 and SIGTERM with 143; SIGHUP is ignored.
fn on_signal(seen_before: bool, sig: Sig) -> SigAction {
    match (seen_before, sig) {
        (false, _) => SigAction::Quit,
        (true, Sig::Int) => SigAction::Exit(130),
        (true, Sig::Term) => SigAction::Exit(143),
        (true, Sig::Hup) => SigAction::Ignore,
    }
}

/// Starts the `jetty-signals` thread: the first SIGINT, SIGTERM or SIGHUP
/// does a non-blocking send on `shutdown`; later ones follow [`on_signal`].
fn spawn_signal_thread(shutdown: crossbeam_channel::Sender<()>) -> anyhow::Result<()> {
    use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};
    let mut signals = signal_hook::iterator::Signals::new([SIGINT, SIGTERM, SIGHUP])
        .context("register signal handlers")?;
    std::thread::Builder::new()
        .name("jetty-signals".into())
        .spawn(move || {
            let mut seen = false;
            for raw in signals.forever() {
                let sig = match raw {
                    SIGINT => Sig::Int,
                    SIGTERM => Sig::Term,
                    SIGHUP => Sig::Hup,
                    _ => continue,
                };
                match on_signal(seen, sig) {
                    SigAction::Quit => {
                        let _ = shutdown.try_send(());
                    }
                    SigAction::Exit(code) => std::process::exit(code.into()),
                    SigAction::Ignore => {}
                }
                seen = true;
            }
        })
        .context("spawn the signals thread")?;
    Ok(())
}

fn serve() -> anyhow::Result<()> {
    init_tracing();
    // Installed before the socket exists, so any client that can reach this
    // server can rely on SIGTERM being a graceful quit. The signals thread
    // only sends: the router ends everything on its own thread. A second
    // SIGINT or SIGTERM exits at once, so a wedged router cannot make the
    // server unstoppable; SIGHUP never counts as that second signal.
    let (shutdown_tx, shutdown) = crossbeam_channel::bounded(1);
    if let Err(e) = spawn_signal_thread(shutdown_tx) {
        tracing::warn!(error = %e, "SIGTERM will end the server without recording sessions");
    }
    let settings = jetty_config::load(&config_path()).unwrap_or_else(|e| {
        tracing::warn!(error = %e, "could not load settings; using defaults");
        jetty_config::Settings::default()
    });
    let (shell, fallback_shells) = shell_choice(
        settings.shell,
        jetty_platform::login_shell(),
        std::env::var("SHELL").ok(),
    );
    let dir = runtime_dir().context("runtime directory")?;
    // The lock comes first: bind and listen are separate steps, so a second
    // server starting at the same moment could otherwise take the socket.
    let _lock = match lock_server(&dir) {
        Ok(lock) => lock,
        Err(PlatformError::AlreadyRunning { .. }) => {
            tracing::info!("a server is already running; exiting");
            return Ok(());
        }
        Err(e) => return Err(e).context("take the server lock"),
    };
    let listener = match listen_at(&socket_path_in(&dir)) {
        Ok(l) => l,
        Err(PlatformError::AlreadyRunning { .. }) => {
            tracing::info!("a server is already listening; exiting");
            return Ok(());
        }
        Err(e) => return Err(e).context("listen"),
    };
    let integration_dir = install_shell_integration(&dir.join("shell-integration"))
        .inspect_err(|e| {
            tracing::warn!(error = %e, "could not install shell integration; shells start without it");
        })
        .ok();
    let state = state_dir();
    tracing::info!(shell = ?shell, pid = std::process::id(), "server starting");
    run_with_shutdown(
        listener,
        ServerConfig {
            shell,
            fallback_shells,
            scrollback: settings.scrollback_lines,
            store: Box::new(JsonSessionStore::new(&state)),
            spawner: Arc::new(PtySpawner),
            queue_budget: QueueBudget::default(),
            integration_dir,
            shell_integration: settings.shell_integration.enabled,
            rerun_prompt_timeout: RERUN_PROMPT_TIMEOUT,
            selection_limit: jetty_server::MAX_SELECTION_BYTES,
            context: Box::new(HostSpawner::new(
                vec![Box::new(GitProvider::new())],
                HostConfig::default(),
            )),
            status: status_thresholds(&settings.status),
        },
        shutdown,
    )
    .context("server")?;
    tracing::info!("server stopped");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn second_signal_rules() {
        assert_eq!(on_signal(false, Sig::Hup), SigAction::Quit);
        assert_eq!(on_signal(true, Sig::Hup), SigAction::Ignore);
        assert_eq!(on_signal(true, Sig::Int), SigAction::Exit(130));
        assert_eq!(on_signal(true, Sig::Term), SigAction::Exit(143));
        assert_eq!(on_signal(false, Sig::Term), SigAction::Quit);
    }
}
