//! `jetty`: the composition root of the Jetty client window.
//!
//! It loads the settings and the remembered client state (the scratch
//! terminal's height), decides how to start the server when none is running,
//! and opens a [`ClientApp`] window. The window attaches to the most
//! recently detached workspace, or a new one. When the server asks for
//! another window (Move Tab to New Window, a tab dropped outside every
//! window), this executable starts itself again with the hidden option
//! `--attach-workspace ID`; New Window starts it with the hidden
//! `--new-workspace [--cwd-from TERMINAL] [--name NAME]` (a new workspace
//! whose tab starts in that terminal's folder; New Workspace in window mode
//! passes the name the user gave it). One process per window; the two
//! options exclude each other. A single window mode handoff carries no name.
//!
//! In single window mode (`[workspaces] window_mode = "single"`) a launch
//! first hands its request to a running server (`jetty_ui::hand_off`): with
//! a window open, that window carries it out and is raised with this
//! process's `XDG_ACTIVATION_TOKEN`, and this process exits 0 without showing
//! a window. With no window open, the same connection becomes this window's;
//! with no server, it starts as usual. `--overview`, and the debugging
//! options `--screenshot`, `--debug-action` and `--maximized`, open their own
//! window instead.
//!
//! `--overview` opens a window with no workspace that shows only the
//! Overview (the tray's Open Overview, and the server's `OpenOverview` when
//! no window is open, start it so); with `--confirm-quit-all` the Overview
//! opens asking to quit Jetty (the tray's Close All…). It excludes the two
//! options above. If no server is running, the window starts one and still
//! shows only the Overview (Recently closed, and any restored workspaces),
//! with no new workspace: the empty window keeps the server (ADR-0035).
//! `--confirm-quit-all` with no server has nothing to quit: it starts none
//! and exits 0.
//!
//! Debugging and GUI-check options:
//! - `--foreground-server`: if no server is running, start
//!   `jetty-server --foreground` as a child of this process, so its log goes
//!   to this terminal.
//! - `--screenshot FILE MS`: save a PNG of the window `MS` milliseconds after
//!   start, then close the window (the workspace stays, as with Close Window).
//! - `--debug-action NAME` (repeatable): run a shortcut action, by its config
//!   name (`split_right`, `select_all`, ...), once the first screen arrives.
//! - `--maximized`: open the window maximized (the latency probe's `jetty`
//!   preset uses it).
//! - `--grid COLSxROWS` (not in the usage line; for benchmarks): size the
//!   window at start so its first pane holds exactly that grid (for example
//!   `--grid 103x28`, the v0 spike's grid), accounting for the menu bar, tab
//!   bar, padding and the font's cell size. Afterwards the window resizes
//!   freely.
//!
//! The process exits non-zero when the window closed because its GPU device was lost (the
//! terminals stay on the server; a new window shows them), or when a `--screenshot` run saved no
//! screenshot.
//!
//! Log level: `JETTY_LOG` (`error`, `warn`, `info`, `debug`, `trace`; default
//! `warn`). Terminal content is never logged.
//!
//! `JETTY_LATENCY_TRACE=1` turns on the latency split trace's client half:
//! one `info` line on target `jetty_latency` per drawn update (see
//! `scripts/latency-split.sh`), logged whatever `JETTY_LOG` says. That target
//! reaches the log only then. A server this window starts inherits the
//! variable.

use std::ffi::OsStr;
use std::fs::File;
use std::io::{self, BufWriter};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

use anyhow::{Context, anyhow, bail};
use jetty_config::Action;
use jetty_core::{ClientState, ClientStateStore};
use jetty_persist::JsonClientStateStore;
use jetty_protocol::{AttachTo, ClientEnv, OverviewRequest};
use jetty_ui::{
    AppOptions, ClientApp, GpuPower, Handoff, OpenWindow, PreConnected, ProfileSource, Screenshot,
    StartServer, WindowFailure, WindowLaunch, WindowTarget, WorkspaceSource, native_options,
};
use tracing_subscriber::filter::{LevelFilter, Targets};
use tracing_subscriber::layer::SubscriberExt as _;
use tracing_subscriber::util::SubscriberInitExt as _;

const USAGE: &str = "usage: jetty [--overview [--confirm-quit-all]] [--foreground-server] [--maximized] [--screenshot FILE MS] [--debug-action NAME]...";

/// Parsed command line.
#[derive(Default)]
struct Args {
    foreground_server: bool,
    screenshot: Option<(PathBuf, Duration)>,
    debug_actions: Vec<Action>,
    grid: Option<(u16, u16)>,
    maximized: bool,
    attach: AttachTo,
    /// The profile the first tab starts with (hidden `--profile NAME`).
    profile: Option<String>,
    /// `--overview [--confirm-quit-all]`: open the Overview for this.
    overview: Option<OverviewRequest>,
    /// `-h` / `--help`: `main` prints the usage and exits.
    help: bool,
}

/// Parses `COLSxROWS` (each 2..=1000 columns, 1..=1000 rows).
fn parse_grid(s: &str) -> anyhow::Result<(u16, u16)> {
    let (c, r) = s
        .split_once('x')
        .context("--grid needs COLSxROWS, for example 103x28")?;
    let cols: u16 = c.parse().context("--grid COLS must be a number")?;
    let rows: u16 = r.parse().context("--grid ROWS must be a number")?;
    let max = jetty_protocol::MAX_DIM;
    if !(2..=max).contains(&cols) || !(1..=max).contains(&rows) {
        bail!("--grid {s} is out of range (2..={max} columns, 1..={max} rows)");
    }
    Ok((cols, rows))
}

/// Parses a nonzero id given after `flag`.
fn parse_id(flag: &str, what: &str, value: Option<String>) -> anyhow::Result<u64> {
    let id: u64 = value
        .with_context(|| format!("{flag} needs {what}"))?
        .parse()
        .with_context(|| format!("{flag} {what} must be a number"))?;
    if id == 0 {
        bail!("{flag} {what} must not be 0");
    }
    Ok(id)
}

fn parse_args(mut it: impl Iterator<Item = String>) -> anyhow::Result<Args> {
    let mut args = Args::default();
    let mut attach_workspace = None;
    let mut new_workspace = false;
    let mut cwd_from = None;
    let mut profile = None;
    let mut name = None;
    let mut overview = false;
    let mut confirm_quit_all = false;
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--foreground-server" => args.foreground_server = true,
            "--screenshot" => {
                let file = it.next().context("--screenshot needs FILE MS")?;
                let ms: u64 = it
                    .next()
                    .context("--screenshot needs FILE MS")?
                    .parse()
                    .context("--screenshot MS must be a number")?;
                args.screenshot = Some((file.into(), Duration::from_millis(ms)));
            }
            "--debug-action" => {
                let name = it.next().context("--debug-action needs NAME")?;
                args.debug_actions.push(name.parse()?);
            }
            "--grid" => {
                let spec = it.next().context("--grid needs COLSxROWS")?;
                args.grid = Some(parse_grid(&spec)?);
            }
            "--maximized" => args.maximized = true,
            "--attach-workspace" => {
                attach_workspace = Some(parse_id(&arg, "ID", it.next())?);
            }
            "--new-workspace" => new_workspace = true,
            "--cwd-from" => cwd_from = Some(parse_id(&arg, "TERMINAL", it.next())?),
            "--profile" => profile = Some(it.next().context("--profile needs NAME")?),
            "--name" => name = Some(it.next().context("--name needs NAME")?),
            "--overview" => overview = true,
            "--confirm-quit-all" => confirm_quit_all = true,
            "-h" | "--help" => args.help = true,
            other => bail!("unknown argument {other:?}\n{USAGE}"),
        }
    }
    if overview && cwd_from.is_some() {
        bail!("--overview excludes --cwd-from");
    }
    if overview && (attach_workspace.is_some() || new_workspace) {
        bail!("--overview excludes --attach-workspace and --new-workspace");
    }
    if confirm_quit_all && !overview {
        bail!("--confirm-quit-all needs --overview");
    }
    args.attach = match (attach_workspace, new_workspace, cwd_from) {
        _ if overview => AttachTo::Overview,
        (Some(_), true, _) => bail!("--attach-workspace and --new-workspace exclude each other"),
        (_, false, Some(_)) => bail!("--cwd-from needs --new-workspace"),
        (Some(id), false, None) => AttachTo::Workspace(id.into()),
        (None, true, cwd_from) => AttachTo::NewWorkspace {
            cwd_from: cwd_from.map(Into::into),
            name: name.take(),
        },
        (None, false, None) => AttachTo::Default,
    };
    if profile.is_some() && !new_workspace {
        bail!("--profile needs --new-workspace");
    }
    // Taken by a new workspace's attach above.
    if name.is_some() {
        bail!("--name needs --new-workspace");
    }
    args.profile = profile;
    args.overview = overview.then_some(if confirm_quit_all {
        OverviewRequest::ConfirmQuitAll
    } else {
        OverviewRequest::Show
    });
    Ok(args)
}

/// The activation token the desktop started this process with
/// (`XDG_ACTIVATION_TOKEN`), if it is one the protocol accepts; an empty or
/// malformed one is dropped.
fn activation_token(value: Option<String>) -> Option<String> {
    value.filter(|t| !t.is_empty() && jetty_protocol::valid_activation_token(t))
}

/// This process's session variables for `Attach.env` (ADR-0030's list), read through `get`; an empty value, or one
/// the protocol would refuse, is dropped (the server would close the connection over it).
fn client_env(get: impl Fn(&str) -> Option<String>) -> ClientEnv {
    let var = |name: &str| get(name).filter(|v| jetty_protocol::valid_client_env_value(v));
    let mut env = ClientEnv::default();
    env.display = var("DISPLAY");
    env.wayland_display = var("WAYLAND_DISPLAY");
    env.ssh_auth_sock = var("SSH_AUTH_SOCK");
    env.session_bus = var("DBUS_SESSION_BUS_ADDRESS");
    env
}

/// What a launch does after single window mode's handoff.
enum Start {
    /// The open window carried out the request: exit without a window.
    HandedOff,
    /// Open this window, on this connection if the handoff made one.
    Window(Option<PreConnected>),
}

/// Whether this launch may be handed off in single window mode: a
/// debugging or GUI-check launch (`--screenshot`, `--debug-action`,
/// `--maximized`) opens its own window, as it means to show or drive one.
fn may_hand_off(args: &Args) -> bool {
    args.screenshot.is_none() && args.debug_actions.is_empty() && !args.maximized
}

/// Single window mode's launch handoff (see the module docs); in other
/// modes, for `--overview`, and when [`may_hand_off`] says no, the window
/// opens as before.
fn hand_off(
    args: &Args,
    settings: &jetty_config::Settings,
    env: &ClientEnv,
    latency_trace: bool,
) -> Start {
    if !may_hand_off(args) {
        return Start::Window(None);
    }
    let Some(request) = jetty_ui::handoff_request(settings.workspaces.window_mode, &args.attach)
    else {
        return Start::Window(None);
    };
    let token = activation_token(std::env::var("XDG_ACTIVATION_TOKEN").ok());
    let launch = jetty_ui::first_launch(settings, args.profile.as_deref());
    match jetty_ui::hand_off(request, token, launch, env.clone(), latency_trace) {
        Ok(Handoff::HandedOff) => {
            tracing::info!(?request, "handed off to the open window");
            Start::HandedOff
        }
        Ok(Handoff::Attached(conn)) => Start::Window(Some(conn)),
        Ok(Handoff::NoServer) => Start::Window(None),
        Err(e) => {
            tracing::warn!(error = %e, "could not hand off; opening a window");
            Start::Window(None)
        }
    }
}

/// The power preference this window asks for: `WGPU_POWER_PREF` when wgpu's own parser
/// accepts its value, else `[gpu] power_preference` ([`GpuPower::resolve`]). A value wgpu does
/// not accept is logged and ignored.
fn gpu_power(settings: &jetty_config::Settings) -> GpuPower {
    let env = eframe::wgpu::PowerPreference::from_env();
    let raw = std::env::var_os("WGPU_POWER_PREF");
    if power_pref_ignored(raw.as_deref(), env) {
        tracing::warn!(
            value = ?raw,
            "WGPU_POWER_PREF is not low, high or none; using gpu.power_preference"
        );
    }
    GpuPower::resolve(env, settings.gpu.power_preference)
}

/// Whether `WGPU_POWER_PREF` holds a value wgpu ignored: `raw` is the variable as set (`None`:
/// unset), `parsed` what wgpu's parser made of it.
fn power_pref_ignored(raw: Option<&OsStr>, parsed: Option<eframe::wgpu::PowerPreference>) -> bool {
    raw.is_some() && parsed.is_none()
}

/// Whether this launch has nothing to do: the tray's Close All…
/// (`--overview --confirm-quit-all`) when no server answers (`server_running`)
/// has nothing to quit, so it starts no server and exits 0.
fn nothing_to_quit(
    overview: Option<OverviewRequest>,
    server_running: impl FnOnce() -> bool,
) -> bool {
    overview == Some(OverviewRequest::ConfirmQuitAll) && !server_running()
}

/// Whether a server answers on this user's socket (a connection only; it is
/// dropped before any handshake).
fn server_running() -> bool {
    jetty_platform::socket_path().is_ok_and(|p| jetty_platform::connect_at(&p).is_ok())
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

fn init_tracing(latency_trace: bool) {
    let level = std::env::var("JETTY_LOG")
        .ok()
        .and_then(|v| v.parse::<tracing::Level>().ok())
        .unwrap_or(tracing::Level::WARN);
    tracing_subscriber::fmt()
        .with_max_level(LevelFilter::TRACE)
        .with_writer(std::io::stderr)
        .with_thread_names(true)
        .finish()
        .with(log_filter(level, latency_trace))
        .init();
}

/// `jetty-server` next to this executable if it is there, else from `PATH`.
fn server_binary() -> PathBuf {
    std::env::current_exe()
        .ok()
        .map(|p| p.with_file_name("jetty-server"))
        .filter(|p| p.exists())
        .unwrap_or_else(|| PathBuf::from("jetty-server"))
}

/// Most bytes of `jetty-server`'s stderr that a failed start reports.
const START_ERROR_MAX: usize = 512;

/// Starts the server. Normally `jetty-server` puts itself in the background
/// and returns once it answers; with `foreground` it runs as our child instead.
/// A server that did not start fails with what `jetty-server` said on stderr
/// ([`start_error_text`]), so the window can say why (#344).
fn start_server(foreground: bool) -> io::Result<()> {
    let exe = server_binary();
    if foreground {
        // Debug only: the child is not waited for while the window is open.
        Command::new(&exe)
            .arg("--foreground")
            .stdin(Stdio::null())
            .spawn()?;
        return Ok(());
    }
    let out = Command::new(&exe).stdin(Stdio::null()).output()?;
    let said = String::from_utf8_lossy(&out.stderr);
    if out.status.success() {
        // A warning (no log file, say): it reached our stderr before it was captured.
        if let Some(said) = start_error_text(&said) {
            tracing::warn!(stderr = %said, "jetty-server warned at start");
        }
        Ok(())
    } else {
        Err(io::Error::other(start_error_text(&said).unwrap_or_else(
            || format!("{} exited with {}", exe.display(), out.status),
        )))
    }
}

/// `stderr` on one line (each run of whitespace, line breaks included, made
/// one space; none at the ends) and cut to [`START_ERROR_MAX`] bytes on a char
/// boundary, ending in `…` when cut; `None` when it holds only whitespace.
fn start_error_text(stderr: &str) -> Option<String> {
    const CUT: char = '…';
    let text = stderr.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.is_empty() {
        return None;
    }
    if text.len() <= START_ERROR_MAX {
        return Some(text);
    }
    let end = text.floor_char_boundary(START_ERROR_MAX - CUT.len_utf8());
    Some(format!("{}{CUT}", text[..end].trim_end()))
}

/// The command that opens a window on `launch`'s target: this executable
/// with `--attach-workspace ID` (a detached workspace), `--new-workspace`
/// and, if known, `--cwd-from TERMINAL`, `--profile NAME` and `--name NAME`
/// (New Window, New Workspace in window mode), or `--overview` (and
/// `--confirm-quit-all`, as the tray starts it), stdin closed, and the
/// activation token (Wayland's `XDG_ACTIVATION_TOKEN`, X11's
/// `DESKTOP_STARTUP_ID`) so the new window gets focus. With no token both are
/// removed, so the child never reuses one this process was started with.
fn window_command(exe: &Path, launch: &WindowLaunch) -> Command {
    const TOKEN_VARS: [&str; 2] = ["XDG_ACTIVATION_TOKEN", "DESKTOP_STARTUP_ID"];
    let mut cmd = Command::new(exe);
    match &launch.target {
        WindowTarget::Workspace(ws) => {
            cmd.arg("--attach-workspace").arg(ws.0.to_string());
        }
        WindowTarget::NewWorkspace {
            cwd_from,
            profile,
            name,
        } => {
            cmd.arg("--new-workspace");
            if let Some(t) = cwd_from {
                cmd.arg("--cwd-from").arg(t.0.to_string());
            }
            if let Some(profile) = profile {
                cmd.arg("--profile").arg(profile);
            }
            if let Some(name) = name {
                cmd.arg("--name").arg(name);
            }
        }
        WindowTarget::Overview { request } => {
            cmd.arg("--overview");
            if *request == OverviewRequest::ConfirmQuitAll {
                cmd.arg("--confirm-quit-all");
            }
        }
    }
    cmd.stdin(Stdio::null());
    for var in TOKEN_VARS {
        match &launch.activation_token {
            Some(token) => cmd.env(var, token),
            None => cmd.env_remove(var),
        };
    }
    cmd
}

/// Opens a window on `launch`'s target as a new client process. A
/// detached thread waits for the child, so it never lingers as a zombie.
fn open_window(launch: &WindowLaunch) -> io::Result<()> {
    let exe = std::env::current_exe()?;
    let mut child = window_command(&exe, launch).spawn()?;
    let waiter = thread::Builder::new()
        .name("jetty-window-wait".into())
        .spawn(move || {
            if let Err(e) = child.wait() {
                tracing::warn!(error = %e, "could not wait for a window process");
            }
        });
    if let Err(e) = waiter {
        // The window opened; only its exit status goes unreaped.
        tracing::warn!(error = %e, "could not start the thread that waits for a window");
    }
    Ok(())
}

fn save_png(path: &Path, img: &egui::ColorImage) -> anyhow::Result<()> {
    let [w, h] = img.resolution();
    let file = BufWriter::new(File::create(path).with_context(|| path.display().to_string())?);
    let mut enc = png::Encoder::new(file, u32::try_from(w)?, u32::try_from(h)?);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    let mut writer = enc.write_header()?;
    writer.write_image_data(img.as_raw())?;
    Ok(())
}

/// The closure `--screenshot` saves with: writes the PNG and records success.
fn screenshot_saver(
    path: PathBuf,
    taken: Arc<AtomicBool>,
) -> Box<dyn FnOnce(&egui::ColorImage) + Send> {
    Box::new(move |img| match save_png(&path, img) {
        Ok(()) => {
            taken.store(true, Ordering::SeqCst);
            tracing::info!(path = %path.display(), "screenshot saved");
        }
        Err(e) => tracing::error!(error = %e, "screenshot failed"),
    })
}

/// A `--screenshot` run fails when no screenshot was saved: the save failed,
/// or the window closed before it was taken.
fn screenshot_exit(asked: bool, taken: &AtomicBool) -> ExitCode {
    if asked && !taken.load(Ordering::SeqCst) {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

/// The exit code once the window has closed: a failure when the window failed (its GPU device was
/// lost, see `WindowFailure`), else the `--screenshot` result.
fn window_exit(window_failed: bool, screenshot: ExitCode) -> ExitCode {
    if window_failed {
        ExitCode::FAILURE
    } else {
        screenshot
    }
}

fn main() -> anyhow::Result<ExitCode> {
    let latency_trace = latency_trace(std::env::var("JETTY_LATENCY_TRACE").ok().as_deref());
    init_tracing(latency_trace);
    let args = parse_args(std::env::args().skip(1))?;
    if args.help {
        println!("{USAGE}");
        return Ok(ExitCode::SUCCESS);
    }
    let settings_path = jetty_platform::config_path();
    let loaded = jetty_config::load(&settings_path, &jetty_config::Settings::default());
    for e in &loaded.errors {
        tracing::warn!(key = e.key().unwrap_or("(whole file)"), error = %e, "settings file error");
    }
    let settings_errors = loaded.errors.iter().map(ToString::to_string).collect();
    let settings = loaded.settings;
    let env = client_env(|name| std::env::var(name).ok());
    if nothing_to_quit(args.overview, server_running) {
        tracing::info!("no server is running: nothing to quit");
        return Ok(ExitCode::SUCCESS);
    }
    let Start::Window(connection) = hand_off(&args, &settings, &env, latency_trace) else {
        return Ok(ExitCode::SUCCESS);
    };
    // The window is created transparent only when opacity is below 1.0 at start.
    let transparent = settings.window.opacity < 1.0;
    let client_state_store = Arc::new(JsonClientStateStore::new(&jetty_platform::state_dir()));
    let client_state = client_state_store.load().unwrap_or_else(|e| {
        tracing::warn!(error = %e, "could not load the client state; using defaults");
        ClientState::default()
    });
    let foreground = args.foreground_server;
    let start_server: StartServer = Arc::new(move || start_server(foreground));
    let open_window: OpenWindow = Arc::new(|launch| open_window(&launch));
    let screenshot_asked = args.screenshot.is_some();
    let screenshot_taken = Arc::new(AtomicBool::new(false));
    let screenshot = args.screenshot.map(|(path, after)| Screenshot {
        after,
        save: screenshot_saver(path, screenshot_taken.clone()),
    });
    let failure = WindowFailure::default();
    let gpu_power = gpu_power(&settings);
    let options = AppOptions {
        settings_path,
        settings,
        settings_errors,
        start_server,
        screenshot,
        debug_actions: args.debug_actions,
        grid: args.grid,
        attach: args.attach,
        // After the built-in actions: "New Tab: <profile>" entries.
        palette_sources: vec![Box::new(ProfileSource), Box::new(WorkspaceSource)],
        client_state,
        client_state_store,
        open_window,
        desktop: Arc::new(jetty_platform::XdgDesktop),
        files: Arc::new(jetty_preview::LocalFiles),
        editor_env: jetty_ui::EditorVars {
            visual: std::env::var("VISUAL").ok(),
            editor: std::env::var("EDITOR").ok(),
        },
        first_profile: args.profile,
        overview: args.overview,
        latency_trace,
        connection,
        env,
        failure: failure.clone(),
        gpu_power,
    };
    let mut native = native_options(transparent, gpu_power);
    if args.maximized {
        native.viewport = native.viewport.with_maximized(true);
    }
    eframe::run_native(
        "jetty",
        native,
        Box::new(move |cc| Ok(Box::new(ClientApp::new(cc, options)?))),
    )
    .map_err(|e| anyhow!("window: {e}"))?;
    Ok(window_exit(
        failure.failed(),
        screenshot_exit(screenshot_asked, &screenshot_taken),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_power_pref_wgpu_did_not_accept_is_reported() {
        use eframe::wgpu::PowerPreference as Wgpu;
        let os = |s: &str| std::ffi::OsString::from(s);
        // Unset, or a value wgpu took: nothing to report.
        assert!(!power_pref_ignored(None, None));
        assert!(!power_pref_ignored(
            Some(&os("high")),
            Some(Wgpu::HighPerformance)
        ));
        assert!(!power_pref_ignored(Some(&os("LOW")), Some(Wgpu::LowPower)));
        // Set, but wgpu made nothing of it: a misspelling, or empty.
        assert!(power_pref_ignored(Some(&os("medium")), None));
        assert!(power_pref_ignored(Some(&os("")), None));
    }

    fn parse(v: &[&str]) -> anyhow::Result<Args> {
        parse_args(v.iter().map(|s| (*s).to_owned()))
    }

    #[test]
    fn a_start_error_is_the_trimmed_stderr_or_nothing() {
        assert_eq!(start_error_text(""), None);
        assert_eq!(start_error_text(" \n\t\n"), None);
        assert_eq!(
            start_error_text("another server uses the state folder (/s/jetty)\n").as_deref(),
            Some("another server uses the state folder (/s/jetty)")
        );
        let fits = "x".repeat(START_ERROR_MAX);
        assert_eq!(start_error_text(&fits).as_deref(), Some(fits.as_str()));
    }

    #[test]
    fn a_multi_line_start_error_is_folded_onto_one_line() {
        assert_eq!(
            start_error_text("Error: start background server\n\nCaused by:\n    no such file\n")
                .as_deref(),
            Some("Error: start background server Caused by: no such file")
        );
        assert_eq!(start_error_text("a \t\r\n b").as_deref(), Some("a b"));
    }

    #[test]
    fn a_long_start_error_is_cut_on_a_char_boundary() {
        let cut = start_error_text(&"x".repeat(START_ERROR_MAX + 1)).unwrap();
        assert!(cut.len() <= START_ERROR_MAX, "{} bytes", cut.len());
        assert!(cut.ends_with("xx…"), "{cut}");
        // Two-byte chars: some cut falls inside one.
        for pad in 0..3 {
            let text = format!("{}{}", "x".repeat(pad), "é".repeat(START_ERROR_MAX));
            let cut = start_error_text(&text).unwrap();
            assert!(cut.len() <= START_ERROR_MAX, "{} bytes", cut.len());
            assert!(cut.len() > START_ERROR_MAX - 8, "{} bytes", cut.len());
            assert!(cut.ends_with("é…"), "{cut}");
        }
    }

    #[test]
    fn only_jetty_latency_trace_1_turns_the_trace_on() {
        assert!(latency_trace(Some("1")));
        for off in [None, Some(""), Some("0"), Some("true"), Some(" 1")] {
            assert!(!latency_trace(off), "{off:?}");
        }
    }

    /// Review focus 10: the trace's target reaches the log only when the trace
    /// is on, whatever `JETTY_LOG` says (the client's default, `warn`, would
    /// otherwise drop its `info` lines).
    #[test]
    fn the_trace_reaches_the_log_only_when_asked() {
        use tracing::Level;
        for level in [Level::ERROR, Level::WARN, Level::INFO, Level::TRACE] {
            assert!(log_filter(level, true).would_enable("jetty_latency", &Level::INFO));
            assert!(!log_filter(level, false).would_enable("jetty_latency", &Level::INFO));
        }
        let filter = log_filter(Level::WARN, true);
        assert!(filter.would_enable("jetty_ui", &Level::WARN));
        assert!(!filter.would_enable("jetty_ui", &Level::INFO));
    }

    #[test]
    fn parses_debug_options() {
        let a = parse(&[
            "--foreground-server",
            "--screenshot",
            "out.png",
            "1500",
            "--debug-action",
            "split_right",
        ])
        .unwrap();
        assert!(a.foreground_server);
        assert_eq!(
            a.screenshot,
            Some((PathBuf::from("out.png"), Duration::from_millis(1500)))
        );
        assert_eq!(a.debug_actions, vec![Action::SplitRight]);
    }

    #[test]
    fn parses_the_hidden_grid_option() {
        assert_eq!(parse(&["--grid", "103x28"]).unwrap().grid, Some((103, 28)));
        assert_eq!(parse(&[]).unwrap().grid, None);
        for bad in ["103", "x28", "103x", "0x28", "103x0", "1001x5", "axb"] {
            assert!(parse(&["--grid", bad]).is_err(), "{bad}");
        }
        assert!(parse(&["--grid"]).is_err());
    }

    #[test]
    fn parses_maximized() {
        assert!(parse(&["--maximized"]).unwrap().maximized);
        assert!(!parse(&[]).unwrap().maximized);
    }

    #[test]
    fn parses_attach_workspace() {
        assert_eq!(
            parse(&["--attach-workspace", "7"]).unwrap().attach,
            AttachTo::Workspace(7.into())
        );
        assert_eq!(parse(&[]).unwrap().attach, AttachTo::Default);
        for bad in ["0", "x", "-1", ""] {
            assert!(parse(&["--attach-workspace", bad]).is_err(), "{bad:?}");
        }
        assert!(parse(&["--attach-workspace"]).is_err());
    }

    #[test]
    fn parses_new_workspace() {
        assert_eq!(
            parse(&["--new-workspace"]).unwrap().attach,
            AttachTo::NewWorkspace {
                cwd_from: None,
                name: None
            }
        );
        assert_eq!(
            parse(&["--new-workspace", "--cwd-from", "9"])
                .unwrap()
                .attach,
            AttachTo::NewWorkspace {
                cwd_from: Some(9.into()),
                name: None,
            }
        );
        assert_eq!(
            parse(&["--cwd-from", "9", "--new-workspace"])
                .unwrap()
                .attach,
            AttachTo::NewWorkspace {
                cwd_from: Some(9.into()),
                name: None,
            }
        );
        for bad in ["0", "x", "-1", ""] {
            assert!(
                parse(&["--new-workspace", "--cwd-from", bad]).is_err(),
                "{bad:?}"
            );
        }
        assert!(parse(&["--new-workspace", "--cwd-from"]).is_err());
        assert!(
            parse(&["--cwd-from", "9"]).is_err(),
            "needs --new-workspace"
        );
        for both in [
            &["--new-workspace", "--attach-workspace", "7"][..],
            &["--attach-workspace", "7", "--new-workspace"][..],
        ] {
            assert!(parse(both).is_err(), "{both:?}");
        }
    }

    /// The command's environment changes, as `(name, value)`; `None`
    /// removes the variable.
    fn env_changes(cmd: &Command) -> Vec<(String, Option<String>)> {
        let mut v: Vec<_> = cmd
            .get_envs()
            .map(|(k, v)| {
                (
                    k.to_string_lossy().into_owned(),
                    v.map(|v| v.to_string_lossy().into_owned()),
                )
            })
            .collect();
        v.sort();
        v
    }

    #[test]
    fn window_command_attaches_the_workspace_and_passes_the_token() {
        let exe = Path::new("/opt/jetty/jetty");
        let cmd = window_command(
            exe,
            &WindowLaunch {
                target: WindowTarget::Workspace(7.into()),
                activation_token: Some("tok-1".into()),
            },
        );
        assert_eq!(cmd.get_program(), exe);
        let args: Vec<_> = cmd.get_args().collect();
        assert_eq!(args, ["--attach-workspace", "7"]);
        let set = |v: &str| Some(v.to_owned());
        assert_eq!(
            env_changes(&cmd),
            [
                ("DESKTOP_STARTUP_ID".to_owned(), set("tok-1")),
                ("XDG_ACTIVATION_TOKEN".to_owned(), set("tok-1")),
            ]
        );
        // The parsed form of those arguments attaches that workspace.
        let reparsed = args.iter().map(|a| a.to_string_lossy().into_owned());
        assert_eq!(
            parse_args(reparsed).unwrap().attach,
            AttachTo::Workspace(7.into())
        );
    }

    #[test]
    fn window_command_without_a_token_removes_inherited_ones() {
        let cmd = window_command(
            Path::new("jetty"),
            &WindowLaunch {
                target: WindowTarget::Workspace(2.into()),
                activation_token: None,
            },
        );
        assert_eq!(
            env_changes(&cmd),
            [
                ("DESKTOP_STARTUP_ID".to_owned(), None),
                ("XDG_ACTIVATION_TOKEN".to_owned(), None),
            ]
        );
    }

    #[test]
    fn window_command_for_a_new_workspace_passes_the_folder_terminal() {
        let launch = |cwd_from| WindowLaunch {
            target: WindowTarget::NewWorkspace {
                cwd_from,
                profile: None,
                name: None,
            },
            activation_token: Some("tok-2".into()),
        };
        let args_of = |l: &WindowLaunch| -> Vec<String> {
            window_command(Path::new("jetty"), l)
                .get_args()
                .map(|a| a.to_string_lossy().into_owned())
                .collect()
        };
        let with = launch(Some(9.into()));
        assert_eq!(args_of(&with), ["--new-workspace", "--cwd-from", "9"]);
        assert_eq!(
            parse_args(args_of(&with).into_iter()).unwrap().attach,
            AttachTo::NewWorkspace {
                cwd_from: Some(9.into()),
                name: None,
            }
        );
        let without = launch(None);
        assert_eq!(args_of(&without), ["--new-workspace"]);
        assert_eq!(
            parse_args(args_of(&without).into_iter()).unwrap().attach,
            AttachTo::NewWorkspace {
                cwd_from: None,
                name: None
            }
        );
        let cmd = window_command(Path::new("jetty"), &with);
        assert!(
            env_changes(&cmd)
                .iter()
                .all(|(_, v)| v.as_deref() == Some("tok-2")),
            "the token goes to the new window"
        );
    }

    #[test]
    fn parses_and_passes_the_workspace_name() {
        assert_eq!(
            parse(&["--new-workspace", "--name", "release prep"])
                .unwrap()
                .attach,
            AttachTo::NewWorkspace {
                cwd_from: None,
                name: Some("release prep".into())
            }
        );
        assert!(parse(&["--name", "x"]).is_err(), "needs --new-workspace");
        assert!(parse(&["--new-workspace", "--name"]).is_err());
        assert!(parse(&["--overview", "--name", "x"]).is_err());
        let l = WindowLaunch {
            target: WindowTarget::NewWorkspace {
                cwd_from: Some(9.into()),
                profile: None,
                name: Some("release prep".into()),
            },
            activation_token: None,
        };
        let args: Vec<String> = window_command(Path::new("jetty"), &l)
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            args,
            [
                "--new-workspace",
                "--cwd-from",
                "9",
                "--name",
                "release prep"
            ]
        );
        assert_eq!(
            parse_args(args.into_iter()).unwrap().attach,
            AttachTo::NewWorkspace {
                cwd_from: Some(9.into()),
                name: Some("release prep".into())
            }
        );
    }

    #[test]
    fn parses_profile() {
        let a = parse(&["--new-workspace", "--profile", "Claude Code here"]).unwrap();
        assert_eq!(a.profile.as_deref(), Some("Claude Code here"));
        assert_eq!(parse(&["--new-workspace"]).unwrap().profile, None);
        assert!(parse(&["--profile", "x"]).is_err());
        assert!(parse(&["--new-workspace", "--profile"]).is_err());
    }

    #[test]
    fn window_command_passes_the_profile() {
        let l = WindowLaunch {
            target: WindowTarget::NewWorkspace {
                cwd_from: Some(9.into()),
                profile: Some("Claude Code here".into()),
                name: None,
            },
            activation_token: None,
        };
        let args: Vec<String> = window_command(Path::new("jetty"), &l)
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            args,
            [
                "--new-workspace",
                "--cwd-from",
                "9",
                "--profile",
                "Claude Code here"
            ]
        );
        assert_eq!(
            parse_args(args.into_iter()).unwrap().profile.as_deref(),
            Some("Claude Code here")
        );
    }

    #[test]
    fn debugging_launches_open_their_own_window() {
        for plain in [&[][..], &["--new-workspace"], &["--attach-workspace", "3"]] {
            assert!(may_hand_off(&parse(plain).unwrap()), "{plain:?}");
        }
        for debug in [
            &["--screenshot", "shot.png", "500"][..],
            &["--debug-action", "new_window"],
            &["--maximized"],
            &["--new-workspace", "--maximized"],
        ] {
            assert!(!may_hand_off(&parse(debug).unwrap()), "{debug:?}");
        }
    }

    #[test]
    fn confirm_quit_all_with_no_server_has_nothing_to_do() {
        let quit = Some(OverviewRequest::ConfirmQuitAll);
        assert!(nothing_to_quit(quit, || false));
        assert!(!nothing_to_quit(quit, || true), "a running server asks");
        // A plain Overview, or any other launch, never asks whether one runs.
        assert!(!nothing_to_quit(Some(OverviewRequest::Show), || panic!(
            "not asked"
        )));
        assert!(!nothing_to_quit(None, || panic!("not asked")));
    }

    #[test]
    fn parses_overview() {
        let a = parse(&["--overview"]).unwrap();
        assert_eq!(a.attach, AttachTo::Overview);
        assert_eq!(a.overview, Some(OverviewRequest::Show));
        let a = parse(&["--overview", "--confirm-quit-all"]).unwrap();
        assert_eq!(a.attach, AttachTo::Overview);
        assert_eq!(a.overview, Some(OverviewRequest::ConfirmQuitAll));
        let a = parse(&["--confirm-quit-all", "--overview"]).unwrap();
        assert_eq!(a.overview, Some(OverviewRequest::ConfirmQuitAll));
        assert_eq!(parse(&[]).unwrap().overview, None);
        assert!(
            parse(&["--confirm-quit-all"]).is_err(),
            "--confirm-quit-all needs --overview"
        );
    }

    #[test]
    fn overview_excludes_attach_options() {
        for bad in [
            &["--overview", "--attach-workspace", "7"][..],
            &["--attach-workspace", "7", "--overview"][..],
            &["--overview", "--new-workspace"][..],
            &["--new-workspace", "--overview"][..],
            &["--overview", "--new-workspace", "--cwd-from", "9"][..],
            &["--overview", "--new-workspace", "--profile", "x"][..],
            &["--overview", "--cwd-from", "9"][..],
            &["--cwd-from", "9", "--overview"][..],
        ] {
            assert!(parse(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn help_is_a_result_not_an_exit() {
        for ok in [
            &["--help"][..],
            &["-h"][..],
            &["--maximized", "--help"][..],
            &["--screenshot", "x.png", "5", "-h", "--foreground-server"][..],
        ] {
            assert!(parse(ok).expect("parses").help, "{ok:?}");
        }
        assert!(!parse(&["--maximized"]).expect("parses").help);
        // A bad argument before -h is still an error.
        assert!(parse(&["--bogus", "-h"]).is_err());
        assert!(parse(&["--screenshot", "-h"]).is_err());
    }

    fn image() -> egui::ColorImage {
        egui::ColorImage::new([2, 2], vec![egui::Color32::RED; 4])
    }

    #[test]
    fn a_failed_screenshot_is_a_failure() {
        let dir = std::env::temp_dir().join(format!("jetty-shot-{}", std::process::id()));
        let missing = dir.join("no-such-dir").join("shot.png");
        let taken = Arc::new(AtomicBool::new(false));
        screenshot_saver(missing, taken.clone())(&image());
        assert!(
            !taken.load(Ordering::SeqCst),
            "a failed save is not a success"
        );
        assert_eq!(screenshot_exit(true, &taken), ExitCode::FAILURE);
    }

    #[test]
    fn a_saved_screenshot_succeeds_and_none_asked_is_not_a_failure() {
        let dir = std::env::temp_dir().join(format!("jetty-shot-ok-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        let path = dir.join("shot.png");
        let taken = Arc::new(AtomicBool::new(false));
        screenshot_saver(path.clone(), taken.clone())(&image());
        assert!(path.exists());
        assert_eq!(screenshot_exit(true, &taken), ExitCode::SUCCESS);
        std::fs::remove_dir_all(&dir).ok();
        // Asked for one, the window closed before it was taken.
        let never = AtomicBool::new(false);
        assert_eq!(screenshot_exit(true, &never), ExitCode::FAILURE);
        // No --screenshot at all.
        assert_eq!(screenshot_exit(false, &never), ExitCode::SUCCESS);
    }

    #[test]
    fn a_window_that_failed_exits_non_zero_whatever_the_screenshot() {
        assert_eq!(window_exit(true, ExitCode::SUCCESS), ExitCode::FAILURE);
        assert_eq!(window_exit(true, ExitCode::FAILURE), ExitCode::FAILURE);
        assert_eq!(window_exit(false, ExitCode::SUCCESS), ExitCode::SUCCESS);
        assert_eq!(window_exit(false, ExitCode::FAILURE), ExitCode::FAILURE);
    }

    #[test]
    fn window_command_for_overview() {
        let args_of = |request| -> Vec<String> {
            window_command(
                Path::new("jetty"),
                &WindowLaunch {
                    target: WindowTarget::Overview { request },
                    activation_token: Some("tok-3".into()),
                },
            )
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect()
        };
        // The same arguments as the tray's launcher.
        let show = args_of(OverviewRequest::Show);
        assert_eq!(show, ["--overview"]);
        let quit = args_of(OverviewRequest::ConfirmQuitAll);
        assert_eq!(quit, ["--overview", "--confirm-quit-all"]);
        for (args, request) in [
            (show, OverviewRequest::Show),
            (quit, OverviewRequest::ConfirmQuitAll),
        ] {
            let a = parse_args(args.into_iter()).unwrap();
            assert_eq!(a.attach, AttachTo::Overview);
            assert_eq!(a.overview, Some(request));
        }
    }

    #[test]
    fn the_four_session_variables_are_read_by_name() {
        let env = client_env(|name| Some(format!("v-{name}")));
        assert_eq!(env.display.as_deref(), Some("v-DISPLAY"));
        assert_eq!(env.wayland_display.as_deref(), Some("v-WAYLAND_DISPLAY"));
        assert_eq!(env.ssh_auth_sock.as_deref(), Some("v-SSH_AUTH_SOCK"));
        assert_eq!(
            env.session_bus.as_deref(),
            Some("v-DBUS_SESSION_BUS_ADDRESS")
        );
        assert_eq!(client_env(|_| None), ClientEnv::default(), "none set");
    }

    #[test]
    fn empty_and_invalid_session_variables_are_dropped() {
        let long = "a".repeat(jetty_protocol::MAX_ARG + 1);
        for bad in ["", "a\0b", long.as_str()] {
            let env = client_env(|name| (name == "DISPLAY").then(|| bad.to_owned()));
            assert_eq!(env, ClientEnv::default(), "{bad:?}");
        }
        let at_cap = "a".repeat(jetty_protocol::MAX_ARG);
        let env = client_env(|name| (name == "DBUS_SESSION_BUS_ADDRESS").then(|| at_cap.clone()));
        assert_eq!(
            env.session_bus.as_deref(),
            Some(at_cap.as_str()),
            "at the cap"
        );
        // One bad value does not take the good ones with it.
        let env = client_env(|name| match name {
            "DISPLAY" => Some(String::new()),
            "WAYLAND_DISPLAY" => Some("wayland-1".into()),
            _ => None,
        });
        assert_eq!(env.display, None);
        assert_eq!(env.wayland_display.as_deref(), Some("wayland-1"));
    }

    #[test]
    fn only_a_valid_activation_token_is_handed_on() {
        assert_eq!(
            activation_token(Some("jetty-1_2:x".into())).as_deref(),
            Some("jetty-1_2:x")
        );
        for bad in [
            None,
            Some(String::new()),
            Some("a b".into()),
            Some("a\n".into()),
        ] {
            assert_eq!(activation_token(bad.clone()), None, "{bad:?}");
        }
        assert_eq!(activation_token(Some("a".repeat(257))), None, "too long");
    }

    #[test]
    fn rejects_bad_arguments() {
        assert!(parse(&["--nope"]).is_err());
        assert!(parse(&["--screenshot", "x.png"]).is_err());
        assert!(parse(&["--screenshot", "x.png", "soon"]).is_err());
        assert!(parse(&["--debug-action", "fly"]).is_err());
    }
}
