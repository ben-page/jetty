//! `jetty-server`: the composition root of the Jetty server.
//!
//! Without arguments it starts itself again in the background
//! (`--foreground`, in its own process group, output appended to
//! `$XDG_STATE_HOME/jetty/server.log`) and returns once that server answers
//! on the socket, or after 2 s with it still starting. A server that exits
//! first is reported in one line on stderr and a failed exit, so whoever
//! started it can say why (#344). With `--foreground` it serves until no
//! terminals and no clients remain; refusing to start because another server
//! uses the state folder, it exits 3.
//!
//! The daemonized server's log is size-capped: over 1 MiB at a start, and
//! over 8 MiB within a run (unless its path is not UTF-8), it becomes
//! `server.log.1`. A rotation within a run moves the process's stdout and
//! stderr to the new log too, so panic output and the output of a tray
//! helper started afterwards follow it; a helper already running keeps
//! writing to the log it started with.
//!
//! `SIGTERM` (also `SIGINT` and `SIGHUP`) ends everything as Quit and End
//! Everything does: sessions go to Recently closed and the server exits. A
//! newer client relies on this to restart an older server (ADR-0015). A
//! later `SIGINT` or `SIGTERM` exits at once (130 or 143); a later `SIGHUP`
//! is ignored.
//!
//! Log level: `JETTY_LOG` (`error`, `warn`, `info`, `debug`, `trace`;
//! default `info`). Terminal content is only ever logged at `trace`.
//!
//! `JETTY_LATENCY_TRACE=1` turns on the latency split trace's server half:
//! one `info` line on target `jetty_latency` per key (see
//! `scripts/latency-split.sh`). That target reaches the log only then.
//!
//! `jetty-server hook <adapter-id>` is the agent hook client (ADR-0019): an
//! agent runs it for each hook event with the event's JSON on stdin. The named
//! adapter reduces the event, and the client sends it as one line to the hook
//! socket named by `JETTY_HOOK_SOCKET` for the terminal named by
//! `JETTY_TERMINAL_ID`. A bare `hook` (global hooks written before hook
//! commands named their adapter) means Claude Code. It never starts a server,
//! prints nothing and always exits 0.

use std::ffi::OsString;
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt};
use std::os::unix::process::CommandExt;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, ExitStatus, Stdio};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use anyhow::Context;
use jetty_agents::{
    AgentHost, AgentHostError, AgentService, CLAUDE_CODE_ID, ClaudeCodeAdapter, ClaudeConfig,
    GenericAdapter, hook_line,
};
use jetty_config::StatusSettings;
use jetty_context::{GitProvider, HostConfig, HostSpawner};
use jetty_core::StatusThresholds;
use jetty_core::{AdapterId, AgentAdapter, AgentError, MAX_HOOK_PAYLOAD};
use jetty_persist::{JsonConsentStore, JsonSessionStore};
use jetty_platform::{
    PlatformError, StateLock, config_path, connect_at, create_private_dir_all, listen_at,
    lock_server, lock_state, peer_is_us, runtime_dir, socket_path_in, state_dir,
};
use jetty_pty::{PtySpawner, install_shell_integration};
use jetty_server::{
    AgentEvents, HelperExit, HelperLauncher, LiveSettings, NoAgents, QueueBudget, STORE_WAIT,
    ServerConfig, run_with_shutdown, shell_choice,
};
use tracing_subscriber::filter::{LevelFilter, Targets};
use tracing_subscriber::fmt::MakeWriter;
use tracing_subscriber::layer::SubscriberExt as _;
use tracing_subscriber::util::SubscriberInitExt as _;

const USAGE: &str = "usage: jetty-server [--foreground | hook [<adapter-id>]]";
/// How long a re-run waits for the reopened shell's first prompt.
const RERUN_PROMPT_TIMEOUT: Duration = Duration::from_secs(5);
/// The hook socket's file name in the runtime directory.
const HOOK_SOCKET: &str = "hooks.sock";
/// Most bytes of a hook payload read from stdin.
const HOOK_STDIN_MAX: u64 = MAX_HOOK_PAYLOAD as u64;
/// The hook client gives up after this long in total.
const HOOK_TIMEOUT: Duration = Duration::from_secs(1);
/// How long a server started while another finishes waits for the server
/// lock: the finishing server's store wait, plus a margin for its closing
/// windows' grace (2 s) and the rest of its exit.
const LOCK_WAIT: Duration = STORE_WAIT.saturating_add(Duration::from_secs(5));
/// The first pause before the server lock is tried again; it doubles after
/// each try, up to [`LOCK_BACKOFF_MAX`].
const LOCK_BACKOFF: Duration = Duration::from_millis(20);
/// The longest pause between tries of the server lock.
const LOCK_BACKOFF_MAX: Duration = Duration::from_millis(500);
/// How long the daemonizing `jetty-server` waits for the server it started to answer on the
/// socket or exit, so a server that refuses to start can say why to whoever started it (#344).
/// A server still starting after this (waiting for a finishing server's lock, up to
/// [`LOCK_WAIT`]) is left running and reported as started; the client's own retry covers it.
const DAEMON_WAIT: Duration = Duration::from_secs(2);
/// The pause between the daemonizing `jetty-server`'s checks on the server it started.
const DAEMON_POLL: Duration = Duration::from_millis(20);
/// The foreground server's exit code when it refuses to start because another server uses its
/// state folder (#299). The daemonizing `jetty-server` reads it to report the refusal (#344).
const EXIT_STATE_IN_USE: u8 = 3;

/// The status engine's time limits from the `[status]` settings.
fn status_thresholds(s: &StatusSettings) -> StatusThresholds {
    let secs = |v: u32| Duration::from_secs(u64::from(v));
    StatusThresholds {
        long_running: secs(s.long_running_secs),
        quiet_after: secs(s.quiet_after_secs),
        busy_min: secs(s.busy_min_secs),
    }
}

/// What the router applies of `s` while the server runs (D9).
fn live_settings(s: &jetty_config::Settings) -> LiveSettings {
    let (shell, fallback_shells) = shell_choice(
        s.shell.clone(),
        jetty_platform::login_shell(),
        std::env::var("SHELL").ok(),
    );
    LiveSettings {
        shell,
        fallback_shells,
        scrollback: s.scrollback_lines,
        kitty_keyboard: s.keyboard.kitty_protocol,
        shell_integration: s.shell_integration.enabled,
        status: status_thresholds(&s.status),
        helper_wanted: s.notifications.enabled || s.tray.enabled,
    }
}

/// Logs each error in the settings file at `warn`, with the key it cost
/// (the error's text carries its line and column).
fn warn_settings_errors(errors: &[jetty_config::ConfigError]) {
    for e in errors {
        tracing::warn!(key = e.key().unwrap_or("(whole file)"), error = %e, "settings file error");
    }
}

/// The watcher's callback: every reload goes to the router. A key that
/// failed holds its running value in it; a file that is not TOML holds the
/// running settings whole.
fn forward_reloads(
    tx: crossbeam_channel::Sender<LiveSettings>,
) -> impl Fn(jetty_config::Loaded) + Send + 'static {
    move |loaded| {
        warn_settings_errors(&loaded.errors);
        let _ = tx.send(live_settings(&loaded.settings));
    }
}

fn main() -> anyhow::Result<ExitCode> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.as_slice() {
        [] => daemonize(),
        _ if let Some(log) = parse_foreground(&args) => serve_exit(serve(&log)),
        [cmd, adapter @ ..] if cmd == "hook" && adapter.len() <= 1 => {
            // The client prints nothing, not even an adapter's panic.
            std::panic::set_hook(Box::new(|_| {}));
            Ok(hook_client(
                std::io::stdin(),
                adapter.first().map(String::as_str),
                agent_adapters,
                std::env::var_os("JETTY_TERMINAL_ID"),
                std::env::var_os("JETTY_HOOK_SOCKET"),
            ))
        }
        _ => {
            eprintln!("{USAGE}");
            Ok(ExitCode::from(2))
        }
    }
}

/// The adapter a bare `jetty-server hook` is for: the global hooks Jetty wrote
/// before hook commands named their adapter were Claude Code's.
fn bare_hook_adapter() -> Result<AdapterId, AgentError> {
    AdapterId::new(CLAUDE_CODE_ID)
}

/// `jetty-server hook [<adapter-id>]`: reads a hook payload from `stdin` (at
/// most 16 MiB), has the adapter named `adapter` among those `adapters`
/// builds reduce it,
/// and sends `{"terminal":<id>,"adapter":"<adapter-id>","event":{…}}` as one
/// line to the hook socket after checking the server runs as this user. Runs
/// before tracing is set up and prints nothing. Always exits 0, so a hook can
/// never fail its agent: missing variables, an unknown or invalid adapter id, a
/// bad payload, a panicking adapter, no server, or more than [`HOOK_TIMEOUT`]
/// in total all end it silently.
fn hook_client(
    stdin: impl Read + Send + 'static,
    adapter: Option<&str>,
    adapters: impl FnOnce() -> Vec<Arc<dyn AgentAdapter>> + Send + 'static,
    terminal: Option<OsString>,
    socket: Option<OsString>,
) -> ExitCode {
    let (Some(terminal), Some(socket)) = (terminal, socket) else {
        return ExitCode::SUCCESS;
    };
    let Some(terminal) = terminal.to_str().and_then(|t| t.parse::<u64>().ok()) else {
        return ExitCode::SUCCESS;
    };
    let Ok(id) = adapter.map_or_else(bare_hook_adapter, AdapterId::new) else {
        return ExitCode::SUCCESS;
    };
    let (done_tx, done) = crossbeam_channel::bounded(1);
    let worker = std::thread::Builder::new()
        .name("hook".to_owned())
        .spawn(move || {
            send_hook(stdin, adapters, &id, terminal, Path::new(&socket));
            let _ = done_tx.send(());
        });
    if worker.is_ok() {
        // Returning ends the process, and with it a worker stuck on stdin or the socket.
        let _ = done.recv_timeout(HOOK_TIMEOUT);
    }
    ExitCode::SUCCESS
}

/// The hook client's work; `None` wherever it gives up.
fn send_hook(
    stdin: impl Read,
    adapters: impl FnOnce() -> Vec<Arc<dyn AgentAdapter>>,
    id: &AdapterId,
    terminal: u64,
    socket: &Path,
) -> Option<()> {
    let mut payload = Vec::new();
    stdin
        .take(HOOK_STDIN_MAX + 1)
        .read_to_end(&mut payload)
        .ok()?;
    if payload.len() as u64 > HOOK_STDIN_MAX {
        return None;
    }
    let event = reduce_hook(adapters, id, &payload)?;
    let line = hook_line(terminal, id, &event)?;
    let stream = connect_at(socket).ok()?;
    if !peer_is_us(&stream) {
        return None;
    }
    (&stream).write_all(&line).ok()
}

/// What the adapter `id` among those `adapters` builds makes of a hook
/// `payload`; `None` for an unknown adapter, one with no integration, or a
/// panic while building the list or in an adapter.
fn reduce_hook(
    adapters: impl FnOnce() -> Vec<Arc<dyn AgentAdapter>>,
    id: &AdapterId,
    payload: &[u8],
) -> Option<Vec<u8>> {
    catch_unwind(AssertUnwindSafe(|| {
        let adapters = adapters();
        let adapter = adapters.iter().find(|a| a.id() == *id)?;
        adapter.integration()?.reduce_hook(payload)
    }))
    .ok()
    .flatten()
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

/// The hook client's command line before the adapter id: this executable by
/// absolute path (ADR-0019), then `hook`. Empty, so no hooks, when the
/// executable is gone or its path is not UTF-8.
fn hook_command() -> Vec<String> {
    std::env::current_exe()
        .ok()
        .and_then(|p| hook_exe(&p, Path::exists))
        .and_then(|p| p.to_str().map(|s| vec![s.to_owned(), "hook".to_owned()]))
        .unwrap_or_default()
}

/// Every adapter the server registers: Claude Code when its config folder is
/// known (`claude`), then the generic adapter. The agent host and the hook
/// client both take this list, so a hook names only an adapter the host runs.
fn registered_adapters(claude: Option<ClaudeConfig>) -> Vec<Arc<dyn AgentAdapter>> {
    let mut adapters: Vec<Arc<dyn AgentAdapter>> = Vec::new();
    if let Some(config) = claude {
        adapters.push(Arc::new(ClaudeCodeAdapter::new(config)));
    }
    adapters.push(Arc::new(GenericAdapter::new()));
    adapters
}

/// [`registered_adapters`] from this process's environment.
fn agent_adapters() -> Vec<Arc<dyn AgentAdapter>> {
    registered_adapters(ClaudeConfig::from_env(hook_command()))
}

/// Starts the agent host with the [`agent_adapters`], the consent store in
/// `state`, the hook socket in `runtime`, and `events` as its sink (bound to
/// the router when the server starts). Returns the service and the hook
/// socket's path for the terminals' environment; with no host (logged:
/// terminals then run without agent features) the service does nothing and
/// there is no hook socket.
fn start_agents(
    runtime: &Path,
    state: &Path,
    events: &AgentEvents,
) -> (Arc<dyn AgentService>, Option<String>) {
    let adapters = agent_adapters();
    let start = |socket| {
        AgentHost::start(
            adapters.clone(),
            Box::new(JsonConsentStore::new(state)),
            socket,
            Arc::new(events.clone()),
        )
    };
    match start_host(&runtime.join(HOOK_SOCKET), start) {
        Some((host, socket)) => (host, socket),
        None => (Arc::new(NoAgents), None),
    }
}

/// Starts the agent host through `start` with the hook socket at `socket`.
/// Returns the host and the socket's path for the terminals' environment
/// (none when the path is not UTF-8: hooks then stay silent, the
/// transcript feed still works). A socket that cannot be bound (logged)
/// leaves the host running without one; `None` when the host cannot start
/// at all (logged).
fn start_host(
    socket: &Path,
    start: impl Fn(Option<PathBuf>) -> Result<Arc<AgentHost>, AgentHostError>,
) -> Option<(Arc<AgentHost>, Option<String>)> {
    let not_started = |e: AgentHostError| {
        tracing::warn!(error = %e, "agent host not started; no agent features");
        None
    };
    match start(Some(socket.to_path_buf())) {
        Ok(host) => Some((host, socket.to_str().map(str::to_owned))),
        Err(e @ AgentHostError::Listen { .. }) => {
            tracing::warn!(error = %e, "no hook socket; agents are followed without hooks");
            start(None).map_or_else(not_started, |host| Some((host, None)))
        }
        Err(e) => not_started(e),
    }
}

/// The tray helper's program: a sibling of this executable.
const TRAY_PROGRAM: &str = "jetty-tray";

/// Whether the tray helper starts, given `JETTY_TRAY`: unset or anything but
/// `0`, `false`, `off` or `no` (any case) leaves it on.
fn helper_enabled(value: Option<&str>) -> bool {
    !value.is_some_and(|v| {
        let v = v.trim();
        ["0", "false", "off", "no"]
            .iter()
            .any(|off| v.eq_ignore_ascii_case(off))
    })
}

/// The environment variable that names the D-Bus session bus.
const SESSION_BUS_VAR: &str = "DBUS_SESSION_BUS_ADDRESS";

/// The command that starts the tray helper `program`, with no stdin or stdout and the server's stderr.
/// `session_bus` (the latest window's) becomes its `DBUS_SESSION_BUS_ADDRESS`; with `None` it keeps the
/// server's own environment.
fn tray_command(program: PathBuf, session_bus: Option<&str>) -> Command {
    let mut command = Command::new(program);
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::inherit());
    if let Some(bus) = session_bus {
        command.env(SESSION_BUS_VAR, bus);
    }
    command
}

/// Starts `jetty-tray` from this executable's directory, with no stdin or
/// stdout and the server's stderr, and reports its end. When daemonized that
/// stderr is the log current at the launch: a rotation afterwards moves the
/// server's stderr (see [`RotatingLog`]), not the running helper's.
struct TrayLauncher;

impl HelperLauncher for TrayLauncher {
    fn launch(&self, exit: HelperExit, session_bus: Option<&str>) -> std::io::Result<()> {
        let exe = std::env::current_exe()?;
        let program = exe
            .parent()
            .map_or_else(|| PathBuf::from(TRAY_PROGRAM), |d| d.join(TRAY_PROGRAM));
        let mut child = tray_command(program, session_bus).spawn()?;
        // Reaped so an exited helper is not left a zombie, and its end
        // reported; never waited on by the caller. Without the thread the
        // end goes unreported and the server counts the helper as running.
        let waiter = std::thread::Builder::new()
            .name("jetty-tray-wait".into())
            .spawn(move || exit.ended(child.wait()));
        if let Err(e) = waiter {
            tracing::warn!(error = %e, "could not start the tray reaper thread");
        }
        Ok(())
    }
}

/// The launcher for `JETTY_TRAY`'s value, or none when it disables the helper.
fn tray_launcher(value: Option<&str>) -> Option<Arc<dyn HelperLauncher>> {
    helper_enabled(value).then(|| Arc::new(TrayLauncher) as Arc<dyn HelperLauncher>)
}

/// A log longer than this many bytes is rotated at the next daemonized start.
const LOG_MAX: u64 = 1024 * 1024;

/// Renames a log over [`LOG_MAX`] bytes to `<path>.1`, replacing an older one, so the next open
/// starts a new log. Anything that is not a regular file is left alone.
fn rotate_log(path: &Path) -> std::io::Result<()> {
    let Ok(meta) = std::fs::metadata(path) else {
        return Ok(());
    };
    if !meta.is_file() || meta.len() <= LOG_MAX {
        return Ok(());
    }
    let mut old = path.as_os_str().to_owned();
    old.push(".1");
    std::fs::rename(path, old)
}

/// Opens `path` for appending, creating it private to the user. A log over [`LOG_MAX`] bytes
/// becomes `<path>.1` first; if that fails `warn` is told and the log is appended to as it is.
fn open_log(path: &Path, warn: &mut impl FnMut(String)) -> anyhow::Result<File> {
    if let Err(e) = rotate_log(path) {
        warn(format!("jetty-server: {} not rotated: {e}", path.display()));
    }
    open_append(path).with_context(|| format!("open log {}", path.display()))
}

/// Opens `path` for appending, creating it private to the user.
fn open_append(path: &Path) -> std::io::Result<File> {
    OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(path)
}

/// A daemonized server's log may grow this many bytes within a run before it is rotated.
const LOG_RUN_MAX: u64 = 8 * 1024 * 1024;

/// The hidden argument `daemonize` passes the server it starts, naming the log that server's
/// stderr is: `--foreground --log <path>`. It is an argument, not an environment variable, so
/// it never reaches the terminals the server spawns. It is not in [`USAGE`].
const LOG_ARG: &str = "--log";

/// Where a foreground run logs.
#[derive(Debug, PartialEq, Eq)]
enum ForegroundLog<'a> {
    /// To stderr: `--foreground`.
    Stderr,
    /// To the size-capped log at this path: `--foreground --log <path>`, the daemonized child.
    File(&'a Path),
}

/// The log of a foreground run, or none when `args` are not a valid `--foreground` command line.
fn parse_foreground(args: &[String]) -> Option<ForegroundLog<'_>> {
    match args {
        [f] if f == "--foreground" => Some(ForegroundLog::Stderr),
        [f, l, path] if f == "--foreground" && l == LOG_ARG => {
            Some(ForegroundLog::File(Path::new(path)))
        }
        _ => None,
    }
}

/// The size-capped log writer for a daemonized run (`log` is its path), or none (log to stderr)
/// for a foreground run or a log that cannot be opened.
fn run_log(log: &ForegroundLog<'_>) -> Option<RotatingLog> {
    match log {
        ForegroundLog::Stderr => None,
        ForegroundLog::File(path) => RotatingLog::open(
            path.to_path_buf(),
            LOG_RUN_MAX,
            Box::new(|file| jetty_platform::redirect_stdout_stderr(file)),
        )
        .ok(),
    }
}

/// The daemonized server's tracing writer: appends to the log and, when a write would take it
/// past `max` bytes, renames it to `<path>.1` (replacing an older one) and starts a new private
/// log, then hands that log to `follow`, which in a daemonized run points the process's stdout
/// and stderr at it (they held the handle `daemonize` opened), so panic output follows the
/// rotation. A `follow` that fails is reported as the new log's first line; stderr (and stdout,
/// when its move failed first) then stays on the old log, `<path>.1` and after the next rotation an unlinked file, until a
/// later rotation succeeds. A tray helper already running keeps the stderr it inherited.
///
/// A rotation that fails keeps appending to the current file, and tries again after another
/// `max` bytes. A rotation checks that `path` still names the file it holds: if `path` is gone
/// or names another file (say another start rotated the log and made a new one), it renames
/// nothing and reopens `path`, so it never moves a file it does not hold over `<path>.1`. So if
/// the rename succeeds but the new log cannot be opened, lines keep going to the old handle, now
/// `<path>.1`, until the next rotation attempt (after `max` more bytes) opens `path` again.
struct RotatingLog {
    path: PathBuf,
    max: u64,
    follow: Follow,
    state: Mutex<LogState>,
}

/// What a rotation does with each new log it opens, before writing to it: in a daemonized run,
/// point the process's stdout and stderr at it.
type Follow = Box<dyn Fn(&File) -> std::io::Result<()> + Send + Sync>;

struct LogState {
    file: File,
    written: u64,
}

impl RotatingLog {
    fn open(path: PathBuf, max: u64, follow: Follow) -> std::io::Result<Self> {
        let file = open_append(&path)?;
        let written = file.metadata().map_or(0, |m| m.len());
        Ok(Self {
            path,
            max,
            follow,
            state: Mutex::new(LogState { file, written }),
        })
    }

    /// Moves the full log aside and opens a new one at `path`. When `path` no longer names the
    /// held file (it is gone, or another start rotated it and made a new one), nothing is renamed,
    /// so a file this writer does not hold is never moved over `<path>.1`: `path` is just
    /// reopened. If the rename fails otherwise, or the reopen fails, the current file stays.
    fn rotate(&self, state: &mut LogState) {
        let reopen = if self.path_names(&state.file) {
            let mut old = self.path.as_os_str().to_owned();
            old.push(".1");
            match std::fs::rename(&self.path, old) {
                Ok(()) => true,
                // Gone since the check: there is nothing to move, but a new log can start.
                Err(e) => e.kind() == std::io::ErrorKind::NotFound,
            }
        } else {
            true
        };
        // Either way the count restarts, so a failing rotation is retried once per `max` bytes,
        // not once per line.
        state.written = 0;
        if reopen && let Ok(file) = open_append(&self.path) {
            state.file = file;
            // Inside the tracing writer: a failure is reported in the new log directly, as a
            // line of its own.
            if let Err(e) = (self.follow)(&state.file) {
                let line = format!("jetty-server: stderr still goes to the old log: {e}\n");
                if state.file.write_all(line.as_bytes()).is_ok() {
                    state.written = u64::try_from(line.len()).unwrap_or(u64::MAX);
                }
            }
        }
    }

    /// Whether `path` names `file` (the same device and inode). A missing `path` does not; a
    /// `file` whose metadata cannot be read is taken to be `path`, as before any move.
    fn path_names(&self, file: &File) -> bool {
        let Ok(at_path) = std::fs::metadata(&self.path) else {
            return false;
        };
        file.metadata().map_or(true, |held| {
            held.dev() == at_path.dev() && held.ino() == at_path.ino()
        })
    }
}

impl Write for &RotatingLog {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        // A poisoned lock still guards a usable file: the logger never panics.
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let len = u64::try_from(buf.len()).unwrap_or(u64::MAX);
        if state.written > 0 && state.written.saturating_add(len) > self.max {
            self.rotate(&mut state);
        }
        let n = state.file.write(buf)?;
        state.written = state
            .written
            .saturating_add(u64::try_from(n).unwrap_or(u64::MAX));
        Ok(n)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.file.flush()
    }
}

impl<'a> MakeWriter<'a> for RotatingLog {
    type Writer = &'a RotatingLog;

    fn make_writer(&'a self) -> Self::Writer {
        self
    }
}

/// The server's stdout and stderr: the log at `path`, or `/dev/null` (with a warning on this
/// process's stderr, still the caller's) when the log cannot be opened or its handle duplicated,
/// so a bad log never stops the start.
fn server_stdio(path: &Path) -> (Stdio, Stdio) {
    server_stdio_with(path, &mut |line| eprintln!("{line}"), File::try_clone)
}

/// [`server_stdio`] with its warnings going to `warn` and the handle duplicated by `dup`.
fn server_stdio_with(
    path: &Path,
    warn: &mut impl FnMut(String),
    dup: impl FnOnce(&File) -> std::io::Result<File>,
) -> (Stdio, Stdio) {
    match open_log(path, warn) {
        Ok(log) => match dup(&log) {
            Ok(copy) => (copy.into(), log.into()),
            Err(e) => {
                warn(format!(
                    "jetty-server: no log, output discarded: duplicate log handle: {e}"
                ));
                (Stdio::null(), Stdio::null())
            }
        },
        Err(e) => {
            warn(format!("jetty-server: no log, output discarded: {e:#}"));
            (Stdio::null(), Stdio::null())
        }
    }
}

/// The command line `daemonize` starts the server with: `--foreground --log <log>`, or plain
/// `--foreground` when `log` is not UTF-8 (`main` reads its arguments as UTF-8). That server
/// then logs to its stderr, which is the log all the same, only not size-capped within the run.
fn child_args(log: &Path) -> Vec<OsString> {
    let mut args = vec![OsString::from("--foreground")];
    if let Some(log) = log.to_str() {
        args.extend([OsString::from(LOG_ARG), OsString::from(log)]);
    }
    args
}

/// Starts `jetty-server --foreground` detached from this process and the
/// caller's terminal job control, with its output going to the log file, then
/// waits for it as [`wait_for_start`] does. A server that exited first is
/// reported in one line on stderr ([`start_failure`]) and a failed exit; the
/// server is never killed.
fn daemonize() -> anyhow::Result<ExitCode> {
    let dir = state_dir();
    create_private_dir_all(&dir).with_context(|| format!("create {}", dir.display()))?;
    let log = dir.join("server.log");
    let (out, err) = server_stdio(&log);
    let exe = std::env::current_exe().context("locate own executable")?;
    let mut child = Command::new(exe)
        .args(child_args(&log))
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(out)
        .stderr(err)
        .spawn()
        .context("start background server")?;
    // No runtime directory: the server fails on it too, and its exit is the report.
    let socket = runtime_dir().ok().map(|d| socket_path_in(&d));
    let deadline = Instant::now() + DAEMON_WAIT;
    let started = wait_for_start(
        || socket.as_deref().is_some_and(|s| connect_at(s).is_ok()),
        || child.try_wait().ok().flatten(),
        |d| pause_until(deadline, d),
    );
    Ok(match start_failure(started, &dir, &log) {
        None => ExitCode::SUCCESS,
        Some(line) => {
            eprintln!("{line}");
            ExitCode::FAILURE
        }
    })
}

/// How the server `daemonize` started went, as far as it waits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Started {
    /// A server answers on the socket.
    Answers,
    /// The wait ended with the server still running.
    StillStarting,
    /// The server exited first, with this status, and no server answers.
    Exited(ExitStatus),
}

/// Waits for a started server: until a server `answers` on the socket, or the server has
/// `exited`, checking every [`DAEMON_POLL`] until `pause` says the wait is over. A server that
/// exited with success stepped aside for one already running, so the socket is asked once more.
fn wait_for_start(
    mut answers: impl FnMut() -> bool,
    mut exited: impl FnMut() -> Option<ExitStatus>,
    mut pause: impl FnMut(Duration) -> bool,
) -> Started {
    loop {
        if answers() {
            return Started::Answers;
        }
        if let Some(status) = exited() {
            if status.success() && answers() {
                return Started::Answers;
            }
            return Started::Exited(status);
        }
        if !pause(DAEMON_POLL) {
            return Started::StillStarting;
        }
    }
}

/// The line `daemonize` prints for `started`, naming the `state` folder or the `log`; `None`
/// when the server started or may still.
fn start_failure(started: Started, state: &Path, log: &Path) -> Option<String> {
    let Started::Exited(status) = started else {
        return None;
    };
    Some(if status.code() == Some(EXIT_STATE_IN_USE.into()) {
        format!("another server uses the state folder ({})", state.display())
    } else if status.success() {
        format!("the server exited without starting; see {}", log.display())
    } else {
        format!(
            "the server exited at start ({status}); see {}",
            log.display()
        )
    })
}

/// The foreground server's exit for `served`, as `main` would have it, except that a refusal
/// because another server uses the state folder is printed as `main` prints an error (it lands
/// in the log) and exits with [`EXIT_STATE_IN_USE`].
fn serve_exit(served: anyhow::Result<()>) -> anyhow::Result<ExitCode> {
    match served {
        Err(e) if state_in_use(&e) => {
            eprintln!("Error: {e:?}");
            Ok(ExitCode::from(EXIT_STATE_IN_USE))
        }
        served => served.map(|()| ExitCode::SUCCESS),
    }
}

/// Whether `e`'s chain holds [`PlatformError::StateInUse`].
fn state_in_use(e: &anyhow::Error) -> bool {
    e.chain().any(|cause| {
        matches!(
            cause.downcast_ref::<PlatformError>(),
            Some(PlatformError::StateInUse { .. })
        )
    })
}

/// Whether `JETTY_LATENCY_TRACE` turns the latency split trace on: only `1`.
fn latency_trace(value: Option<&str>) -> bool {
    value == Some("1")
}

/// What reaches the log: `level`, except the latency trace's target, which
/// reaches it at `info` when `latency_trace` is on and never otherwise.
fn log_filter(level: tracing::Level, latency_trace: bool) -> Targets {
    let trace = if latency_trace {
        LevelFilter::INFO
    } else {
        LevelFilter::OFF
    };
    Targets::new()
        .with_default(level)
        .with_target("jetty_latency", trace)
}

fn init_tracing(latency_trace: bool, log: &ForegroundLog<'_>) {
    let level = std::env::var("JETTY_LOG")
        .ok()
        .and_then(|v| v.parse::<tracing::Level>().ok())
        .unwrap_or(tracing::Level::INFO);
    let builder = tracing_subscriber::fmt()
        .with_max_level(LevelFilter::TRACE)
        .with_ansi(false)
        .with_thread_names(true);
    // Daemonized: through the size-capped writer. Otherwise (or if it cannot open): stderr.
    match run_log(log) {
        Some(log) => builder
            .with_writer(log)
            .finish()
            .with(log_filter(level, latency_trace))
            .init(),
        None => builder
            .with_writer(std::io::stderr)
            .finish()
            .with(log_filter(level, latency_trace))
            .init(),
    }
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

/// Sleeps `d`, cut short at `deadline`; `false` once `deadline` has passed.
fn pause_until(deadline: Instant, d: Duration) -> bool {
    let left = deadline.saturating_duration_since(Instant::now());
    if left.is_zero() {
        return false;
    }
    std::thread::sleep(d.min(left));
    true
}

/// Takes the server lock with `lock`. While another process holds it: if a
/// server `answers` on the socket, it is running, and `None` is returned at
/// once; if none answers, a server is finishing (it stops listening first and
/// lets go of the lock last), so the lock is tried again after a `pause`
/// that starts at [`LOCK_BACKOFF`] and doubles up to [`LOCK_BACKOFF_MAX`],
/// until `pause` says the wait is over (`None`).
///
/// # Errors
/// Any failure of `lock` other than [`PlatformError::AlreadyRunning`].
fn take_lock<L>(
    mut lock: impl FnMut() -> Result<L, PlatformError>,
    mut answers: impl FnMut() -> bool,
    mut pause: impl FnMut(Duration) -> bool,
) -> Result<Option<L>, PlatformError> {
    let mut backoff = LOCK_BACKOFF;
    let mut said = false;
    loop {
        match lock() {
            Ok(l) => return Ok(Some(l)),
            Err(PlatformError::AlreadyRunning { .. }) => {}
            Err(e) => return Err(e),
        }
        if answers() {
            tracing::info!("a server is already running; exiting");
            return Ok(None);
        }
        if !std::mem::replace(&mut said, true) {
            tracing::info!("a server is finishing; waiting for its lock");
        }
        if !pause(backoff) {
            tracing::warn!(wait = ?LOCK_WAIT, "the finishing server kept its lock; exiting");
            return Ok(None);
        }
        backoff = backoff.saturating_mul(2).min(LOCK_BACKOFF_MAX);
    }
}

/// Takes the state folder's lock, so two servers never write the same store files (#299).
///
/// # Errors
/// Another server holds it: this server refuses to start. Any other failure is logged and the
/// server runs without the lock, as its stores could not write to such a folder either.
fn take_state_lock(state: &Path) -> anyhow::Result<Option<StateLock>> {
    match lock_state(state) {
        Ok(lock) => Ok(Some(lock)),
        Err(e @ PlatformError::StateInUse { .. }) => {
            tracing::error!(error = %e, "refusing to start");
            Err(e).context("refusing to start")
        }
        Err(e) => {
            tracing::warn!(error = %e, "running without the state folder's lock");
            Ok(None)
        }
    }
}

fn serve(log: &ForegroundLog<'_>) -> anyhow::Result<()> {
    let latency_trace = latency_trace(std::env::var("JETTY_LATENCY_TRACE").ok().as_deref());
    init_tracing(latency_trace, log);
    // Installed before the socket exists, so any client that can reach this
    // server can rely on SIGTERM being a graceful quit. The signals thread
    // only sends: the router ends everything on its own thread. A second
    // SIGINT or SIGTERM exits at once, so a wedged router cannot make the
    // server unstoppable; SIGHUP never counts as that second signal.
    let (shutdown_tx, shutdown) = crossbeam_channel::bounded(1);
    if let Err(e) = spawn_signal_thread(shutdown_tx) {
        tracing::warn!(error = %e, "SIGTERM will end the server without recording sessions");
    }
    let loaded = jetty_config::load(&config_path(), &jetty_config::Settings::default());
    warn_settings_errors(&loaded.errors);
    let settings = loaded.settings;
    let (shell, fallback_shells) = shell_choice(
        settings.shell.clone(),
        jetty_platform::login_shell(),
        std::env::var("SHELL").ok(),
    );
    let dir = runtime_dir().context("runtime directory")?;
    // The lock comes first: bind and listen are separate steps, so a second
    // server starting at the same moment could otherwise take the socket.
    let socket = socket_path_in(&dir);
    let lock_deadline = Instant::now() + LOCK_WAIT;
    let lock = take_lock(
        || lock_server(&dir),
        || connect_at(&socket).is_ok(),
        |d| pause_until(lock_deadline, d),
    )
    .context("take the server lock")?;
    let Some(_lock) = lock else {
        return Ok(());
    };
    // Before the listener, so no client reaches a server that will not run. Taken after the server
    // lock, so dropped before it: a server waiting for a finishing one's server lock finds the
    // state folder free.
    let state = state_dir();
    let _state_lock = take_state_lock(&state)?;
    let listener = match listen_at(&socket) {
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
    // After the lock and the main socket: a second server has exited by now,
    // so it never takes the hook socket. The router holds the host; it stops
    // when the last handle goes, after the router.
    let agent_events = AgentEvents::default();
    let (agents, hook_socket) = start_agents(&dir, &state, &agent_events);
    // After the lock and the listener: a second server has exited before it watches. Kept until the
    // server returns; without it the server runs on the settings it started with.
    let (live_tx, live) = crossbeam_channel::unbounded();
    let _watcher = jetty_config::watch(&config_path(), settings.clone(), forward_reloads(live_tx))
        .inspect_err(|e| tracing::warn!(error = %e, "settings will not follow the file"))
        .ok();
    tracing::info!(shell = ?shell, pid = std::process::id(), "server starting");
    run_with_shutdown(
        listener,
        ServerConfig {
            shell,
            fallback_shells,
            scrollback: settings.scrollback_lines,
            kitty_keyboard: settings.keyboard.kitty_protocol,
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
            agents,
            agent_events,
            hook_socket,
            helper: tray_launcher(std::env::var("JETTY_TRAY").ok().as_deref()),
            latency_trace,
            live,
            helper_wanted: settings.notifications.enabled || settings.tray.enabled,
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
    use jetty_agents::HOOK_LINE_MAX;
    use jetty_core::AgentIntegration;
    use std::cell::{Cell, RefCell};
    use std::io::{BufRead, BufReader, Cursor};

    #[test]
    fn the_tray_command_gets_the_session_bus_when_there_is_one() {
        let command = tray_command(
            PathBuf::from("jetty-tray"),
            Some("unix:path=/run/user/1000/bus"),
        );
        let envs: Vec<_> = command.get_envs().collect();
        assert_eq!(
            envs,
            [(
                std::ffi::OsStr::new("DBUS_SESSION_BUS_ADDRESS"),
                Some(std::ffi::OsStr::new("unix:path=/run/user/1000/bus"))
            )]
        );
    }

    #[test]
    fn the_tray_command_leaves_the_inherited_environment_alone_without_one() {
        let command = tray_command(PathBuf::from("jetty-tray"), None);
        assert_eq!(command.get_envs().count(), 0, "nothing set or removed");
    }

    #[test]
    fn live_settings_maps_every_field() {
        let mut s = jetty_config::Settings::default();
        s.shell = Some(vec!["/bin/zsh".into(), "-l".into()]);
        s.scrollback_lines = 321;
        s.keyboard.kitty_protocol = false;
        s.shell_integration.enabled = false;
        s.status.long_running_secs = 3;
        s.status.quiet_after_secs = 4;
        s.status.busy_min_secs = 5;
        s.notifications.enabled = false;
        s.tray.enabled = false;
        let live = live_settings(&s);
        assert_eq!(live.shell, vec!["/bin/zsh".to_owned(), "-l".to_owned()]);
        assert!(!live.fallback_shells.contains(&live.shell));
        assert!(live.fallback_shells.contains(&vec!["/bin/sh".to_owned()]));
        assert_eq!(live.scrollback, 321);
        assert!(!live.kitty_keyboard);
        assert!(!live.shell_integration);
        assert_eq!(live.status, status_thresholds(&s.status));
        assert_eq!(live.status.long_running, Duration::from_secs(3));
        assert!(!live.helper_wanted);
        // Either switch keeps the helper wanted.
        s.tray.enabled = true;
        assert!(live_settings(&s).helper_wanted);
        s.tray.enabled = false;
        s.notifications.enabled = true;
        assert!(live_settings(&s).helper_wanted);
    }

    #[test]
    fn a_bad_key_keeps_the_running_value() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("config.toml");
        let mut running = jetty_config::Settings::default();
        running.shell = Some(vec!["/bin/zsh".into()]);
        let (tx, rx) = crossbeam_channel::unbounded();
        let on_change = forward_reloads(tx);
        // A bad `shell` costs only itself: the rest applies.
        std::fs::write(&path, "shell = []\nscrollback_lines = 99\n").expect("write");
        on_change(jetty_config::load(&path, &running));
        let live = rx.try_recv().expect("a reload with an error still applies");
        assert_eq!(live.scrollback, 99, "the good key applies");
        assert_eq!(
            live.shell,
            vec!["/bin/zsh".to_owned()],
            "the running shell stays"
        );
        // A file that is not TOML changes nothing.
        std::fs::write(&path, "scrollback_lines = \n").expect("write");
        on_change(jetty_config::load(&path, &running));
        let live = rx.try_recv().expect("a reload");
        assert_eq!(live.scrollback, running.scrollback_lines);
        assert_eq!(live.shell, vec!["/bin/zsh".to_owned()]);
    }

    #[test]
    fn second_signal_rules() {
        assert_eq!(on_signal(false, Sig::Hup), SigAction::Quit);
        assert_eq!(on_signal(true, Sig::Hup), SigAction::Ignore);
        assert_eq!(on_signal(true, Sig::Int), SigAction::Exit(130));
        assert_eq!(on_signal(true, Sig::Term), SigAction::Exit(143));
        assert_eq!(on_signal(false, Sig::Term), SigAction::Quit);
    }

    const PAYLOAD: &str =
        r#"{"hook_event_name":"SessionStart","session_id":"s-1","tool_response":"dropped"}"#;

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
    }

    #[test]
    fn only_jetty_latency_trace_1_turns_the_trace_on() {
        assert!(latency_trace(Some("1")));
        for off in [None, Some(""), Some("0"), Some("true"), Some(" 1")] {
            assert!(!latency_trace(off), "{off:?}");
        }
    }

    /// Review focus 10: the trace's target reaches the log only when the trace
    /// is on, whatever `JETTY_LOG` says.
    #[test]
    fn the_trace_reaches_the_log_only_when_asked() {
        use tracing::Level;
        for level in [Level::ERROR, Level::WARN, Level::INFO, Level::TRACE] {
            assert!(log_filter(level, true).would_enable("jetty_latency", &Level::INFO));
            assert!(!log_filter(level, false).would_enable("jetty_latency", &Level::INFO));
        }
        let filter = log_filter(Level::WARN, true);
        assert!(filter.would_enable("jetty_server", &Level::WARN));
        assert!(!filter.would_enable("jetty_server", &Level::INFO));
    }

    #[test]
    fn jetty_tray_0_disables_the_helper() {
        assert!(helper_enabled(None));
        assert!(helper_enabled(Some("1")));
        assert!(helper_enabled(Some("")));
        assert!(!helper_enabled(Some("0")));
        assert!(!helper_enabled(Some(" 0 ")));
        assert!(!helper_enabled(Some("false")));
        assert!(!helper_enabled(Some("OFF")));
    }

    /// m32: a hook socket that cannot be bound leaves the agent host running
    /// without one (transcripts still feed the activity) instead of no agent
    /// features at all.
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
        let (_host, socket) = start_host(&unbindable, start).expect("a host without the socket");
        assert_eq!(socket, None, "no socket for the terminals' environment");
        let good = dir.path().join(HOOK_SOCKET);
        let (_host, socket) = start_host(&good, start).expect("a host");
        assert_eq!(socket.as_deref(), good.to_str());
    }

    /// The adapters the server registers, with a Claude config folder that need not exist.
    fn registered() -> Vec<Arc<dyn AgentAdapter>> {
        registered_adapters(Some(ClaudeConfig {
            config_dir: PathBuf::from("/no/such/.claude"),
            hook_command: vec!["/opt/jetty/jetty-server".into(), "hook".into()],
        }))
    }

    /// The agent ids `profiles` name that none of `adapters` has.
    fn unregistered_agents(
        profiles: &[jetty_config::Profile],
        adapters: &[Arc<dyn AgentAdapter>],
    ) -> Vec<String> {
        let ids: Vec<String> = adapters.iter().map(|a| a.id().to_string()).collect();
        profiles
            .iter()
            .filter_map(|p| p.agent.clone())
            .filter(|agent| !ids.contains(agent))
            .collect()
    }

    #[test]
    fn default_agent_profiles_name_registered_adapters() {
        let profiles = jetty_config::default_profiles();
        assert!(
            profiles.iter().any(|p| p.agent.is_some()),
            "no agent profile to check"
        );
        assert_eq!(
            unregistered_agents(&profiles, &registered()),
            Vec::<String>::new()
        );
    }

    /// A profile that names no agent needs no adapter; one that names an absent adapter is found.
    #[test]
    fn unregistered_agents_ignores_profiles_without_one() {
        let mut none = jetty_config::Profile::default();
        none.name = "plain".into();
        let mut gone = jetty_config::Profile::default();
        gone.name = "gone".into();
        gone.agent = Some("no-such-agent".into());
        assert_eq!(
            unregistered_agents(&[none, gone], &registered()),
            ["no-such-agent"]
        );
    }

    /// With no `HOME` there is no Claude Code adapter; the generic one is still registered, last.
    #[test]
    fn no_home_registers_only_the_generic_adapter() {
        let adapters = registered_adapters(None);
        let ids: Vec<String> = adapters.iter().map(|a| a.id().to_string()).collect();
        assert_eq!(ids, ["generic"]);
        let registered = registered()
            .iter()
            .map(|a| a.id().to_string())
            .collect::<Vec<_>>();
        assert_eq!(registered, ["claude-code", "generic"]);
    }

    /// Runs the hook client for `adapter` (none: a bare `hook`) over `adapters`, as terminal 5.
    fn hook(
        adapters: Vec<Arc<dyn AgentAdapter>>,
        adapter: Option<&str>,
        stdin: &str,
        socket: &Path,
    ) -> ExitCode {
        hook_client(
            Cursor::new(stdin.as_bytes().to_vec()),
            adapter,
            move || adapters,
            Some("5".into()),
            Some(socket.as_os_str().to_owned()),
        )
    }

    /// The next line the hook socket receives.
    fn next_line(listener: &jetty_platform::Listener) -> String {
        let stream = jetty_platform::accept(listener).unwrap();
        let mut line = String::new();
        BufReader::new(&stream).read_line(&mut line).unwrap();
        line
    }

    /// Asserts the hook client sent nothing before this: a bare hook sent now is the next line.
    fn assert_sent_nothing(listener: &jetty_platform::Listener, socket: &Path) {
        assert_eq!(hook(registered(), None, PAYLOAD, socket), ExitCode::SUCCESS);
        assert_eq!(
            next_line(listener),
            REDUCED_LINE,
            "an earlier line was sent"
        );
    }

    const REDUCED_LINE: &str = "{\"terminal\":5,\"adapter\":\"claude-code\",\"event\":{\"hook_event_name\":\"SessionStart\",\"session_id\":\"s-1\"}}\n";

    /// A test adapter whose integration reduces every hook to `{"by":"<id>"}`, or panics.
    struct Named {
        id: &'static str,
        panics: bool,
    }

    struct Silent;

    impl jetty_core::AgentMonitor for Silent {
        fn handle(&mut self, _: jetty_core::AgentInput) -> Vec<jetty_core::AgentOutput> {
            Vec::new()
        }
    }

    impl AgentAdapter for Named {
        fn id(&self) -> AdapterId {
            AdapterId::new(self.id).unwrap()
        }
        fn display_name(&self) -> String {
            self.id.to_owned()
        }
        fn detect(&self, _: &jetty_core::DetectContext) -> jetty_core::Detection {
            jetty_core::Detection::No
        }
        fn monitor(
            &self,
            _: jetty_core::MonitorContext,
        ) -> (
            Box<dyn jetty_core::AgentMonitor>,
            Vec<jetty_core::AgentOutput>,
        ) {
            (Box::new(Silent), Vec::new())
        }
        fn integration(&self) -> Option<&dyn AgentIntegration> {
            Some(self)
        }
    }

    impl AgentIntegration for Named {
        fn global_integration(&self) -> Option<jetty_core::GlobalIntegration> {
            None
        }
        fn integration_present(&self, _: Option<&[u8]>) -> bool {
            false
        }
        fn apply_integration(
            &self,
            _: Option<&[u8]>,
        ) -> Result<Vec<u8>, jetty_core::IntegrationError> {
            Err(jetty_core::IntegrationError::Unsupported("test".into()))
        }
        fn reduce_hook(&self, _: &[u8]) -> Option<Vec<u8>> {
            assert!(!self.panics, "a panicking reduce_hook");
            Some(format!("{{\"by\":\"{}\"}}", self.id).into_bytes())
        }
    }

    #[test]
    fn hook_client_exits_zero_without_env() {
        let started = Instant::now();
        assert_eq!(
            hook_client(
                Cursor::new(PAYLOAD.as_bytes().to_vec()),
                None,
                registered,
                None,
                None
            ),
            ExitCode::SUCCESS
        );
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("hooks.sock").into_os_string();
        // No server listening, a bad terminal id, or a payload that is not JSON: still 0.
        for (terminal, socket, stdin) in [
            (Some("5"), Some(missing.clone()), PAYLOAD),
            (Some("x"), Some(missing.clone()), PAYLOAD),
            (Some("5"), None, PAYLOAD),
            (Some("5"), Some(missing.clone()), "not json"),
        ] {
            assert_eq!(
                hook_client(
                    Cursor::new(stdin.as_bytes().to_vec()),
                    None,
                    registered,
                    terminal.map(Into::into),
                    socket
                ),
                ExitCode::SUCCESS
            );
        }
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn hook_client_sends_one_reduced_line() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("hooks.sock");
        let listener = listen_at(&path).unwrap();
        assert_eq!(
            hook(registered(), Some("claude-code"), PAYLOAD, &path),
            ExitCode::SUCCESS
        );
        assert_eq!(next_line(&listener), REDUCED_LINE);
    }

    /// The line names the adapter the argument names, and carries that adapter's reduction.
    #[test]
    fn hook_client_sends_the_adapter_id() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("hooks.sock");
        let listener = listen_at(&path).unwrap();
        let mut adapters = registered();
        adapters.push(Arc::new(Named {
            id: "other",
            panics: false,
        }));
        assert_eq!(
            hook(adapters, Some("other"), PAYLOAD, &path),
            ExitCode::SUCCESS
        );
        assert_eq!(
            next_line(&listener),
            "{\"terminal\":5,\"adapter\":\"other\",\"event\":{\"by\":\"other\"}}\n"
        );
    }

    /// A global hook installed before hook commands named their adapter runs a bare `hook`.
    #[test]
    fn bare_hook_means_claude_code() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("hooks.sock");
        let listener = listen_at(&path).unwrap();
        assert_eq!(hook(registered(), None, PAYLOAD, &path), ExitCode::SUCCESS);
        assert_eq!(next_line(&listener), REDUCED_LINE);
    }

    #[test]
    fn hook_for_an_unknown_adapter_sends_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("hooks.sock");
        let listener = listen_at(&path).unwrap();
        // Unknown; not a valid id; registered but with no integration (no hooks to reduce).
        for id in ["nobody", "Claude", "", "a b", "generic"] {
            assert_eq!(
                hook(registered(), Some(id), PAYLOAD, &path),
                ExitCode::SUCCESS,
                "{id:?}"
            );
        }
        assert_sent_nothing(&listener, &path);
    }

    #[test]
    fn hook_client_survives_a_panicking_adapter() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("hooks.sock");
        let listener = listen_at(&path).unwrap();
        let adapters: Vec<Arc<dyn AgentAdapter>> = vec![Arc::new(Named {
            id: "panicky",
            panics: true,
        })];
        assert_eq!(
            hook(adapters, Some("panicky"), PAYLOAD, &path),
            ExitCode::SUCCESS
        );
        assert_sent_nothing(&listener, &path);
    }

    /// The adapter list is built under the same guard: a panic while building it
    /// (an adapter's constructor) also exits 0 and sends nothing.
    #[test]
    fn hook_client_survives_a_panic_building_the_adapters() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("hooks.sock");
        let listener = listen_at(&path).unwrap();
        let exit = hook_client(
            Cursor::new(PAYLOAD.as_bytes().to_vec()),
            None,
            || -> Vec<Arc<dyn AgentAdapter>> { panic!("a panicking adapter constructor") },
            Some("5".into()),
            Some(path.as_os_str().to_owned()),
        );
        assert_eq!(exit, ExitCode::SUCCESS);
        assert_sent_nothing(&listener, &path);
    }

    /// The id is part of the line's size: an event that would fit only without it is dropped
    /// whole, never cut.
    #[test]
    fn an_event_that_fits_only_without_the_id_is_dropped_whole() {
        // The JSON text of `n` U+0001 characters: each is escaped again, to 6 bytes, when
        // reduced.
        let ctrl = |n: usize| "\\u0001".repeat(n);
        let payload = |pad: usize| {
            format!(
                r#"{{"hook_event_name":"Stop","cwd":"{c}","source":"{c}","reason":"{c}","tool_name":"{c}","notification_type":"{c}","message":"{m}","session_id":"{p}"}}"#,
                c = ctrl(2048),
                m = ctrl(500),
                p = "a".repeat(pad),
            )
        };
        let adapters = registered();
        let claude = adapters
            .iter()
            .find(|a| a.id() == AdapterId::new(CLAUDE_CODE_ID).expect("adapter id"))
            .unwrap();
        let reduced = |pad: usize| {
            claude
                .integration()
                .unwrap()
                .reduce_hook(payload(pad).as_bytes())
                .unwrap()
                .len()
        };
        // The event that makes the line without the id exactly the longest the socket takes.
        let fits_without_id = HOOK_LINE_MAX + 1 - "{\"terminal\":5,\"event\":".len() - "}\n".len();
        let pad = fits_without_id - reduced(0);
        assert!(pad <= 2048, "{pad}");
        assert_eq!(reduced(pad), fits_without_id);

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("hooks.sock");
        let listener = listen_at(&path).unwrap();
        assert_eq!(
            hook(registered(), None, &payload(pad), &path),
            ExitCode::SUCCESS
        );
        assert_sent_nothing(&listener, &path);
        // One byte less and it fits with the id.
        let shorter = HOOK_LINE_MAX + 1
            - "{\"terminal\":5,\"adapter\":\"claude-code\",\"event\":".len()
            - "}\n".len();
        let pad = shorter - reduced(0);
        assert_eq!(
            hook(registered(), None, &payload(pad), &path),
            ExitCode::SUCCESS
        );
        assert_eq!(next_line(&listener).len(), HOOK_LINE_MAX + 1);
    }

    fn mode_of(p: &Path) -> u32 {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::metadata(p).unwrap().permissions().mode() & 0o777
    }

    #[test]
    fn writes_under_the_run_cap_never_rotate() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("server.log");
        let log = RotatingLog::open(path.clone(), 10, Box::new(|_| Ok(()))).unwrap();
        (&log).write_all(b"12345").unwrap();
        (&log).write_all(b"67890").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"1234567890");
        assert!(!dir.path().join("server.log.1").exists());
    }

    #[test]
    fn a_write_past_the_run_cap_rotates_once_then_again_replacing_the_old() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("server.log");
        let old = dir.path().join("server.log.1");
        let log = RotatingLog::open(path.clone(), 10, Box::new(|_| Ok(()))).unwrap();
        (&log).write_all(b"aaaaaaaa").unwrap();
        (&log).write_all(b"bbbb").unwrap();
        assert_eq!(std::fs::read(&old).unwrap(), b"aaaaaaaa");
        assert_eq!(std::fs::read(&path).unwrap(), b"bbbb");
        assert_eq!(mode_of(&path), 0o600);

        (&log).write_all(b"cccccccc").unwrap();
        assert_eq!(std::fs::read(&old).unwrap(), b"bbbb");
        assert_eq!(std::fs::read(&path).unwrap(), b"cccccccc");
        assert_eq!(mode_of(&path), 0o600);
    }

    #[test]
    fn a_failed_run_rotation_keeps_appending_and_does_not_panic() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("server.log");
        let old = dir.path().join("server.log.1");
        std::fs::create_dir(&old).unwrap();
        std::fs::write(old.join("f"), b"x").unwrap();
        let log = RotatingLog::open(path.clone(), 10, Box::new(|_| Ok(()))).unwrap();
        (&log).write_all(b"aaaaaaaa").unwrap();
        (&log).write_all(b"bbbb").unwrap();
        (&log).write_all(b"cc").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"aaaaaaaabbbbcc");
        assert!(old.join("f").exists());
    }

    #[test]
    fn a_log_moved_away_is_not_replaced_and_a_new_one_is_started() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("server.log");
        let moved = dir.path().join("moved.log");
        let log = RotatingLog::open(path.clone(), 10, Box::new(|_| Ok(()))).unwrap();
        (&log).write_all(b"aaaaaaaa").unwrap();
        std::fs::rename(&path, &moved).unwrap();
        (&log).write_all(b"bbbb").unwrap();
        assert_eq!(std::fs::read(&moved).unwrap(), b"aaaaaaaa");
        assert_eq!(std::fs::read(&path).unwrap(), b"bbbb");
        assert_eq!(mode_of(&path), 0o600);
        assert!(!dir.path().join("server.log.1").exists());
    }

    #[test]
    fn a_rotation_whose_reopen_failed_reopens_at_the_next_one() {
        // The state a rename that succeeded and a reopen that failed leave: the held file is
        // `<path>.1` and `path` is gone.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("server.log");
        let old = dir.path().join("server.log.1");
        let log = RotatingLog::open(path.clone(), 10, Box::new(|_| Ok(()))).unwrap();
        (&log).write_all(b"aaaaaaaa").unwrap();
        std::fs::rename(&path, &old).unwrap();
        (&log).write_all(b"bbbb").unwrap();
        assert_eq!(std::fs::read(&old).unwrap(), b"aaaaaaaa");
        assert_eq!(std::fs::read(&path).unwrap(), b"bbbb");
        // Capped again from here: the next rotation moves the new log over `.1`.
        (&log).write_all(b"cccccccc").unwrap();
        assert_eq!(std::fs::read(&old).unwrap(), b"bbbb");
        assert_eq!(std::fs::read(&path).unwrap(), b"cccccccc");
    }

    /// The (device, inode) of each file a [`recording_follow`] was given, in order.
    type Seen = Arc<Mutex<Vec<(u64, u64)>>>;

    /// A [`Follow`] that records the (device, inode) of each file it is given, and fails with
    /// `fail` when set.
    fn recording_follow(fail: Option<&'static str>) -> (Follow, Seen) {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let record = Arc::clone(&seen);
        let follow: Follow = Box::new(move |file: &File| {
            let m = file.metadata()?;
            record.lock().unwrap().push((m.dev(), m.ino()));
            fail.map_or(Ok(()), |e| Err(std::io::Error::other(e)))
        });
        (follow, seen)
    }

    fn identity(p: &Path) -> (u64, u64) {
        let m = std::fs::metadata(p).unwrap();
        (m.dev(), m.ino())
    }

    #[test]
    fn each_rotation_points_stdout_and_stderr_at_the_new_log() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("server.log");
        let (follow, seen) = recording_follow(None);
        let log = RotatingLog::open(path.clone(), 10, follow).unwrap();
        (&log).write_all(b"aaaaaaaa").unwrap();
        assert!(seen.lock().unwrap().is_empty(), "not before a rotation");
        (&log).write_all(b"bbbb").unwrap();
        assert_eq!(*seen.lock().unwrap(), [identity(&path)]);
        (&log).write_all(b"cccccccc").unwrap();
        let first = seen.lock().unwrap()[0];
        assert_eq!(*seen.lock().unwrap(), [first, identity(&path)]);
        assert_ne!(first, identity(&path));
    }

    #[test]
    fn a_rotation_that_keeps_the_held_file_leaves_stdout_and_stderr_alone() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("server.log");
        std::fs::create_dir(dir.path().join("server.log.1")).unwrap();
        std::fs::write(dir.path().join("server.log.1").join("f"), b"x").unwrap();
        let (follow, seen) = recording_follow(None);
        let log = RotatingLog::open(path.clone(), 10, follow).unwrap();
        (&log).write_all(b"aaaaaaaa").unwrap();
        (&log).write_all(b"bbbb").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"aaaaaaaabbbb");
        assert!(seen.lock().unwrap().is_empty());
    }

    #[test]
    fn a_log_moved_away_points_stdout_and_stderr_at_the_new_one() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("server.log");
        let (follow, seen) = recording_follow(None);
        let log = RotatingLog::open(path.clone(), 10, follow).unwrap();
        (&log).write_all(b"aaaaaaaa").unwrap();
        std::fs::rename(&path, dir.path().join("moved.log")).unwrap();
        (&log).write_all(b"bbbb").unwrap();
        assert_eq!(*seen.lock().unwrap(), [identity(&path)]);
    }

    #[test]
    fn stdout_and_stderr_that_cannot_follow_are_reported_in_the_new_log() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("server.log");
        let (follow, seen) = recording_follow(Some("no dup2"));
        let log = RotatingLog::open(path.clone(), 100, follow).unwrap();
        (&log).write_all(&[b'a'; 90]).unwrap();
        (&log).write_all(b"bbbbbbbbbbbbbbbbbbbb").unwrap();
        assert_eq!(seen.lock().unwrap().len(), 1);
        let new = std::fs::read_to_string(&path).unwrap();
        assert_eq!(
            new,
            "jetty-server: stderr still goes to the old log: no dup2\nbbbbbbbbbbbbbbbbbbbb"
        );
    }

    #[test]
    fn a_log_another_start_rotated_is_not_replaced_by_the_new_one() {
        // Another `jetty-server` start moved this run's log to `.1` and created a new one.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("server.log");
        let old = dir.path().join("server.log.1");
        let log = RotatingLog::open(path.clone(), 10, Box::new(|_| Ok(()))).unwrap();
        (&log).write_all(b"aaaaaaaa").unwrap();
        std::fs::rename(&path, &old).unwrap();
        drop(open_append(&path).unwrap());
        std::fs::write(&path, b"new").unwrap();
        (&log).write_all(b"bbbb").unwrap();
        assert_eq!(std::fs::read(&old).unwrap(), b"aaaaaaaa");
        assert_eq!(std::fs::read(&path).unwrap(), b"newbbbb");
    }

    #[test]
    fn the_log_argument_selects_the_rotating_writer_and_its_absence_stderr() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("server.log");
        let a = |v: &[&str]| v.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        assert_eq!(
            parse_foreground(&a(&["--foreground"])),
            Some(ForegroundLog::Stderr)
        );
        let with = a(&["--foreground", "--log", path.to_str().unwrap()]);
        assert_eq!(
            parse_foreground(&with),
            Some(ForegroundLog::File(path.as_path()))
        );
        assert!(run_log(&ForegroundLog::File(&path)).is_some());
        assert!(run_log(&ForegroundLog::Stderr).is_none());
        // A log that cannot be opened falls back to stderr.
        assert!(
            run_log(&ForegroundLog::File(
                &dir.path().join("no/such/dir/server.log")
            ))
            .is_none()
        );
    }

    #[test]
    fn the_daemonized_command_line_parses_as_a_foreground_run() {
        use std::os::unix::ffi::OsStrExt as _;
        // What `main` sees: `std::env::args` would panic on an argument that is not UTF-8.
        let strings = |args: Vec<OsString>| {
            args.into_iter()
                .map(|a| a.into_string().unwrap())
                .collect::<Vec<_>>()
        };
        let log = Path::new("/state/jetty/server.log");
        let args = strings(child_args(log));
        assert_eq!(parse_foreground(&args), Some(ForegroundLog::File(log)));
        // A log path that is not UTF-8 is not passed: the child logs to its stderr, the log.
        let odd = Path::new(std::ffi::OsStr::from_bytes(b"/state/\xff/server.log"));
        let args = strings(child_args(odd));
        assert_eq!(parse_foreground(&args), Some(ForegroundLog::Stderr));
        // The argument is hidden.
        assert!(!USAGE.contains(LOG_ARG));
    }

    #[test]
    fn a_log_argument_without_a_path_or_with_extras_is_refused() {
        let a = |v: &[&str]| v.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        assert_eq!(parse_foreground(&a(&["--foreground", "--log"])), None);
        assert_eq!(parse_foreground(&a(&["--foreground", "--lg", "x"])), None);
        assert_eq!(
            parse_foreground(&a(&["--foreground", "--log", "x", "y"])),
            None
        );
        assert_eq!(parse_foreground(&a(&["--foreground", "x"])), None);
    }

    #[test]
    fn a_large_log_is_rotated_at_start() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("server.log");
        let old = dir.path().join("server.log.1");
        let big = |extra: u64| vec![b'x'; usize::try_from(LOG_MAX + extra).unwrap()];
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;

        // No log yet: it is created, private, and nothing is rotated.
        drop(open_log(&log, &mut |_| {}).unwrap());
        assert_eq!(mode(&log), 0o600);
        assert!(!old.exists());

        // Exactly at the limit: kept and appended to.
        std::fs::write(&log, big(0)).unwrap();
        drop(open_log(&log, &mut |_| {}).unwrap());
        assert_eq!(std::fs::metadata(&log).unwrap().len(), LOG_MAX);
        assert!(!old.exists());

        // One byte over, with an older generation there: rotated, the old one replaced.
        std::fs::write(&old, b"older").unwrap();
        std::fs::write(&log, big(1)).unwrap();
        drop(open_log(&log, &mut |_| {}).unwrap());
        assert_eq!(std::fs::metadata(&old).unwrap().len(), LOG_MAX + 1);
        assert_eq!(std::fs::metadata(&log).unwrap().len(), 0);
        assert_eq!(mode(&log), 0o600);
    }

    #[test]
    fn a_failed_rotation_is_an_error_and_the_log_is_still_appended_to() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("server.log");
        // The next generation is a non-empty directory, so the rename fails.
        let old = dir.path().join("server.log.1");
        std::fs::create_dir(&old).unwrap();
        std::fs::write(old.join("f"), b"x").unwrap();
        std::fs::write(&log, vec![b'x'; usize::try_from(LOG_MAX + 1).unwrap()]).unwrap();
        assert!(rotate_log(&log).is_err());
        let mut warnings = Vec::new();
        drop(open_log(&log, &mut |w| warnings.push(w)).unwrap());
        assert_eq!(std::fs::metadata(&log).unwrap().len(), LOG_MAX + 1);
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(
            warnings[0].starts_with("jetty-server: ") && warnings[0].contains("not rotated"),
            "{warnings:?}"
        );
        assert!(
            warnings[0].contains(&log.display().to_string()),
            "{warnings:?}"
        );
    }

    #[test]
    fn a_log_that_is_a_directory_is_not_rotated() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("server.log");
        std::fs::create_dir(&log).unwrap();
        assert!(rotate_log(&log).is_ok());
        assert!(log.is_dir());
    }

    #[test]
    fn a_log_that_cannot_be_opened_does_not_stop_the_start() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("server.log");
        std::fs::create_dir(&log).unwrap();
        assert!(open_log(&log, &mut |_| {}).is_err());
        // The server's output goes to /dev/null instead, with one warning, and the start goes on.
        let mut warnings = Vec::new();
        let _ = server_stdio_with(&log, &mut |w| warnings.push(w), File::try_clone);
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(warnings[0].starts_with("jetty-server: no log, output discarded: "));
        assert!(warnings[0].contains("open log"), "{warnings:?}");
        let ok = dir.path().join("ok.log");
        let mut quiet = Vec::new();
        let _ = server_stdio_with(&ok, &mut |w| quiet.push(w), File::try_clone);
        assert!(quiet.is_empty(), "{quiet:?}");
        assert!(ok.is_file());
    }

    #[test]
    fn a_log_handle_that_cannot_be_duplicated_does_not_stop_the_start() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("server.log");
        let mut warnings = Vec::new();
        let _ = server_stdio_with(&log, &mut |w| warnings.push(w), |_| {
            Err(std::io::Error::other("no handles left"))
        });
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(warnings[0].contains("duplicate log handle"), "{warnings:?}");
        assert!(warnings[0].contains("no handles left"), "{warnings:?}");
    }

    fn taken() -> PlatformError {
        PlatformError::AlreadyRunning {
            path: PathBuf::from("server.lock"),
        }
    }

    #[test]
    fn a_running_server_is_left_alone_at_once() {
        let tries = Cell::new(0);
        let got = take_lock(
            || {
                tries.set(tries.get() + 1);
                Err::<(), _>(taken())
            },
            || true,
            |_| panic!("no wait while a server answers"),
        )
        .unwrap();
        assert_eq!(got, None);
        assert_eq!(tries.get(), 1);
    }

    #[test]
    fn a_finishing_server_is_waited_for_with_backoff() {
        let tries = Cell::new(0);
        let pauses = RefCell::new(Vec::new());
        let got = take_lock(
            || {
                tries.set(tries.get() + 1);
                if tries.get() < 4 { Err(taken()) } else { Ok(7) }
            },
            || false,
            |d| {
                pauses.borrow_mut().push(d);
                true
            },
        )
        .unwrap();
        assert_eq!(got, Some(7));
        assert_eq!(
            *pauses.borrow(),
            vec![LOCK_BACKOFF, LOCK_BACKOFF * 2, LOCK_BACKOFF * 4]
        );
    }

    #[test]
    fn a_server_that_never_finishes_is_given_up_on() {
        let pauses = RefCell::new(Vec::new());
        let got = take_lock(
            || Err::<(), _>(taken()),
            || false,
            |d| {
                pauses.borrow_mut().push(d);
                pauses.borrow().len() < 20
            },
        )
        .unwrap();
        assert_eq!(got, None);
        let pauses = pauses.borrow();
        assert_eq!(pauses.len(), 20, "tried until the wait was over");
        assert_eq!(pauses.iter().max(), Some(&LOCK_BACKOFF_MAX));
    }

    #[test]
    fn a_server_that_starts_answering_is_left_alone() {
        let asked = Cell::new(0);
        let got = take_lock(
            || Err::<(), _>(taken()),
            || {
                asked.set(asked.get() + 1);
                asked.get() > 2
            },
            |_| true,
        )
        .unwrap();
        assert_eq!(got, None);
        assert_eq!(asked.get(), 3);
    }

    #[test]
    fn a_lock_that_fails_otherwise_is_an_error() {
        let got = take_lock(
            || {
                Err::<(), _>(PlatformError::Io {
                    context: "lock",
                    path: PathBuf::from("server.lock"),
                    source: std::io::Error::other("injected"),
                })
            },
            || panic!("no probe after a failed lock"),
            |_| panic!("no wait after a failed lock"),
        );
        assert!(matches!(got, Err(PlatformError::Io { .. })));
    }

    fn exit_code(code: i32) -> ExitStatus {
        use std::os::unix::process::ExitStatusExt as _;
        ExitStatus::from_raw(code << 8)
    }

    #[test]
    fn a_server_that_answers_has_started() {
        let asked = Cell::new(0);
        let got = wait_for_start(
            || {
                asked.set(asked.get() + 1);
                asked.get() > 2
            },
            || None,
            |d| {
                assert_eq!(d, DAEMON_POLL);
                true
            },
        );
        assert_eq!(got, Started::Answers);
        assert_eq!(asked.get(), 3);
    }

    #[test]
    fn a_server_that_exits_first_is_reported_with_its_status() {
        let polls = Cell::new(0);
        let got = wait_for_start(
            || false,
            || {
                polls.set(polls.get() + 1);
                (polls.get() > 1).then(|| exit_code(EXIT_STATE_IN_USE.into()))
            },
            |_| true,
        );
        assert_eq!(got, Started::Exited(exit_code(EXIT_STATE_IN_USE.into())));
        let got = wait_for_start(|| false, || Some(exit_code(1)), |_| panic!("no wait"));
        assert_eq!(got, Started::Exited(exit_code(1)));
    }

    #[test]
    fn a_server_that_steps_aside_for_one_now_answering_has_started() {
        let asked = Cell::new(0);
        let got = wait_for_start(
            || {
                asked.set(asked.get() + 1);
                asked.get() > 1
            },
            || Some(exit_code(0)),
            |_| panic!("no wait"),
        );
        assert_eq!(got, Started::Answers);
        assert_eq!(asked.get(), 2, "asked once more after the exit");
        let got = wait_for_start(|| false, || Some(exit_code(0)), |_| panic!("no wait"));
        assert_eq!(got, Started::Exited(exit_code(0)));
    }

    #[test]
    fn a_server_still_starting_when_the_wait_ends_is_left_running() {
        let pauses = Cell::new(0);
        let got = wait_for_start(
            || false,
            || None,
            |_| {
                pauses.set(pauses.get() + 1);
                pauses.get() < 5
            },
        );
        assert_eq!(got, Started::StillStarting);
        assert_eq!(pauses.get(), 5);
    }

    #[test]
    fn only_a_server_that_exited_is_a_failure_and_its_line_says_why() {
        let (state, log) = (Path::new("/s/jetty"), Path::new("/s/jetty/server.log"));
        let line = |s: Started| start_failure(s, state, log);
        assert_eq!(line(Started::Answers), None);
        assert_eq!(line(Started::StillStarting), None);
        assert_eq!(
            line(Started::Exited(exit_code(EXIT_STATE_IN_USE.into()))).as_deref(),
            Some("another server uses the state folder (/s/jetty)")
        );
        assert_eq!(
            line(Started::Exited(exit_code(1))).as_deref(),
            Some("the server exited at start (exit status: 1); see /s/jetty/server.log")
        );
        assert_eq!(
            line(Started::Exited(exit_code(0))).as_deref(),
            Some("the server exited without starting; see /s/jetty/server.log")
        );
    }

    #[test]
    fn only_a_state_folder_refusal_exits_with_its_code() {
        let refused = || {
            Err::<(), _>(PlatformError::StateInUse {
                path: PathBuf::from("/s/jetty/state.lock"),
            })
            .context("refusing to start")
            .context("serve")
        };
        assert!(state_in_use(&refused().unwrap_err()));
        assert_eq!(
            serve_exit(refused()).unwrap(),
            ExitCode::from(EXIT_STATE_IN_USE)
        );
        let other = || Err::<(), _>(PlatformError::NoRuntimeDir).context("runtime directory");
        assert!(!state_in_use(&other().unwrap_err()));
        assert!(
            serve_exit(other()).is_err(),
            "other errors keep main's exit"
        );
        assert_eq!(serve_exit(Ok(())).unwrap(), ExitCode::SUCCESS);
    }

    /// Stdin that never ends.
    struct Endless(crossbeam_channel::Receiver<()>);

    impl std::io::Read for Endless {
        fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
            let _ = self.0.recv();
            Ok(0)
        }
    }

    #[test]
    fn hook_client_gives_up_after_a_second() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("hooks.sock");
        let _listener = listen_at(&path).unwrap();
        let (_keep, rx) = crossbeam_channel::bounded(0);
        let started = Instant::now();
        assert_eq!(
            hook_client(
                Endless(rx),
                None,
                registered,
                Some("5".into()),
                Some(path.into_os_string())
            ),
            ExitCode::SUCCESS
        );
        let took = started.elapsed();
        assert!(took >= Duration::from_millis(900), "{took:?}");
        assert!(took < Duration::from_secs(5), "{took:?}");
    }
}
