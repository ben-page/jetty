//! `jetty-server`: the composition root of the Jetty server.
//!
//! Without arguments it starts itself again in the background
//! (`--foreground`, in its own process group, output appended to
//! `$XDG_STATE_HOME/jetty/server.log`) and returns at once. With
//! `--foreground` it serves until no terminals and no clients remain.
//!
//! `SIGTERM` (also `SIGINT` and `SIGHUP`) ends everything as Quit and End
//! Everything does: sessions go to Recently closed and the server exits. A
//! newer client relies on this to restart an older server (ADR-0015).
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

fn serve() -> anyhow::Result<()> {
    init_tracing();
    // Installed before the socket exists, so any client that can reach this
    // server can rely on SIGTERM being a graceful quit. The handler only
    // sends: the router ends everything on its own thread. A second signal
    // exits at once, so a wedged router cannot make the server unstoppable.
    let (shutdown_tx, shutdown) = crossbeam_channel::bounded(1);
    let signals = std::sync::atomic::AtomicUsize::new(0);
    if let Err(e) = ctrlc::set_handler(move || {
        if signals.fetch_add(1, std::sync::atomic::Ordering::AcqRel) > 0 {
            std::process::exit(130);
        }
        let _ = shutdown_tx.try_send(());
    }) {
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
        },
        shutdown,
    )
    .context("server")?;
    tracing::info!("server stopped");
    Ok(())
}
