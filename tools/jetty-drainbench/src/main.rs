//! `jetty-drainbench`: how fast a jetty server drains a PTY flood, with no
//! desktop.
//!
//! Each run starts the server library in-process (private runtime and state
//! dirs, real PTYs, the default scrollback), attaches a non-GUI client that
//! acknowledges every `TermUpdate` with `FrameDone` as soon as it arrives,
//! resizes the terminal to the benchmark grid (103x28 by default, the v0
//! spike's grid and the windowed scripts' `--grid`), and then releases the
//! shell command
//!
//! ```sh
//! read x; s=$(date +%s%N); cat FILE; e=$(date +%s%N); echo $s $e >> OUT
//! ```
//!
//! (`--cmd CMD` replaces `cat FILE` with any shell command.) The drain time
//! is `e - s`, measured inside the terminal, the same method as the Plan A
//! gate diagnosis. Prints every run and the median. With `--thread-stats`
//! the shell command ends with `read y`, so the shell (and the terminal's
//! reader thread) stays alive after the timestamps are written; the run
//! snapshots `/proc/self/task` just before releasing the shell and again once
//! the timestamps are in, prints per-thread CPU time and context switches
//! between the two, and only then sends the second newline.
//!
//! ```text
//! jetty-drainbench [--runs N] [--grid COLSxROWS] [--hz HZ] [--scrollback N] [--thread-stats] [--services] (FILE | --cmd CMD)
//! jetty-drainbench --idle SECS [--terminals N] [--services] [--cwd DIR] [--cmd CMD]
//! ```
//!
//! `--idle SECS` measures an idle server instead of a drain (the total counts every thread of this process,
//! including the bench's own in-process client threads; the per-thread lines let the reader exclude them): it opens
//! `--terminals` tabs (default 1) running `--cmd` (default `sleep infinity`)
//! in `--cwd` (default the current folder), settles for 5 s, snapshots the
//! threads, waits `SECS`, and prints every active thread's CPU time and
//! context switches over that window plus their total as a percentage of one
//! core.
//!
//! By default the server is lean: `NoContext`, `NoAgents`, no shell
//! integration. `--services`, in either mode, runs it with the services
//! `jetty-server` composes, built by the same code (`jetty_server_app::compose`,
//! see [`services`]); the run's first line says `services on` or `off`. The
//! help text ([`SERVICES_HELP`]) says what that measures and what it cannot.
//! The agent host never offers or writes a change to Claude Code's
//! `settings.json`.
//!
//! Profile with, for example, `perf record -m 16 -F 2999 -p <pid>` while it
//! runs; the reader thread is `jetty-pty-read-<id>`.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, bail};
use jetty_agents::ClaudeConfig;
use jetty_persist::JsonSessionStore;
use jetty_platform::{Stream, connect_at, listen_at, runtime_dir_in, socket_path_in};
use jetty_protocol::{
    AttachTo, ClientMsg, FrameReader, LayoutNode, PROTO_VERSION, ServerMsg, TerminalId,
    WorkspaceView, write_msg,
};
use jetty_pty::PtySpawner;
use jetty_server::{QueueBudget, ServerConfig, run};
use jetty_server_app::{Composition, OnFailure, Services, compose};

const USAGE: &str = "usage: jetty-drainbench [--runs N] [--grid COLSxROWS] [--hz HZ] [--scrollback N] [--thread-stats] [--services] (FILE | --cmd CMD)\n       jetty-drainbench --idle SECS [--terminals N] [--services] [--cwd DIR] [--cmd CMD]";
/// What `--services` measures and what it cannot; printed by `--help`.
const SERVICES_HELP: &str = "\
--services runs the server with the services jetty-server composes, built by the same code: the git
context host, the agent host (Claude Code and generic adapters, a consent store and hook socket in this
run's temporary folders) and shell integration on. Without it the server has none of them. It measures
what they add to the output path: the agent host and the context host following each terminal's
foreground process and folder, and the terminal environment they set. It cannot measure the shell
integration scripts: the workload runs under `sh -c`, and only bash, zsh and fish started with no
arguments but -l, --login or -i get a script, so no prompt or command marks (OSC 133) are emitted and
command tracking stays idle. Claude Code's config folder (CLAUDE_CONFIG_DIR, else ~/.claude) is read, never
written: the bench gives the agent host no hook command, so no settings.json change is offered or made.";
/// Longest any one step may take before the run is abandoned.
const STEP_TIMEOUT: Duration = Duration::from_secs(120);

/// What the terminal's shell runs between the two timestamps.
#[derive(Debug, PartialEq, Eq)]
enum Workload {
    /// `cat FILE`.
    Cat(PathBuf),
    /// An arbitrary shell command.
    Cmd(String),
    /// `--idle`: no timed workload; measure the idle server instead.
    Idle(Idle),
}

/// `--idle SECS` and its options.
#[derive(Debug, PartialEq, Eq)]
struct Idle {
    /// How long the measured window lasts, after the 5 s settle.
    secs: u64,
    /// Terminals (tabs) to open.
    terminals: usize,
    /// The folder the terminals start in; `None` is the current folder.
    cwd: Option<PathBuf>,
    /// What each terminal runs.
    cmd: String,
}

#[derive(Debug)]
struct Args {
    runs: usize,
    cols: u16,
    rows: u16,
    hz: f32,
    scrollback: usize,
    thread_stats: bool,
    /// Compose the server's services as `jetty-server` does.
    services: bool,
    workload: Workload,
}

fn parse_args() -> anyhow::Result<Args> {
    let mut args = parse_args_from(std::env::args().skip(1))?;
    if let Workload::Cat(path) = &mut args.workload {
        *path = path.canonicalize().context("the FILE to cat")?;
    }
    Ok(args)
}

fn parse_args_from(mut it: impl Iterator<Item = String>) -> anyhow::Result<Args> {
    let mut args = Args {
        runs: 5,
        cols: 103,
        rows: 28,
        hz: 60.0,
        scrollback: 10_000,
        thread_stats: false,
        services: false,
        workload: Workload::Cmd(String::new()),
    };
    let mut file = None;
    let mut cmd = None;
    let mut idle_secs: Option<u64> = None;
    let mut terminals: Option<usize> = None;
    let mut cwd: Option<PathBuf> = None;
    while let Some(a) = it.next() {
        let mut value = || {
            it.next()
                .with_context(|| format!("{a} needs a value\n{USAGE}"))
        };
        match a.as_str() {
            "--runs" => args.runs = value()?.parse().context("--runs")?,
            "--hz" => args.hz = value()?.parse().context("--hz")?,
            "--scrollback" => args.scrollback = value()?.parse().context("--scrollback")?,
            "--thread-stats" => args.thread_stats = true,
            "--cmd" => cmd = Some(value()?),
            "--idle" => idle_secs = Some(value()?.parse().context("--idle")?),
            "--terminals" => terminals = Some(value()?.parse().context("--terminals")?),
            "--services" => args.services = true,
            "--cwd" => cwd = Some(PathBuf::from(value()?)),
            "--grid" => {
                let v = value()?;
                let (c, r) = v.split_once('x').context("--grid needs COLSxROWS")?;
                args.cols = c.parse().context("--grid COLS")?;
                args.rows = r.parse().context("--grid ROWS")?;
            }
            "-h" | "--help" => {
                println!("{USAGE}\n\n{SERVICES_HELP}");
                std::process::exit(0);
            }
            _ if file.is_none() && !a.starts_with('-') => file = Some(PathBuf::from(a)),
            _ => bail!("unexpected argument {a}\n{USAGE}"),
        }
    }
    args.workload = if let Some(secs) = idle_secs {
        if file.is_some() {
            bail!("--idle and FILE are exclusive\n{USAGE}");
        }
        let terminals = terminals.unwrap_or(1);
        if secs == 0 || terminals == 0 {
            bail!("--idle and --terminals must be at least 1");
        }
        Workload::Idle(Idle {
            secs,
            terminals,
            cwd,
            cmd: cmd.unwrap_or_else(|| "sleep infinity".into()),
        })
    } else if terminals.is_some() || cwd.is_some() {
        bail!("--terminals and --cwd go with --idle\n{USAGE}");
    } else {
        match (file, cmd) {
            (Some(_), Some(_)) => bail!("give either FILE or --cmd, not both\n{USAGE}"),
            (Some(f), None) => Workload::Cat(f),
            (None, Some(c)) => Workload::Cmd(c),
            (None, None) => bail!("{USAGE}"),
        }
    };
    if args.runs == 0 {
        bail!("--runs must be at least 1");
    }
    Ok(args)
}

/// One thread's cumulative counters, from `/proc/<pid>/task/<tid>`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ThreadStat {
    tid: u32,
    /// The kernel's `comm`: at most 15 bytes, so every terminal's reader
    /// shows as `jetty-pty-read-`.
    name: String,
    cpu_ns: u64,
    vcsw: u64,
    nvcsw: u64,
}

/// Run time in ns from a `schedstat` file (`run_ns wait_ns slices`).
fn parse_schedstat(s: &str) -> Option<u64> {
    s.split_whitespace().next()?.parse().ok()
}

/// `(voluntary, nonvoluntary)` context switches from a task `status` file.
fn parse_ctxt(s: &str) -> Option<(u64, u64)> {
    let field = |key: &str| {
        s.lines()
            .find_map(|l| l.strip_prefix(key))?
            .trim()
            .parse()
            .ok()
    };
    Some((
        field("voluntary_ctxt_switches:")?,
        field("nonvoluntary_ctxt_switches:")?,
    ))
}

/// Every thread of this process now. A thread that exits while being read is
/// skipped.
fn snapshot_threads() -> Vec<ThreadStat> {
    let Ok(dir) = std::fs::read_dir("/proc/self/task") else {
        return Vec::new();
    };
    dir.filter_map(|e| {
        let e = e.ok()?;
        let tid = e.file_name().to_str()?.parse().ok()?;
        let read = |f: &str| std::fs::read_to_string(e.path().join(f)).ok();
        let (vcsw, nvcsw) = parse_ctxt(&read("status")?)?;
        Some(ThreadStat {
            tid,
            name: read("comm")?.trim_end().to_owned(),
            cpu_ns: parse_schedstat(&read("schedstat")?)?,
            vcsw,
            nvcsw,
        })
    })
    .collect()
}

/// What each thread in `after` did since `before`, paired by tid. A thread
/// missing from `before` counts from zero; one missing from `after` is gone
/// and not reported.
fn deltas(before: &[ThreadStat], after: &[ThreadStat]) -> Vec<ThreadStat> {
    after
        .iter()
        .map(|a| {
            let b = before.iter().find(|b| b.tid == a.tid);
            let sub = |f: fn(&ThreadStat) -> u64| f(a).saturating_sub(b.map_or(0, f));
            ThreadStat {
                tid: a.tid,
                name: a.name.clone(),
                cpu_ns: sub(|t| t.cpu_ns),
                vcsw: sub(|t| t.vcsw),
                nvcsw: sub(|t| t.nvcsw),
            }
        })
        .collect()
}

/// `s` quoted for `sh`.
fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

fn print_threads(threads: &[ThreadStat]) {
    for t in threads.iter().filter(|t| t.cpu_ns + t.vcsw + t.nvcsw > 0) {
        #[allow(clippy::cast_precision_loss)] // ns spans well under 2^52
        let cpu_ms = t.cpu_ns as f64 / 1e6;
        println!(
            "  thread tid={} name={} cpu_ms={cpu_ms:.1} vcsw={} nvcsw={}",
            t.tid, t.name, t.vcsw, t.nvcsw
        );
    }
}

fn main() -> anyhow::Result<()> {
    let args = parse_args()?;
    if let Workload::Idle(idle) = &args.workload {
        return idle_main(&args, idle);
    }
    let what = match &args.workload {
        Workload::Cat(f) => format!("cat {}", f.display()),
        Workload::Cmd(c) => format!("cmd {c}"),
        Workload::Idle(_) => unreachable!("handled above"),
    };
    println!(
        "jetty-drainbench: {what} at {}x{}, {} runs, services {}, pid {}",
        args.cols,
        args.rows,
        args.runs,
        on_off(args.services),
        std::process::id()
    );
    let mut drains = Vec::with_capacity(args.runs);
    for i in 1..=args.runs {
        let (ms, threads) = one_run(&args).with_context(|| format!("run {i}"))?;
        println!("run {i}: drain {ms:.1} ms");
        print_threads(&threads);
        drains.push(ms);
    }
    drains.sort_by(f64::total_cmp);
    let median = if drains.len() % 2 == 1 {
        drains[drains.len() / 2]
    } else {
        f64::midpoint(drains[drains.len() / 2 - 1], drains[drains.len() / 2])
    };
    println!(
        "drain median {median:.1} ms (min {:.1}, max {:.1}, n={})",
        drains[0],
        drains[drains.len() - 1],
        drains.len()
    );
    Ok(())
}

/// "on" or "off", for the run's first line.
fn on_off(b: bool) -> &'static str {
    if b { "on" } else { "off" }
}

/// A server running `sh -c cmd` in every terminal, with no context host, no
/// agent host, no shell integration and no tray helper: the lean composition
/// ([`services`] adds the server's).
fn server_config(cmd: String, scrollback: usize, state: &Path) -> ServerConfig {
    ServerConfig {
        shell: vec!["sh".into(), "-c".into(), cmd],
        fallback_shells: Vec::new(),
        scrollback,
        kitty_keyboard: true,
        store: Box::new(JsonSessionStore::new(state)),
        spawner: Arc::new(PtySpawner),
        queue_budget: QueueBudget::default(),
        integration_dir: None,
        shell_integration: false,
        rerun_prompt_timeout: Duration::from_secs(5),
        selection_limit: jetty_server::MAX_SELECTION_BYTES,
        context: Box::new(jetty_server::NoContext),
        status: jetty_core::StatusThresholds::default(),
        agents: Arc::new(jetty_server::NoAgents),
        agent_events: jetty_server::AgentEvents::default(),
        hook_socket: None,
        helper: None,
        latency_trace: false,
        live: crossbeam_channel::never(),
        helper_wanted: false,
    }
}

/// How long `--idle` lets the server settle before the first snapshot.
const IDLE_SETTLE: Duration = Duration::from_secs(5);

/// Gives `cfg` the server's services, composed by `jetty_server_app::compose`
/// as `jetty-server` composes them (the git context host, the agent host with
/// its adapters, consent store and hook socket, the shell integration folder),
/// and turns shell integration on, `jetty-server`'s default.
///
/// The differences are [`Composition`] fields. The agent host fails the run
/// instead of being left out ([`OnFailure::Fail`]): a bench that quietly
/// measured a different server would report numbers for something else.
///
/// Safety: this bench must never write the owner's Claude Code configuration.
/// The Claude Code adapter reads the owner's real config folder (the same
/// `ClaudeConfig::from_env` lookup as the server) so its monitor polls as in daily
/// use, but the hook command is empty, which leaves the adapter without a
/// global integration: no `settings.json` change can be offered or made
/// (`bench_services_offer_no_settings_edit` in `apps/server`). The consent
/// store and the hook socket live in this run's temporary state and runtime
/// folders.
fn services(cfg: &mut ServerConfig, runtime: &Path, state: &Path) -> anyhow::Result<()> {
    let Services {
        context,
        agents,
        agent_events,
        hook_socket,
        integration_dir,
    } = compose(&Composition {
        runtime: runtime.to_path_buf(),
        state: state.to_path_buf(),
        claude: ClaudeConfig::from_env(Vec::new()),
        on_failure: OnFailure::Fail,
    })
    .context("compose the server's services")?;
    cfg.context = context;
    cfg.agents = agents;
    cfg.agent_events = agent_events;
    cfg.hook_socket = hook_socket;
    cfg.integration_dir = integration_dir;
    cfg.shell_integration = true;
    Ok(())
}

/// The `--idle` run: the in-process server with `idle.terminals` tabs, then
/// the threads' CPU over `idle.secs`. The terminals start in `idle.cwd` by a
/// `cd` ahead of the command: the server starts every terminal from its
/// configured shell command, and `ClientMsg::NewTab` only inherits another
/// terminal's folder.
fn idle_main(args: &Args, idle: &Idle) -> anyhow::Result<()> {
    let cwd = match &idle.cwd {
        Some(d) => d.canonicalize().context("--cwd")?,
        None => std::env::current_dir().context("the current folder")?,
    };
    println!(
        "jetty-drainbench: idle {} s, {} terminal(s) running {:?} in {}, services {}, pid {}",
        idle.secs,
        idle.terminals,
        idle.cmd,
        cwd.display(),
        on_off(args.services),
        std::process::id()
    );
    let runtime = private_tempdir().context("runtime dir")?;
    let state = tempfile::tempdir().context("state dir")?;
    let dir = runtime_dir_in(runtime.path())?;
    let sock = socket_path_in(&dir);
    let listener = listen_at(&sock)?;
    let cmd = format!("cd {} && {}", sh_quote(&cwd.to_string_lossy()), idle.cmd);
    let mut cfg = server_config(cmd, args.scrollback, state.path());
    if args.services {
        services(&mut cfg, &dir, state.path())?;
    }
    let (done_tx, done) = mpsc::channel();
    thread::Builder::new()
        .name("drainbench-server".into())
        .spawn(move || {
            let _ = done_tx.send(run(listener, cfg));
        })?;

    let client = Client::connect(&sock, args.hz)?;
    let term = client.wait_terminal()?;
    client.send(&ClientMsg::Resize {
        term: TerminalId::from(term),
        cols: args.cols,
        rows: args.rows,
    })?;
    client.wait_size(term, args.cols, args.rows)?;
    for _ in 1..idle.terminals {
        client.send(&ClientMsg::NewTab { cwd_from: None })?;
    }
    client.wait_tabs(idle.terminals)?;
    thread::sleep(IDLE_SETTLE);
    let before = snapshot_threads();
    let start = Instant::now();
    thread::sleep(Duration::from_secs(idle.secs));
    let after = snapshot_threads();
    let elapsed = start.elapsed();
    let threads = deltas(&before, &after);
    print_threads(&threads);
    let busy_ns: u64 = threads.iter().map(|t| t.cpu_ns).sum();
    #[allow(clippy::cast_precision_loss)] // ns spans well under 2^52
    let total_ms = busy_ns as f64 / 1e6;
    let percent = total_ms / 1e3 / elapsed.as_secs_f64() * 100.0;
    println!(
        "total cpu {total_ms:.1} ms over {:.1} s = {percent:.2}% of one core",
        elapsed.as_secs_f64()
    );

    let _ = client.send(&ClientMsg::QuitAll);
    match done.recv_timeout(STEP_TIMEOUT) {
        Ok(r) => r.context("server")?,
        Err(_) => bail!("server did not exit"),
    }
    Ok(())
}

/// What the client's reader thread tells the run.
enum Seen {
    /// Terminals of the active tab, and how many tabs there are.
    Workspace(Vec<u64>, usize),
    /// A terminal's size from an update.
    Size(u64, u16, u16),
}

/// A temporary folder with no group or other bits, as the runtime base must be (`tempdir` makes 0755).
fn private_tempdir() -> io::Result<tempfile::TempDir> {
    tempfile::Builder::new()
        .permissions(std::os::unix::fs::PermissionsExt::from_mode(0o700))
        .tempdir()
}

/// One server, one client, one workload; returns the in-terminal drain time in
/// ms and, with `--thread-stats`, what each thread did meanwhile.
fn one_run(args: &Args) -> anyhow::Result<(f64, Vec<ThreadStat>)> {
    let runtime = private_tempdir().context("runtime dir")?;
    let state = tempfile::tempdir().context("state dir")?;
    let out = state.path().join("drain-times");
    let dir = runtime_dir_in(runtime.path())?;
    let sock = socket_path_in(&dir);
    let listener = listen_at(&sock)?;
    let work = match &args.workload {
        Workload::Cat(f) => format!("cat {}", sh_quote(&f.to_string_lossy())),
        Workload::Cmd(c) => c.clone(),
        Workload::Idle(_) => unreachable!("idle runs go through idle_main"),
    };
    let cmd = format!(
        "read x; s=$(date +%s%N); {work}; e=$(date +%s%N); echo $s $e >> {}{}",
        sh_quote(&out.to_string_lossy()),
        // Keep the shell, and so the reader thread, alive for the snapshot.
        if args.thread_stats { "; read y" } else { "" }
    );
    let mut cfg = server_config(cmd, args.scrollback, state.path());
    if args.services {
        services(&mut cfg, &dir, state.path())?;
    }
    let (done_tx, done) = mpsc::channel();
    thread::Builder::new()
        .name("drainbench-server".into())
        .spawn(move || {
            let _ = done_tx.send(run(listener, cfg));
        })?;

    let client = Client::connect(&sock, args.hz)?;
    let term = client.wait_terminal()?;
    client.send(&ClientMsg::Resize {
        term: TerminalId::from(term),
        cols: args.cols,
        rows: args.rows,
    })?;
    client.wait_size(term, args.cols, args.rows)?;
    let before = args.thread_stats.then(snapshot_threads);
    client.send(&ClientMsg::Input {
        term: TerminalId::from(term),
        bytes: b"\n".to_vec(),
    })?;
    let ms = wait_times(&out)?;
    let threads = if let Some(before) = before {
        let threads = deltas(&before, &snapshot_threads());
        // Release the shell so it exits.
        client.send(&ClientMsg::Input {
            term: TerminalId::from(term),
            bytes: b"\n".to_vec(),
        })?;
        threads
    } else {
        Vec::new()
    };

    // The shell has exited; end whatever is left and wait for the server.
    let _ = client.send(&ClientMsg::QuitAll);
    match done.recv_timeout(STEP_TIMEOUT) {
        Ok(r) => r.context("server")?,
        Err(_) => bail!("server did not exit"),
    }
    Ok((ms, threads))
}

/// Waits until the shell wrote `s e` (ns) to `out`; returns `e - s` in ms.
fn wait_times(out: &Path) -> anyhow::Result<f64> {
    let deadline = Instant::now() + STEP_TIMEOUT;
    loop {
        if let Ok(text) = std::fs::read_to_string(out)
            && text.ends_with('\n')
        {
            let mut it = text.split_whitespace().map(str::parse::<u64>);
            if let (Some(Ok(s)), Some(Ok(e))) = (it.next(), it.next()) {
                #[allow(clippy::cast_precision_loss)] // ns spans well under 2^52
                return Ok(e.saturating_sub(s) as f64 / 1e6);
            }
            bail!("unexpected timing line {text:?}");
        }
        if Instant::now() > deadline {
            bail!("the workload did not finish within {STEP_TIMEOUT:?}");
        }
        thread::sleep(Duration::from_millis(5));
    }
}

/// A protocol client that acknowledges every update at once and reports
/// workspace views and terminal sizes.
struct Client {
    stream: Arc<Stream>,
    write_lock: Arc<Mutex<()>>,
    seen: Receiver<Seen>,
}

struct SharedStream(Arc<Stream>);

impl io::Read for SharedStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        (&*self.0).read(buf)
    }
}

fn send_on(stream: &Stream, lock: &Mutex<()>, msg: &ClientMsg) -> io::Result<()> {
    let _guard = lock
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    write_msg(&mut &*stream, msg)
}

impl Client {
    fn connect(sock: &Path, hz: f32) -> anyhow::Result<Self> {
        let stream = Arc::new(connect_at(sock)?);
        let write_lock = Arc::new(Mutex::new(()));
        send_on(
            &stream,
            &write_lock,
            &ClientMsg::Hello {
                proto: PROTO_VERSION,
                client_version: "drainbench".into(),
            },
        )?;
        send_on(
            &stream,
            &write_lock,
            &ClientMsg::Attach {
                to: AttachTo::Default,
                launch: None,
                env: Box::default(),
            },
        )?;
        let mut reader = FrameReader::new(SharedStream(Arc::clone(&stream)));
        match reader.read_msg::<ServerMsg>()? {
            Some(ServerMsg::Welcome { .. }) => {}
            other => bail!("expected Welcome, got {other:?}"),
        }
        send_on(&stream, &write_lock, &ClientMsg::Pace { refresh_hz: hz })?;
        let (tx, seen) = mpsc::channel();
        thread::Builder::new()
            .name("drainbench-client".into())
            .spawn({
                let stream = Arc::clone(&stream);
                let lock = Arc::clone(&write_lock);
                move || read_loop(reader, &stream, &lock, &tx)
            })?;
        Ok(Self {
            stream,
            write_lock,
            seen,
        })
    }

    fn send(&self, msg: &ClientMsg) -> io::Result<()> {
        send_on(&self.stream, &self.write_lock, msg)
    }

    fn next(&self, what: &str, deadline: Instant) -> anyhow::Result<Seen> {
        let left = deadline.saturating_duration_since(Instant::now());
        match self.seen.recv_timeout(left) {
            Ok(s) => Ok(s),
            Err(RecvTimeoutError::Timeout) => bail!("timed out waiting for {what}"),
            Err(RecvTimeoutError::Disconnected) => bail!("server closed while waiting for {what}"),
        }
    }

    /// The first terminal of the active tab.
    fn wait_terminal(&self) -> anyhow::Result<u64> {
        let deadline = Instant::now() + STEP_TIMEOUT;
        loop {
            if let Seen::Workspace(terms, _) = self.next("a terminal", deadline)?
                && let Some(&t) = terms.first()
            {
                return Ok(t);
            }
        }
    }

    /// Waits until the workspace has `n` tabs.
    fn wait_tabs(&self, n: usize) -> anyhow::Result<()> {
        let deadline = Instant::now() + STEP_TIMEOUT;
        loop {
            if let Seen::Workspace(_, tabs) = self.next("the tabs", deadline)?
                && tabs >= n
            {
                return Ok(());
            }
        }
    }

    /// Waits for an update showing `term` at `cols` x `rows`.
    fn wait_size(&self, term: u64, cols: u16, rows: u16) -> anyhow::Result<()> {
        let deadline = Instant::now() + STEP_TIMEOUT;
        loop {
            if let Seen::Size(t, c, r) = self.next("the resize", deadline)?
                && (t, c, r) == (term, cols, rows)
            {
                return Ok(());
            }
        }
    }
}

fn active_terms(ws: &WorkspaceView) -> Vec<u64> {
    ws.tabs.get(ws.active_tab as usize).map_or_default(|tab| {
        tab.layout
            .nodes
            .iter()
            .filter_map(|n| match n {
                LayoutNode::Leaf(t) => Some(t.0),
                _ => None,
            })
            .collect()
    })
}

fn read_loop(
    mut reader: FrameReader<SharedStream>,
    stream: &Stream,
    lock: &Mutex<()>,
    tx: &Sender<Seen>,
) {
    while let Ok(Some(msg)) = reader.read_msg::<ServerMsg>() {
        let seen = match msg {
            ServerMsg::TermUpdate(u) => {
                let done = ClientMsg::FrameDone {
                    seq: u.seq,
                    draw_ms: 1.0,
                };
                if send_on(stream, lock, &done).is_err() {
                    return;
                }
                Seen::Size(u.term.0, u.cols, u.rows)
            }
            ServerMsg::Workspace(w) => Seen::Workspace(active_terms(&w), w.tabs.len()),
            _ => continue,
        };
        // The run may have finished and stopped listening; keep acking anyway.
        let _ = tx.send(seen);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(v: &[&str]) -> anyhow::Result<Args> {
        parse_args_from(v.iter().map(|s| (*s).to_owned()))
    }

    fn stat(tid: u32, name: &str, cpu_ns: u64, vcsw: u64, nvcsw: u64) -> ThreadStat {
        ThreadStat {
            tid,
            name: name.into(),
            cpu_ns,
            vcsw,
            nvcsw,
        }
    }

    #[test]
    fn cmd_and_file_are_exclusive() {
        assert!(args(&["--cmd", "true", "f"]).is_err());
        assert_eq!(
            args(&["--cmd", "true"]).unwrap().workload,
            Workload::Cmd("true".into())
        );
        assert_eq!(
            args(&["f"]).unwrap().workload,
            Workload::Cat(PathBuf::from("f"))
        );
        assert!(args(&[]).is_err());
    }

    #[test]
    fn idle_and_cat_are_exclusive() {
        for argv in [["--idle", "30", "f"], ["f", "--idle", "30"]] {
            let err = args(&argv).unwrap_err().to_string();
            assert!(err.contains("--idle and FILE are exclusive"), "{err}");
        }
    }

    #[test]
    fn idle_parses_terminals_services_and_cwd() {
        let a = args(&[
            "--idle",
            "30",
            "--terminals",
            "4",
            "--services",
            "--cwd",
            "/work",
            "--cmd",
            "cat",
        ])
        .unwrap();
        assert!(a.services);
        assert_eq!(
            a.workload,
            Workload::Idle(Idle {
                secs: 30,
                terminals: 4,
                cwd: Some(PathBuf::from("/work")),
                cmd: "cat".into(),
            })
        );
        // The idle-only options mean nothing to a timed workload.
        assert!(args(&["--terminals", "2", "f"]).is_err());
        assert!(args(&["--cwd", "/x", "--cmd", "true"]).is_err());
        assert!(args(&["--idle", "5", "--terminals", "0"]).is_err());
    }

    /// #243: drain mode times the server's composition when asked; without `--services` it stays lean.
    #[test]
    fn drain_accepts_services() {
        let a = args(&["--services", "f"]).unwrap();
        assert!(a.services);
        assert_eq!(a.workload, Workload::Cat(PathBuf::from("f")));
        let a = args(&["--cmd", "true", "--services"]).unwrap();
        assert!(a.services);
        assert_eq!(a.workload, Workload::Cmd("true".into()));
        let a = args(&["--services", "--idle", "5"]).unwrap();
        assert!(a.services);
        assert!(matches!(a.workload, Workload::Idle(_)));
        assert!(!args(&["f"]).unwrap().services);
        assert!(!args(&["--cmd", "true"]).unwrap().services);
        // --terminals and --cwd still need --idle, with or without --services.
        for argv in [
            &["--terminals", "2", "f"][..],
            &["--terminals", "2", "--services", "f"],
            &["--cwd", "/x", "--services", "--cmd", "true"],
        ] {
            let err = args(argv).unwrap_err().to_string();
            assert!(err.contains("go with --idle"), "{argv:?}: {err}");
        }
    }

    #[test]
    fn idle_defaults_to_one_sleeping_terminal() {
        let a = args(&["--idle", "10"]).unwrap();
        assert!(!a.services);
        assert_eq!(
            a.workload,
            Workload::Idle(Idle {
                secs: 10,
                terminals: 1,
                cwd: None,
                cmd: "sleep infinity".into(),
            })
        );
    }

    #[test]
    fn schedstat_parses_runtime_ns() {
        assert_eq!(parse_schedstat("123456789 42 7\n"), Some(123_456_789));
        assert_eq!(parse_schedstat(""), None);
    }

    #[test]
    fn status_parses_context_switches() {
        let status = "Name:\tjetty-pty-read-\nState:\tS (sleeping)\n\
                      voluntary_ctxt_switches:\t1234\n\
                      nonvoluntary_ctxt_switches:\t56\n";
        assert_eq!(parse_ctxt(status), Some((1234, 56)));
        assert_eq!(parse_ctxt("Name:\tx\n"), None);
    }

    #[test]
    fn thread_deltas_pair_by_tid() {
        let before = [
            stat(10, "jetty-pty-read-", 1_000_000, 5, 1),
            stat(11, "jetty-pty-write", 200, 2, 0),
            stat(12, "jetty-session-1", 3_000_000, 7, 3),
        ];
        let after = [
            stat(12, "jetty-session-1", 5_000_000, 17, 4),
            stat(10, "jetty-pty-read-", 4_000_000, 105, 2),
            stat(13, "jetty-client-re", 800_000, 9, 1),
            stat(14, "jetty-router", 100, 1, 0),
            stat(15, "jetty-accept", 0, 0, 0),
        ];
        assert_eq!(
            deltas(&before, &after),
            [
                stat(12, "jetty-session-1", 2_000_000, 10, 1),
                stat(10, "jetty-pty-read-", 3_000_000, 100, 1),
                stat(13, "jetty-client-re", 800_000, 9, 1),
                stat(14, "jetty-router", 100, 1, 0),
                stat(15, "jetty-accept", 0, 0, 0),
            ]
        );
    }
}
