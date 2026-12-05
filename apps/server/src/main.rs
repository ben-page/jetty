//! `jetty-server`: the composition root of the Jetty server.
//!
//! Without arguments it starts itself again in the background
//! (`--foreground`, in its own process group, output appended to
//! `$XDG_STATE_HOME/jetty/server.log`) and returns at once. With
//! `--foreground` it serves until no terminals and no clients remain.
//!
//! Log level: `JETTY_LOG` (`error`, `warn`, `info`, `debug`, `trace`;
//! default `info`). Terminal content is only ever logged at `trace`.

use std::fs::{File, OpenOptions};
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, ExitCode, Stdio};
use std::sync::Arc;

use anyhow::Context;
use jetty_persist::JsonSessionStore;
use jetty_platform::{
    PlatformError, config_path, create_private_dir_all, listen_at, lock_server, runtime_dir,
    socket_path_in, state_dir,
};
use jetty_pty::PtySpawner;
use jetty_server::{ServerConfig, run};

const USAGE: &str = "usage: jetty-server [--foreground]";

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

/// Settings shell, else `$SHELL`, else `/bin/sh`.
fn pick_shell(configured: Option<Vec<String>>) -> Vec<String> {
    configured
        .filter(|s| !s.is_empty())
        .or_else(|| {
            std::env::var("SHELL")
                .ok()
                .filter(|s| !s.is_empty())
                .map(|s| vec![s])
        })
        .unwrap_or_else(|| vec!["/bin/sh".to_owned()])
}

fn serve() -> anyhow::Result<()> {
    init_tracing();
    let settings = jetty_config::load(&config_path()).unwrap_or_else(|e| {
        tracing::warn!(error = %e, "could not load settings; using defaults");
        jetty_config::Settings::default()
    });
    let shell = pick_shell(settings.shell);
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
    let state = state_dir();
    tracing::info!(shell = ?shell, pid = std::process::id(), "server starting");
    run(
        listener,
        ServerConfig {
            shell,
            scrollback: settings.scrollback_lines,
            store: Box::new(JsonSessionStore::new(&state)),
            spawner: Arc::new(PtySpawner),
        },
    )
    .context("server")?;
    tracing::info!("server stopped");
    Ok(())
}
