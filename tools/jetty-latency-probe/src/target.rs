//! Adapter: the terminals under test, launched as child processes.
//!
//! Every target runs the same shell command, `sh -c 'clear; exec cat >
//! /dev/null'`, so typed keys are echoed by the terminal's line discipline
//! and swallowed by `cat`; nothing typed ever reaches a real shell. Argument
//! lists are built by pure functions (unit-tested); [`Target::spawn`] only
//! runs them.
//!
//! Each child gets its own process group, so a Ctrl-C in the probe's terminal
//! reaches only the probe, which then stops typing before the targets go
//! away. [`Running`] kills each child's whole process group on drop, which
//! also catches processes a `--cmd` shell forked.

use std::cell::Cell;
use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io::{self, Write as _};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use rustix::process::{Pid, Signal, kill_process_group};

use crate::measure::{Alive, Launch, SampleTimes};

/// The preset names [`Target::preset`] knows.
pub const PRESETS: [&str; 3] = ["alacritty", "spike", "jetty"];

/// Where the spike benchmarks keep their own Alacritty build, relative to the
/// repository root.
pub const BUNDLED_ALACRITTY: &str = "spike/target/bench/tools/bin/alacritty";
/// The spike server's release binary, relative to the repository root.
const SPIKE_SERVER: &str = "spike/target/release/spike-server";
/// The spike client's release binary, relative to the repository root.
const SPIKE_CLIENT: &str = "spike/target/release/spike_client";

/// The Jetty server's release binary, relative to the repository root.
const JETTY_SERVER: &str = "target/release/jetty-server";
/// The Jetty client's release binary, relative to the repository root.
const JETTY_CLIENT: &str = "target/release/jetty";
/// How the Jetty binaries are built for a measurement: each app alone, as shipped.
const JETTY_BUILD: &str = "scripts/perf-latency.sh, which builds each app alone (build_release_apps in scripts/bench-common.sh)";

/// The server's socket, relative to the private root (under its `run`).
const JETTY_SOCKET: &str = "run/jetty/server.sock";
/// The server's and the client's logs (their stderr), relative to the
/// private root.
const JETTY_LOGS: [&str; 2] = ["server.log", "client.log"];
/// Where each Jetty launch's logs are copied, as `jetty-<n>.log` (server
/// first, then client), relative to the repository root: they hold the
/// latency trace. The probe writes that launch's samples beside it, as
/// `probe-<n>.log`; `scripts/latency-split.sh --probe probe-<n>.log
/// jetty-<n>.log` joins the two into a per-key waterfall.
const JETTY_TRACE_DIR: &str = "target/gate/latency-trace";

/// What every preset runs inside the terminal: clear the screen, then swallow
/// input. The terminal echoes typed keys; nothing executes them.
const SHELL: [&str; 3] = ["sh", "-c", "clear; exec cat > /dev/null"];
/// Alacritty option: a blinking cursor would change the typed region without
/// typing and fail calibration's quiet check.
const ALACRITTY_NO_BLINK: &str = "cursor.style.blinking=\"Never\"";
/// Alacritty option: start maximized.
const ALACRITTY_MAXIMIZED: &str = "window.startup_mode=\"Maximized\"";

/// How long to wait for a server to start listening.
const READY_TIMEOUT: Duration = Duration::from_secs(5);
/// How often to look for the server's socket while waiting.
const READY_POLL: Duration = Duration::from_millis(10);

/// Why a target could not be checked, started or kept running.
#[derive(Debug, thiserror::Error)]
pub enum TargetError {
    /// The Alacritty binary is missing.
    #[error(
        "alacritty not found (looked for `{}`); install it or build the spike benchmark tools \
         (spike/bench/README.md)",
        bin.display()
    )]
    AlacrittyNotFound {
        /// The binary that was looked for.
        bin: PathBuf,
    },
    /// A spike binary is missing.
    #[error(
        "spike binaries not found ({}, {}); run `cd spike && cargo build --release`",
        server.display(),
        client.display()
    )]
    SpikeNotFound {
        /// The server binary.
        server: PathBuf,
        /// The client binary.
        client: PathBuf,
    },
    /// A Jetty binary is missing.
    #[error(
        "jetty binaries not found ({}, {}); build them with {JETTY_BUILD}",
        server.display(),
        client.display()
    )]
    JettyNotFound {
        /// The server binary.
        server: PathBuf,
        /// The client binary.
        client: PathBuf,
    },
    /// A child process could not be started.
    #[error("starting {name} ({program})")]
    Spawn {
        /// The child's name.
        name: String,
        /// The program that failed to start.
        program: String,
        /// Why.
        #[source]
        source: io::Error,
    },
    /// A child process has exited, so keys typed now would go elsewhere.
    #[error("{name} exited early ({status})")]
    Exited {
        /// The child's name.
        name: String,
        /// How it ended.
        status: ExitStatus,
    },
    /// A server did not start listening in time.
    #[error("{server} did not start listening within {within:?}")]
    NotListening {
        /// The server's name.
        server: String,
        /// How long it was given.
        within: Duration,
    },
    /// A file or directory operation failed.
    #[error("{context}")]
    Io {
        /// What was being done.
        context: &'static str,
        /// Why it failed.
        #[source]
        source: io::Error,
    },
    /// Writing the probe's samples beside the launch's trace failed.
    #[error("writing the samples to {}", path.display())]
    SampleLog {
        /// The probe log.
        path: PathBuf,
        /// Why.
        #[source]
        source: io::Error,
    },
    /// Copying the launch's logs out of its private directory failed.
    #[error("copying the Jetty logs to {}", to.display())]
    CopyLogs {
        /// The file they were to be copied to.
        to: PathBuf,
        /// Why.
        #[source]
        source: io::Error,
    },
    /// A Jetty launch failed; its server and client logs are copied to `log`.
    #[error(
        "launching Jetty failed; the server and client logs are copied to {}{}",
        log.display(),
        copy_note(copy.as_deref())
    )]
    JettyLaunch {
        /// Where the launch's logs go when it ends.
        log: PathBuf,
        /// Why the logs could not be copied there after all, if so.
        copy: Option<Box<TargetError>>,
        /// What failed.
        #[source]
        source: Box<TargetError>,
    },
}

/// ` (but copying them failed: ...)` for a failed copy, else nothing.
fn copy_note(copy: Option<&TargetError>) -> String {
    copy.map_or_else(String::new, |e| {
        let mut text = format!(" (but {e}");
        let mut source = std::error::Error::source(e);
        while let Some(inner) = source {
            text.push_str(": ");
            text.push_str(&inner.to_string());
            source = inner.source();
        }
        text.push(')');
        text
    })
}

impl TargetError {
    fn io(context: &'static str) -> impl FnOnce(io::Error) -> Self {
        move |source| Self::Io { context, source }
    }
}

/// What one run's launches share: the count that numbers the Jetty trace
/// files and the count that names spike sockets. The composition root makes
/// one, so every [`Launcher`] of the run (both sides of a comparison) counts
/// on the same numbers and the trace folder is emptied once.
#[derive(Debug, Default)]
pub struct Launches {
    /// Jetty launches so far.
    jetty: Cell<usize>,
    /// Socket names handed out so far.
    sockets: Cell<usize>,
}

impl Launches {
    /// `target` as a [`Launch`] that counts on `self`.
    #[must_use]
    pub fn launcher<'a>(&'a self, target: &'a Target) -> Launcher<'a> {
        Launcher {
            target,
            launches: self,
        }
    }

    /// The next Jetty launch's files ([`trace_logs`]): the file its logs are
    /// copied to, and its probe log; `<n>` counts Jetty launches of this
    /// run. The first launch empties `trace_dir`, so it holds one run's
    /// launches only.
    ///
    /// # Errors
    /// [`TargetError::Io`] if the folder cannot be emptied or created.
    fn next_trace_logs(&self, trace_dir: &Path) -> Result<(PathBuf, PathBuf), TargetError> {
        let n = self.jetty.get() + 1;
        self.jetty.set(n);
        if n == 1 {
            match std::fs::remove_dir_all(trace_dir) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => {
                    return Err(TargetError::io("emptying the trace folder")(e));
                }
                _ => {}
            }
        }
        std::fs::create_dir_all(trace_dir).map_err(TargetError::io("creating the trace folder"))?;
        Ok(trace_logs(trace_dir, n))
    }

    /// A socket name no other spawn (in this or another probe process) uses.
    fn socket_name(&self) -> String {
        let n = self.sockets.get();
        self.sockets.set(n + 1);
        format!("latency-probe-{}-{n}", std::process::id())
    }
}

/// A [`Target`] that launches on a run's [`Launches`].
#[derive(Debug, Clone, Copy)]
pub struct Launcher<'a> {
    target: &'a Target,
    launches: &'a Launches,
}

/// A terminal to measure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// Alacritty, the reference terminal.
    Alacritty {
        /// The `alacritty` binary (a path, or a bare name looked up on `PATH`).
        bin: PathBuf,
    },
    /// The v0 spike: a server owning the PTY plus a client window.
    Spike {
        /// The `spike-server` binary.
        server: PathBuf,
        /// The `spike_client` binary.
        client: PathBuf,
    },
    /// Jetty: a server owning the PTY plus a client window, run in a private
    /// XDG environment (see [`jetty_env`]) so a running Jetty is never touched,
    /// with the latency trace on. Their logs (stderr) go to the private root
    /// and are copied to `trace_dir` when the launch ends.
    Jetty {
        /// The `jetty-server` binary.
        server: PathBuf,
        /// The `jetty` client binary.
        client: PathBuf,
        /// Where each launch's logs are copied, as `jetty-<n>.log`, and its
        /// samples written, as `probe-<n>.log`; emptied at this process's
        /// first launch.
        trace_dir: PathBuf,
    },
    /// Any shell command that opens a terminal window and stays in the
    /// foreground until killed.
    Command(String),
}

/// A program and its arguments, ready to run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandLine {
    /// The program to run.
    pub program: OsString,
    /// Its arguments.
    pub args: Vec<OsString>,
}

impl CommandLine {
    fn new(program: impl Into<OsString>, args: &[&str]) -> Self {
        Self {
            program: program.into(),
            args: args.iter().map(OsString::from).collect(),
        }
    }
}

impl Target {
    /// The preset called `name` (one of [`PRESETS`]), with binaries resolved
    /// under `repo_root`; `None` for an unknown name.
    ///
    /// `alacritty` uses [`BUNDLED_ALACRITTY`] if that file exists, else
    /// `alacritty` from `PATH`. `spike` and `jetty` use the release binaries
    /// whether or not they exist; [`check`](Self::check) reports missing ones.
    #[must_use]
    pub fn preset(name: &str, repo_root: &Path) -> Option<Self> {
        match name {
            "alacritty" => {
                let bundled = repo_root.join(BUNDLED_ALACRITTY);
                let bin = if bundled.is_file() {
                    bundled
                } else {
                    PathBuf::from("alacritty")
                };
                Some(Self::Alacritty { bin })
            }
            "spike" => Some(Self::Spike {
                server: repo_root.join(SPIKE_SERVER),
                client: repo_root.join(SPIKE_CLIENT),
            }),
            "jetty" => Some(Self::Jetty {
                server: repo_root.join(JETTY_SERVER),
                client: repo_root.join(JETTY_CLIENT),
                trace_dir: repo_root.join(JETTY_TRACE_DIR),
            }),
            _ => None,
        }
    }

    /// Runs `path` as the Alacritty binary when this is the `alacritty` preset
    /// and `path` is given; any other target, or `None`, is returned unchanged.
    #[must_use]
    pub fn with_alacritty(self, path: Option<&Path>) -> Self {
        match (self, path) {
            (Self::Alacritty { .. }, Some(bin)) => Self::Alacritty {
                bin: bin.to_path_buf(),
            },
            (target, _) => target,
        }
    }

    /// The preset called `spec`, or else `spec` as a shell command.
    #[must_use]
    pub fn parse(spec: &str, repo_root: &Path) -> Self {
        Self::preset(spec, repo_root).unwrap_or_else(|| Self::Command(spec.to_owned()))
    }

    /// A short name for messages: the preset name, or the command.
    #[must_use]
    pub fn label(&self) -> &str {
        match self {
            Self::Alacritty { .. } => "alacritty",
            Self::Spike { .. } => "spike",
            Self::Jetty { .. } => "jetty",
            Self::Command(cmd) => cmd,
        }
    }

    /// For the Alacritty preset, which binary runs and its version, as
    /// `alacritty binary: <path> (<version>)`: the preset falls back to
    /// `PATH`, so results should say which build was measured. Runs
    /// `<path> --version`. `None` for other targets.
    #[must_use]
    pub fn identify(&self) -> Option<String> {
        let Self::Alacritty { bin } = self else {
            return None;
        };
        let Some(path) = resolve_program(bin, std::env::var_os("PATH").as_deref()) else {
            return Some(format!("alacritty binary: {} (not found)", bin.display()));
        };
        let line = version_line(&path);
        let version = Command::new(&line.program)
            .args(&line.args)
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .map_or_else(
                |e| format!("version unknown: {e}"),
                |out| first_line(&out.stdout),
            );
        Some(format!("alacritty binary: {} ({version})", path.display()))
    }

    /// Checks that the target's binaries exist, so a missing build is
    /// reported before the screen-share dialog rather than after it.
    ///
    /// # Errors
    /// [`TargetError::AlacrittyNotFound`], [`TargetError::SpikeNotFound`] or
    /// [`TargetError::JettyNotFound`], whose messages say how to get the
    /// binary. A [`Target::Command`] is not checked (`sh` reports it).
    pub fn check(&self) -> Result<(), TargetError> {
        match self {
            Self::Alacritty { bin } if !program_exists(bin) => {
                Err(TargetError::AlacrittyNotFound { bin: bin.clone() })
            }
            Self::Spike { server, client } if !server.is_file() || !client.is_file() => {
                Err(TargetError::SpikeNotFound {
                    server: server.clone(),
                    client: client.clone(),
                })
            }
            Self::Jetty { server, client, .. } if !server.is_file() || !client.is_file() => {
                Err(TargetError::JettyNotFound {
                    server: server.clone(),
                    client: client.clone(),
                })
            }
            _ => Ok(()),
        }
    }

    /// Starts the target, maximized if `maximized`.
    ///
    /// For the spike and Jetty this starts the server, waits until it listens
    /// (up to 5 s), then starts the client. Jetty runs in a private
    /// temporary directory that [`Running`] removes after it kills the
    /// children. If any step fails, children already
    /// started are killed before the error returns.
    ///
    /// `launches` numbers the launch's files and sockets.
    ///
    /// # Errors
    /// A [`TargetError`]: a child that will not start, a server that never
    /// listens or exits, or a failed file operation. A failed Jetty launch
    /// comes back as [`TargetError::JettyLaunch`], naming its logs.
    pub fn spawn(&self, launches: &Launches, maximized: bool) -> Result<Running, TargetError> {
        let mut running = Running {
            children: Vec::new(),
            trace_copy: None,
            sample_log: None,
            private_root: None,
        };
        match self {
            Self::Alacritty { bin } => {
                running.start("alacritty", &alacritty_line(bin, maximized), &[], None)?;
            }
            Self::Command(cmd) => running.start(cmd, &command_line(cmd), &[], None)?,
            Self::Spike { server, client } => {
                let socket = launches.socket_name();
                let server_line = spike_server_line(server, &socket);
                running.start("spike-server", &server_line, &[], None)?;
                // Dropping `running` on an early return kills the server.
                running.wait_for_socket("spike-server", |table| socket_listed(table, &socket))?;
                running.start(
                    "spike_client",
                    &spike_client_line(client, &socket, maximized),
                    &[],
                    None,
                )?;
            }
            Self::Jetty {
                server,
                client,
                trace_dir,
            } => {
                let dir = tempfile::TempDir::new()
                    .map_err(TargetError::io("creating Jetty's private directory"))?;
                let root = dir.path().to_path_buf();
                // Removed after `Running::drop` has killed the children.
                running.private_root = Some(dir);
                let env = jetty_env(
                    &root,
                    std::env::var_os("WAYLAND_DISPLAY").as_deref(),
                    std::env::var_os("XDG_RUNTIME_DIR").as_deref(),
                );
                prepare_jetty_root(&root)?;
                let logs = JETTY_LOGS.map(|name| root.join(name));
                let (copy_to, sample_log) = launches.next_trace_logs(trace_dir)?;
                running.trace_copy = Some((logs.to_vec(), copy_to.clone()));
                running.sample_log = Some(sample_log);
                let socket = root.join(JETTY_SOCKET);
                let [server_log, client_log] = &logs;
                // The private root goes when `running` drops, after the logs
                // are copied to `copy_to`: a failure names that file.
                running
                    .start(
                        "jetty-server",
                        &jetty_server_line(server),
                        &env,
                        Some(server_log),
                    )
                    .and_then(|()| {
                        running.wait_for_socket("jetty-server", |table| {
                            path_socket_listening(table, &socket)
                        })
                    })
                    .and_then(|()| {
                        let client_line = jetty_client_line(client, maximized);
                        running.start("jetty", &client_line, &env, Some(client_log))
                    })
                    .map_err(|source| TargetError::JettyLaunch {
                        log: copy_to.clone(),
                        // The logs are copied now, so a failed copy is told
                        // here: the drop that would do it cannot report.
                        copy: running.shutdown().err().map(Box::new),
                        source: Box::new(source),
                    })?;
            }
        }
        Ok(running)
    }
}

impl Launch for Launcher<'_> {
    type Running = Running;

    fn label(&self) -> &str {
        self.target.label()
    }

    fn launch(&self, maximized: bool) -> Result<Running, TargetError> {
        self.target.spawn(self.launches, maximized)
    }
}

impl Alive for Running {
    fn check_alive(&mut self) -> Result<(), TargetError> {
        Running::check_alive(self)
    }

    /// Writes `samples` to this launch's probe log, one
    /// `injected=<ns> seen=<ns>` line each.
    fn record_samples(&mut self, samples: &[SampleTimes]) -> Result<(), TargetError> {
        let Some(log) = &self.sample_log else {
            return Ok(());
        };
        let write = || -> io::Result<()> {
            let mut out = io::BufWriter::new(File::create(log)?);
            for sample in samples {
                writeln!(out, "{sample}")?;
            }
            out.flush()
        };
        write().map_err(|source| TargetError::SampleLog {
            path: log.clone(),
            source,
        })
    }

    fn stop(mut self) -> Result<(), TargetError> {
        self.shutdown()
    }
}

/// True if `bin` is an existing file, or a bare name found on `PATH`.
fn program_exists(bin: &Path) -> bool {
    resolve_program(bin, std::env::var_os("PATH").as_deref()).is_some()
}

/// The file `bin` names: `bin` itself if it is a path to an existing file,
/// else the first directory in `path_var` (a `PATH` value) holding it.
fn resolve_program(bin: &Path, path_var: Option<&OsStr>) -> Option<PathBuf> {
    if bin.components().count() > 1 {
        return bin.is_file().then(|| bin.to_path_buf());
    }
    std::env::split_paths(path_var?)
        .map(|dir| dir.join(bin))
        .find(|candidate| candidate.is_file())
}

/// `bin --version`.
fn version_line(bin: &Path) -> CommandLine {
    CommandLine::new(bin, &["--version"])
}

/// The first line of a program's output, trimmed.
fn first_line(output: &[u8]) -> String {
    String::from_utf8_lossy(output)
        .lines()
        .next()
        .unwrap_or_default()
        .trim()
        .to_owned()
}

/// Alacritty running [`SHELL`], cursor blink off, optionally maximized.
fn alacritty_line(bin: &Path, maximized: bool) -> CommandLine {
    let mut args = vec!["-o", ALACRITTY_NO_BLINK];
    if maximized {
        args.extend(["-o", ALACRITTY_MAXIMIZED]);
    }
    args.push("-e");
    args.extend(SHELL);
    CommandLine::new(bin, &args)
}

/// The spike server on `socket`, running [`SHELL`].
fn spike_server_line(server: &Path, socket: &str) -> CommandLine {
    let mut args = vec!["--socket", socket, "--"];
    args.extend(SHELL);
    CommandLine::new(server, &args)
}

/// The spike client connecting to `socket`, optionally maximized.
fn spike_client_line(client: &Path, socket: &str, maximized: bool) -> CommandLine {
    let mut args = vec!["--connect", socket];
    if maximized {
        args.push("--maximized");
    }
    CommandLine::new(client, &args)
}

/// `jetty-server` in the foreground.
fn jetty_server_line(server: &Path) -> CommandLine {
    CommandLine::new(server, &["--foreground"])
}

/// The Jetty client, optionally maximized. Never `--foreground-server`: the
/// probe starts (and later kills) the server itself.
fn jetty_client_line(client: &Path, maximized: bool) -> CommandLine {
    let mut args = Vec::new();
    if maximized {
        args.push("--maximized");
    }
    CommandLine::new(client, &args)
}

/// The environment (names and values) a Jetty process runs with under the
/// private `root`: its own runtime, state and config directories, so the
/// owner's Jetty server and settings are never reached; no tray helper; and
/// the latency trace on.
///
/// The one value outside `root` is `WAYLAND_DISPLAY`, the compositor's
/// socket. The private `XDG_RUNTIME_DIR` hides the real one, so a relative
/// `wayland_display` is made absolute against `runtime_dir` (the real
/// runtime directory); an absolute one is kept. With no display, or a
/// relative one and no `runtime_dir`, it is left out.
fn jetty_env(
    root: &Path,
    wayland_display: Option<&OsStr>,
    runtime_dir: Option<&OsStr>,
) -> Vec<(OsString, OsString)> {
    let mut env = vec![
        ("XDG_RUNTIME_DIR".into(), root.join("run").into_os_string()),
        ("XDG_STATE_HOME".into(), root.join("state").into_os_string()),
        ("XDG_CONFIG_HOME".into(), root.join("cfg").into_os_string()),
        // The tray helper reaches the session bus through `DBUS_SESSION_BUS_ADDRESS`, which the private
        // runtime directory does not hide: it would add a second icon to the owner's tray.
        ("JETTY_TRAY".into(), "0".into()),
        // The latency split trace: the server and client log their stamps (see `JETTY_TRACE_DIR`).
        ("JETTY_LATENCY_TRACE".into(), "1".into()),
    ];
    let display = wayland_display.map(Path::new).and_then(|d| {
        if d.is_absolute() {
            Some(d.to_path_buf())
        } else {
            runtime_dir.map(|dir| Path::new(dir).join(d))
        }
    });
    if let Some(display) = display {
        env.push(("WAYLAND_DISPLAY".into(), display.into_os_string()));
    }
    env
}

/// Launch `n`'s two files in `trace_dir`: `jetty-<n>.log` (its server and
/// client logs) and `probe-<n>.log` (the probe's samples, which
/// `scripts/latency-split.sh --probe` joins with it).
fn trace_logs(trace_dir: &Path, n: usize) -> (PathBuf, PathBuf) {
    (
        trace_dir.join(format!("jetty-{n}.log")),
        trace_dir.join(format!("probe-{n}.log")),
    )
}

/// Writes the `logs` that exist, in order, into `to` (replacing it), creating
/// its directory.
fn copy_launch_logs(logs: &[PathBuf], to: &Path) -> io::Result<()> {
    if let Some(dir) = to.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut out = File::create(to)?;
    for log in logs {
        match File::open(log) {
            Ok(mut f) => {
                io::copy(&mut f, &mut out)?;
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

/// The settings file that makes Jetty's terminals run [`SHELL`].
fn jetty_config_toml() -> String {
    format!("shell = {SHELL:?}\n")
}

/// Creates the private directories under `root` and the settings file.
fn prepare_jetty_root(root: &Path) -> Result<(), TargetError> {
    let prepare = || -> io::Result<()> {
        let run = root.join("run");
        std::fs::create_dir_all(&run)?;
        // The server refuses a runtime directory others can use.
        std::fs::set_permissions(&run, std::fs::Permissions::from_mode(0o700))?;
        std::fs::create_dir_all(root.join("state"))?;
        let cfg = root.join("cfg/jetty");
        std::fs::create_dir_all(&cfg)?;
        std::fs::write(cfg.join("config.toml"), jetty_config_toml())
    };
    prepare().map_err(TargetError::io("preparing Jetty's private directory"))
}

/// `cmd` run by `sh -c`.
fn command_line(cmd: &str) -> CommandLine {
    CommandLine::new("sh", &["-c", cmd])
}

/// True if the `/proc/net/unix` table lists abstract socket `name`.
///
/// `interprocess` maps a namespaced name to the Linux abstract namespace
/// unchanged; the table shows it as `@name` in the last (path) column.
fn socket_listed(table: &str, name: &str) -> bool {
    table.lines().skip(1).any(|line| {
        line.split_whitespace()
            .nth(7)
            .and_then(|path| path.strip_prefix('@'))
            == Some(name)
    })
}

/// True if the `/proc/net/unix` table lists a socket bound at `path` that is
/// listening: its flags (4th column) carry `__SO_ACCEPTCON` (`00010000`, set
/// by `listen()`) and its state (6th) is unconnected (`01`). A socket that is
/// only bound has flags `00000000`.
fn path_socket_listening(table: &str, path: &Path) -> bool {
    table.lines().skip(1).any(|line| {
        let cols: Vec<&str> = line.split_whitespace().collect();
        cols.get(3) == Some(&"00010000")
            && cols.get(5) == Some(&"01")
            && cols.get(7).map(Path::new) == Some(path)
    })
}

/// The [`Command`] for `line` with `env` set on top of the inherited
/// environment: no stdin, stdout discarded (stderr kept for diagnostics), in
/// a new process group.
fn command(line: &CommandLine, env: &[(OsString, OsString)]) -> Command {
    let mut cmd = Command::new(&line.program);
    cmd.envs(env.iter().map(|(k, v)| (k, v)))
        .args(&line.args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .process_group(0);
    cmd
}

/// A started target. Dropping it kills and reaps every child, last started
/// first (a client before its server), with each child's whole process group.
pub struct Running {
    /// `(name, child)` in start order; each child leads its process group.
    children: Vec<(String, Child)>,
    /// Jetty's logs in the private root and the file they are copied to once
    /// the children are gone.
    trace_copy: Option<(Vec<PathBuf>, PathBuf)>,
    /// Where the probe's samples for this launch go (`probe-<n>.log`, beside
    /// the launch's `jetty-<n>.log`); `None` for targets without a trace.
    sample_log: Option<PathBuf>,
    /// Jetty's private directory. Last, so it is removed after
    /// [`Drop::drop`] has killed the children that use it.
    private_root: Option<tempfile::TempDir>,
}

impl Running {
    /// Starts `line` as one more child named `name`, with `env` added and
    /// its stderr written to `log` if given (else inherited).
    fn start(
        &mut self,
        name: &str,
        line: &CommandLine,
        env: &[(OsString, OsString)],
        log: Option<&Path>,
    ) -> Result<(), TargetError> {
        let mut cmd = command(line, env);
        if let Some(log) = log {
            cmd.stderr(File::create(log).map_err(TargetError::io("creating a child's log"))?);
        }
        let child = cmd.spawn().map_err(|source| TargetError::Spawn {
            name: name.to_owned(),
            program: line.program.to_string_lossy().into_owned(),
            source,
        })?;
        self.children.push((name.to_owned(), child));
        Ok(())
    }

    /// Waits until `listening` accepts the `/proc/net/unix` table, failing if
    /// a child exits or [`READY_TIMEOUT`] passes; `server` names the server
    /// in the error.
    fn wait_for_socket(
        &mut self,
        server: &str,
        listening: impl Fn(&str) -> bool,
    ) -> Result<(), TargetError> {
        let deadline = Instant::now() + READY_TIMEOUT;
        loop {
            self.check_alive()?;
            let table = std::fs::read_to_string("/proc/net/unix")
                .map_err(TargetError::io("reading /proc/net/unix"))?;
            if listening(&table) {
                return Ok(());
            }
            if Instant::now() >= deadline {
                return Err(TargetError::NotListening {
                    server: server.to_owned(),
                    within: READY_TIMEOUT,
                });
            }
            thread::sleep(READY_POLL);
        }
    }

    /// Checks that no child has exited (a dead target means typed keys would
    /// go to some other window).
    ///
    /// # Errors
    /// [`TargetError::Exited`] naming the child and its exit status, or
    /// [`TargetError::Io`] if querying a child failed.
    pub fn check_alive(&mut self) -> Result<(), TargetError> {
        for (name, child) in &mut self.children {
            let status = child
                .try_wait()
                .map_err(TargetError::io("querying a child process"))?;
            if let Some(status) = status {
                return Err(TargetError::Exited {
                    name: name.clone(),
                    status,
                });
            }
        }
        Ok(())
    }

    /// Kills and reaps every child, last started first, then copies the
    /// Jetty logs out of the private root. Does each once: a second call, and
    /// the drop after it, do nothing.
    ///
    /// # Errors
    /// [`TargetError::CopyLogs`] if the copy failed; the children are gone
    /// either way, and a failed copy loses only the trace.
    fn shutdown(&mut self) -> Result<(), TargetError> {
        for (_, mut child) in self.children.drain(..).rev() {
            // The child leads its own group (`process_group(0)`), so its pid
            // is the group id. The kernel doesn't reuse a pid while it is
            // still some group's id, so this can't hit an unrelated group
            // unless the whole group is gone. An error means the group is
            // gone; then fall back to the child alone. Nothing to report
            // from either.
            let group = Pid::from_child(&child);
            if kill_process_group(group, Signal::KILL).is_err() {
                let _ = child.kill();
            }
            let _ = child.wait();
        }
        // Before the private root goes.
        match self.trace_copy.take() {
            Some((logs, to)) => {
                copy_launch_logs(&logs, &to).map_err(|source| TargetError::CopyLogs { to, source })
            }
            None => Ok(()),
        }
    }
}

impl Drop for Running {
    /// Kills the children on every path. A launch stopped by
    /// [`Alive::stop`] has nothing left to do here; one that is dropped
    /// (a failed start, an early return) loses a failed log copy, as the
    /// error it is already returning names the file.
    fn drop(&mut self) {
        let _ = self.shutdown();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `err` and its sources, outermost first, as one line.
    fn chain(err: &dyn std::error::Error) -> String {
        let mut text = err.to_string();
        let mut source = err.source();
        while let Some(inner) = source {
            text.push_str(": ");
            text.push_str(&inner.to_string());
            source = inner.source();
        }
        text
    }

    fn strings(line: &CommandLine) -> Vec<String> {
        std::iter::once(&line.program)
            .chain(&line.args)
            .map(|s| s.to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn preset_names() {
        let root = tempfile::tempdir().unwrap();
        assert!(Target::preset("alacritty", root.path()).is_some());
        assert!(Target::preset("spike", root.path()).is_some());
        assert!(Target::preset("nope", root.path()).is_none());
    }

    #[test]
    fn alacritty_preset_prefers_bundled_binary() {
        let root = tempfile::tempdir().unwrap();
        assert_eq!(
            Target::preset("alacritty", root.path()),
            Some(Target::Alacritty {
                bin: PathBuf::from("alacritty")
            })
        );
        let bundled = root.path().join(BUNDLED_ALACRITTY);
        std::fs::create_dir_all(bundled.parent().unwrap()).unwrap();
        std::fs::write(&bundled, b"").unwrap();
        assert_eq!(
            Target::preset("alacritty", root.path()),
            Some(Target::Alacritty { bin: bundled })
        );
    }

    #[test]
    fn explicit_alacritty_path_overrides_the_preset() {
        let root = tempfile::tempdir().unwrap();
        let pinned = Path::new("/pinned/alacritty");
        let preset = Target::preset("alacritty", root.path()).unwrap();
        assert_eq!(
            preset.clone().with_alacritty(Some(pinned)),
            Target::Alacritty {
                bin: pinned.to_path_buf()
            }
        );
        assert_eq!(preset.clone().with_alacritty(None), preset);
        let spike = Target::preset("spike", Path::new("/repo")).unwrap();
        assert_eq!(spike.clone().with_alacritty(Some(pinned)), spike);
    }

    #[test]
    fn spike_preset_points_at_release_binaries() {
        let root = Path::new("/repo");
        assert_eq!(
            Target::preset("spike", root),
            Some(Target::Spike {
                server: root.join("spike/target/release/spike-server"),
                client: root.join("spike/target/release/spike_client"),
            })
        );
    }

    #[test]
    fn jetty_preset_resolves_release_binaries() {
        let root = Path::new("/repo");
        let target = Target::preset("jetty", root).unwrap();
        assert_eq!(
            target,
            Target::Jetty {
                server: root.join("target/release/jetty-server"),
                client: root.join("target/release/jetty"),
                trace_dir: root.join("target/gate/latency-trace"),
            }
        );
        assert_eq!(target.label(), "jetty");
        assert!(PRESETS.contains(&"jetty"));
    }

    fn env_value(env: &[(OsString, OsString)], name: &str) -> Option<PathBuf> {
        env.iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| PathBuf::from(v))
    }

    #[test]
    fn jetty_env_turns_on_the_latency_trace() {
        let env = jetty_env(Path::new("/tmp/probe-root"), None, None);
        let trace = env.iter().find(|(name, _)| name == "JETTY_LATENCY_TRACE");
        assert_eq!(trace.map(|(_, v)| v.as_os_str()), Some(OsStr::new("1")));
    }

    #[test]
    fn launch_logs_are_copied_server_first_into_one_file() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("root");
        std::fs::create_dir_all(&root).unwrap();
        let [server, client] = JETTY_LOGS.map(|name| root.join(name));
        std::fs::write(&server, "server line\n").unwrap();
        std::fs::write(&client, "client line\n").unwrap();
        let to = dir.path().join("trace/jetty-1.log");
        copy_launch_logs(&[server.clone(), client.clone()], &to).unwrap();
        assert_eq!(
            std::fs::read_to_string(&to).unwrap(),
            "server line\nclient line\n"
        );
        // A log a child never wrote (it failed to start) is skipped.
        std::fs::remove_file(&client).unwrap();
        copy_launch_logs(&[server, client], &to).unwrap();
        assert_eq!(std::fs::read_to_string(&to).unwrap(), "server line\n");
    }

    #[test]
    fn a_launch_numbers_its_probe_log_like_its_jetty_log() {
        let dir = Path::new("/tmp/trace");
        assert_eq!(
            trace_logs(dir, 3),
            (dir.join("jetty-3.log"), dir.join("probe-3.log"))
        );
    }

    #[test]
    fn two_targets_in_one_run_share_the_launch_count() {
        let dir = tempfile::tempdir().unwrap();
        let trace_dir = dir.path().join("trace");
        std::fs::create_dir_all(&trace_dir).unwrap();
        std::fs::write(trace_dir.join("jetty-1.log"), "an earlier run's").unwrap();
        let jetty = |name: &str| Target::Jetty {
            server: dir.path().join(format!("{name}-server")),
            client: dir.path().join(format!("{name}-client")),
            trace_dir: trace_dir.clone(),
        };
        let (a, b) = (jetty("a"), jetty("b"));
        let launches = Launches::default();
        let (
            Target::Jetty {
                trace_dir: a_dir, ..
            },
            Target::Jetty {
                trace_dir: b_dir, ..
            },
        ) = (&a, &b)
        else {
            unreachable!("both are Jetty targets");
        };
        let first = launches.next_trace_logs(a_dir).unwrap();
        // The folder was emptied for this run's first launch.
        assert!(!trace_dir.join("jetty-1.log").exists());
        std::fs::write(&first.0, "launch one's logs").unwrap();
        let second = launches.next_trace_logs(b_dir).unwrap();
        // The second target's launch is the run's second, and it left the
        // first's files alone: the folder is emptied once per run.
        assert_eq!(first, trace_logs(&trace_dir, 1));
        assert_eq!(second, trace_logs(&trace_dir, 2));
        assert_eq!(
            std::fs::read_to_string(&first.0).unwrap(),
            "launch one's logs"
        );
        // A run of its own starts again at 1 and empties the folder again.
        let next_run = Launches::default();
        assert_eq!(
            next_run.next_trace_logs(&trace_dir).unwrap(),
            trace_logs(&trace_dir, 1)
        );
        assert!(!first.0.exists());
    }

    #[test]
    fn stop_reports_logs_it_could_not_copy() {
        let dir = tempfile::tempdir().unwrap();
        let blocker = dir.path().join("a-file");
        std::fs::write(&blocker, "").unwrap();
        // The copy's directory would sit under a plain file.
        let to = blocker.join("jetty-1.log");
        let running = Running {
            children: Vec::new(),
            trace_copy: Some((Vec::new(), to.clone())),
            sample_log: None,
            private_root: None,
        };
        let err = running.stop().unwrap_err();
        assert!(
            matches!(&err, TargetError::CopyLogs { to: t, .. } if *t == to),
            "{err:?}"
        );
    }

    #[test]
    fn samples_are_written_to_the_launch_probe_log() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("probe-1.log");
        let mut running = Running {
            children: Vec::new(),
            trace_copy: None,
            sample_log: Some(log.clone()),
            private_root: None,
        };
        let samples = [
            SampleTimes {
                injected: 100,
                seen: Some(250),
            },
            SampleTimes {
                injected: 400,
                seen: None,
            },
        ];
        running.record_samples(&samples).unwrap();
        assert_eq!(
            std::fs::read_to_string(&log).unwrap(),
            "injected=100 seen=250\ninjected=400 seen=none\n"
        );
        // A launch without a trace keeps nothing.
        let mut untraced = Running {
            children: Vec::new(),
            trace_copy: None,
            sample_log: None,
            private_root: None,
        };
        untraced.record_samples(&samples).unwrap();
    }

    #[test]
    fn jetty_env_disables_the_tray_helper() {
        let env = jetty_env(Path::new("/tmp/probe-root"), None, None);
        let tray = env.iter().find(|(name, _)| name == "JETTY_TRAY");
        assert_eq!(tray.map(|(_, v)| v.as_os_str()), Some(OsStr::new("0")));
    }

    #[test]
    fn jetty_env_is_private_and_wayland_absolute() {
        let root = Path::new("/tmp/probe-root");
        let env = jetty_env(
            root,
            Some(OsStr::new("wayland-0")),
            Some(OsStr::new("/run/user/1000")),
        );
        assert_eq!(env_value(&env, "XDG_RUNTIME_DIR"), Some(root.join("run")));
        assert_eq!(env_value(&env, "XDG_STATE_HOME"), Some(root.join("state")));
        assert_eq!(env_value(&env, "XDG_CONFIG_HOME"), Some(root.join("cfg")));
        assert_eq!(
            env_value(&env, "WAYLAND_DISPLAY"),
            Some(PathBuf::from("/run/user/1000/wayland-0"))
        );
        // Nothing but the compositor socket points outside the private root
        // (the tray and latency trace flags are not paths).
        for (name, value) in &env {
            if !["WAYLAND_DISPLAY", "JETTY_TRAY", "JETTY_LATENCY_TRACE"]
                .contains(&name.to_str().unwrap())
            {
                assert!(Path::new(value).starts_with(root), "{name:?}");
            }
        }
        // An absolute display is kept as is.
        let env = jetty_env(
            root,
            Some(OsStr::new("/run/user/1000/wl-7")),
            Some(OsStr::new("/elsewhere")),
        );
        assert_eq!(
            env_value(&env, "WAYLAND_DISPLAY"),
            Some(PathBuf::from("/run/user/1000/wl-7"))
        );
        // A relative display with no runtime directory cannot be resolved:
        // leave it out rather than guess.
        let env = jetty_env(root, Some(OsStr::new("wayland-0")), None);
        assert_eq!(env_value(&env, "WAYLAND_DISPLAY"), None);
        let env = jetty_env(root, None, Some(OsStr::new("/run/user/1000")));
        assert_eq!(env_value(&env, "WAYLAND_DISPLAY"), None);
    }

    #[test]
    fn jetty_client_line_is_maximized() {
        let client = Path::new("/r/jetty");
        assert_eq!(
            strings(&jetty_client_line(client, true)),
            ["/r/jetty", "--maximized"]
        );
        assert_eq!(strings(&jetty_client_line(client, false)), ["/r/jetty"]);
        for max in [true, false] {
            assert!(
                !strings(&jetty_client_line(client, max)).contains(&"--foreground-server".into())
            );
        }
    }

    #[test]
    fn path_socket_listening_requires_listen_flag() {
        let table = "\
Num       RefCount Protocol Flags    Type St Inode Path
0000000000000000: 00000002 00000000 00010000 0001 01 4242 /t/run/jetty/server.sock
0000000000000000: 00000002 00000000 00000000 0001 01 4243 /t/bound/only.sock
0000000000000000: 00000002 00000000 00010000 0001 01 4244 /run/user/1000/bus
";
        assert!(path_socket_listening(
            table,
            Path::new("/t/run/jetty/server.sock")
        ));
        assert!(!path_socket_listening(
            table,
            Path::new("/t/bound/only.sock")
        ));
        assert!(!path_socket_listening(table, Path::new("/t/run/jetty")));
    }

    #[test]
    fn jetty_preset_config_loads_as_the_probe_shell() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(&path, jetty_config_toml()).unwrap();
        let loaded = jetty_config::load(&path, &jetty_config::Settings::default());
        // An unknown or invalid key loads as an error beside the other keys.
        assert!(loaded.errors.is_empty(), "{:?}", loaded.errors);
        // The argument list, not its text: a renamed key makes Jetty fall back
        // to the login shell; with an unknown key `load` is an `Err` instead.
        let shell: Vec<String> = SHELL.iter().map(|arg| (*arg).to_owned()).collect();
        assert_eq!(loaded.settings.shell, Some(shell));
    }

    #[test]
    fn jetty_check_names_the_build_command() {
        let target = Target::Jetty {
            server: PathBuf::from("/nonexistent/jetty-server"),
            client: PathBuf::from("/nonexistent/jetty"),
            trace_dir: PathBuf::from("/nonexistent/trace"),
        };
        let err = target.check().unwrap_err();
        assert!(matches!(err, TargetError::JettyNotFound { .. }), "{err:?}");
        assert!(err.to_string().contains("build_release_apps"), "{err}");
    }

    #[test]
    fn parse_falls_back_to_command() {
        let root = Path::new("/repo");
        assert!(matches!(Target::parse("spike", root), Target::Spike { .. }));
        assert_eq!(
            Target::parse("foot -o x=y", root),
            Target::Command("foot -o x=y".into())
        );
    }

    #[test]
    fn alacritty_args_disable_blink_and_maximize() {
        let line = alacritty_line(Path::new("/bin/alacritty"), true);
        assert_eq!(
            strings(&line),
            [
                "/bin/alacritty",
                "-o",
                "cursor.style.blinking=\"Never\"",
                "-o",
                "window.startup_mode=\"Maximized\"",
                "-e",
                "sh",
                "-c",
                "clear; exec cat > /dev/null",
            ]
        );
    }

    #[test]
    fn alacritty_no_maximize_keeps_blink_off() {
        let line = alacritty_line(Path::new("alacritty"), false);
        assert_eq!(
            strings(&line),
            [
                "alacritty",
                "-o",
                "cursor.style.blinking=\"Never\"",
                "-e",
                "sh",
                "-c",
                "clear; exec cat > /dev/null",
            ]
        );
    }

    #[test]
    fn spike_server_runs_cat_on_the_socket() {
        let line = spike_server_line(Path::new("/s/spike-server"), "sock-1");
        assert_eq!(
            strings(&line),
            [
                "/s/spike-server",
                "--socket",
                "sock-1",
                "--",
                "sh",
                "-c",
                "clear; exec cat > /dev/null",
            ]
        );
    }

    #[test]
    fn spike_client_connects_and_maximizes_on_request() {
        let client = Path::new("/s/spike_client");
        assert_eq!(
            strings(&spike_client_line(client, "sock-1", true)),
            ["/s/spike_client", "--connect", "sock-1", "--maximized"]
        );
        assert_eq!(
            strings(&spike_client_line(client, "sock-1", false)),
            ["/s/spike_client", "--connect", "sock-1"]
        );
    }

    #[test]
    fn command_runs_through_sh() {
        assert_eq!(
            strings(&command_line("foot -e cat")),
            ["sh", "-c", "foot -e cat"]
        );
    }

    #[test]
    fn socket_names_are_unique() {
        let launches = Launches::default();
        assert_ne!(launches.socket_name(), launches.socket_name());
    }

    #[test]
    fn listening_abstract_socket_is_found() {
        let table = "\
Num       RefCount Protocol Flags    Type St Inode Path
0000000000000000: 00000002 00000000 00010000 0001 01 4242 @latency-probe-7-0
0000000000000000: 00000003 00000000 00000000 0001 03 4243
0000000000000000: 00000002 00000000 00010000 0001 01 4244 /run/user/1000/bus
";
        assert!(socket_listed(table, "latency-probe-7-0"));
        assert!(!socket_listed(table, "latency-probe-7"));
        assert!(!socket_listed(table, "run/user/1000/bus"));
    }

    #[test]
    fn program_resolves_by_path_or_on_path_var() {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("alacritty");
        std::fs::write(&bin, b"").unwrap();
        let path_var = std::env::join_paths([Path::new("/nonexistent"), dir.path()]).unwrap();
        // A bare name is looked up on PATH, first match wins.
        assert_eq!(
            resolve_program(Path::new("alacritty"), Some(&path_var)),
            Some(bin.clone())
        );
        assert_eq!(resolve_program(Path::new("alacritty"), None), None);
        assert_eq!(resolve_program(Path::new("nope"), Some(&path_var)), None);
        // A path is taken as is, if the file exists.
        assert_eq!(resolve_program(&bin, None), Some(bin.clone()));
        assert_eq!(resolve_program(&dir.path().join("nope"), None), None);
    }

    #[test]
    fn version_is_asked_with_dash_dash_version() {
        assert_eq!(
            strings(&version_line(Path::new("/b/alacritty"))),
            ["/b/alacritty", "--version"]
        );
    }

    #[test]
    fn version_output_is_its_first_line() {
        assert_eq!(
            first_line(b"alacritty 0.15.1 (abc)\nmore\n"),
            "alacritty 0.15.1 (abc)"
        );
        assert_eq!(first_line(b"  x 1  "), "x 1");
        assert_eq!(first_line(b""), "");
    }

    #[test]
    fn only_alacritty_identifies_its_binary() {
        let root = Path::new("/repo");
        assert_eq!(Target::parse("spike", root).identify(), None);
        assert_eq!(Target::parse("foot", root).identify(), None);
        let missing = Target::Alacritty {
            bin: PathBuf::from("/nonexistent/alacritty"),
        };
        assert_eq!(
            missing.identify().as_deref(),
            Some("alacritty binary: /nonexistent/alacritty (not found)")
        );
    }

    fn sleeper() -> Child {
        command(
            &CommandLine {
                program: "sleep".into(),
                args: vec!["30".into()],
            },
            &[],
        )
        .spawn()
        .unwrap()
    }

    #[test]
    fn a_failed_jetty_launch_names_its_log() {
        let dir = tempfile::tempdir().unwrap();
        let trace_dir = dir.path().join("trace");
        // The server binary does not exist: the spawn fails.
        let missing = Target::Jetty {
            server: dir.path().join("no-such-server"),
            client: dir.path().join("no-such-client"),
            trace_dir: trace_dir.clone(),
        };
        let launches = Launches::default();
        let err = missing.spawn(&launches, false).err().unwrap();
        let text = chain(&err);
        assert!(text.contains("starting jetty-server"), "{text}");
        assert!(text.contains(trace_dir.to_str().unwrap()), "{text}");
        assert!(text.contains("jetty-"), "{text}");
        assert!(text.contains(".log"), "{text}");
        // The server exits at once and never listens.
        let exits = Target::Jetty {
            server: PathBuf::from("/bin/true"),
            client: dir.path().join("no-such-client"),
            trace_dir: trace_dir.clone(),
        };
        let text = chain(&exits.spawn(&launches, false).err().unwrap());
        assert!(text.contains(trace_dir.to_str().unwrap()), "{text}");
    }

    #[test]
    fn a_failed_jetty_launch_reports_a_failed_log_copy() {
        let dir = tempfile::tempdir().unwrap();
        let trace_dir = dir.path().join("trace");
        // Launch 2's log path is a directory, so copying the logs there fails.
        std::fs::create_dir_all(trace_dir.join("jetty-2.log")).unwrap();
        let target = Target::Jetty {
            server: dir.path().join("no-such-server"),
            client: dir.path().join("no-such-client"),
            trace_dir: trace_dir.clone(),
        };
        let launches = Launches::default();
        launches.jetty.set(1);
        let err = target.spawn(&launches, false).err().unwrap();
        let text = chain(&err);
        assert!(text.contains("starting jetty-server"), "{text}");
        assert!(text.contains("copying the Jetty logs"), "{text}");
        assert!(
            matches!(&err, TargetError::JettyLaunch { copy: Some(_), .. }),
            "{err:?}"
        );
    }

    #[test]
    fn running_drop_kills_and_reaps_children() {
        let (a, b) = (sleeper(), sleeper());
        let pids = [a.id(), b.id()];
        let mut running = Running {
            children: vec![("a".into(), a), ("b".into(), b)],
            trace_copy: None,
            sample_log: None,
            private_root: None,
        };
        running.check_alive().unwrap();
        drop(running);
        for pid in pids {
            assert!(!Path::new(&format!("/proc/{pid}")).exists(), "{pid}");
        }
    }
}
