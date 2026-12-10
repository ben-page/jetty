//! The two runs and the skeleton they share: private folders, a listening socket, the server on its own thread, a
//! client, the benchmark grid, and the quit at the end ([`serve`]).

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, bail};
use jetty_persist::JsonSessionStore;
use jetty_platform::{listen_at, runtime_dir_in, socket_path_in};
use jetty_protocol::{ClientMsg, TerminalId};
use jetty_pty::PtySpawner;
use jetty_server::{QueueBudget, ServerConfig, run};
use jetty_server_app::{Composition, Services, compose};

use crate::{Args, Idle, ThreadStat, Workload, deltas, print_threads, snapshot_threads};

/// Longest any one step may take before the run is abandoned.
pub const STEP_TIMEOUT: Duration = Duration::from_secs(120);

/// How long `--idle` lets the server settle before the first snapshot.
const IDLE_SETTLE: Duration = Duration::from_secs(5);

/// The line a drain run's shell prints after the timestamps are written: the run waits for it on the screen
/// once the clock has stopped, so a run that never reached the end of its workload fails instead of reporting a
/// time. It is 21 characters, short enough that the default grid never wraps it; a narrower grid wraps it, and
/// the wait matches across the wrap.
pub const SENTINEL: &str = "JETTY-DRAINBENCH-DONE";

/// `s` quoted for `sh`.
pub fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// Where the shell writes its two timestamps.
fn times_file(state: &Path) -> PathBuf {
    state.join("drain-times")
}

/// "on" or "off", for the run's first line.
pub fn on_off(b: bool) -> &'static str {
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
        layouts: Box::new(jetty_server::NoLayouts),
        spawner: Arc::new(PtySpawner),
        queue_budget: QueueBudget::default(),
        integration_dir: None,
        shell_integration: false,
        host_name: None,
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

/// Gives `cfg` the server's services, composed by `jetty_server_app::compose`
/// as `jetty-server` composes them (the git context host, the agent host with
/// its adapters, consent store and hook socket, the shell integration folder),
/// and turns shell integration on, `jetty-server`'s default.
///
/// The differences are [`Composition::bench`]'s fields. A service that
/// cannot start fails the run instead of being left out
/// (`OnFailure::Fail`): a bench that quietly measured a different server
/// would report numbers for something else.
///
/// Safety: this bench must never write the owner's Claude Code configuration.
/// The Claude Code adapter reads the owner's real config folder (the same
/// `ClaudeConfig::from_env` lookup as the server) so its monitor polls as in
/// daily use, but `Composition::bench` gives it no hook command, which leaves
/// it without a global integration: no `settings.json` change can be offered
/// or made. `bench_services_offer_no_settings_edit` in `apps/server` tests
/// that same constructor. The consent store and the hook socket live in this
/// run's temporary state and runtime folders.
fn services(cfg: &mut ServerConfig, runtime: &Path, state: &Path) -> anyhow::Result<()> {
    let Services {
        context,
        agents,
        agent_events,
        hook_socket,
        integration_dir,
    } = compose(&Composition::bench(runtime, state)).context("compose the server's services")?;
    cfg.context = context;
    cfg.agents = agents;
    cfg.agent_events = agent_events;
    cfg.hook_socket = hook_socket;
    cfg.integration_dir = integration_dir;
    cfg.shell_integration = true;
    Ok(())
}

/// A temporary folder with no group or other bits, as the runtime base must be (`tempdir` makes 0755).
fn private_tempdir() -> std::io::Result<tempfile::TempDir> {
    tempfile::Builder::new()
        .permissions(std::os::unix::fs::PermissionsExt::from_mode(0o700))
        .tempdir()
}

/// What `body` of [`serve`] gets: the connected client and the one terminal the server started.
pub struct Session {
    /// The run's private state folder.
    pub state: PathBuf,
    pub client: crate::client::Client,
    pub term: u64,
}

/// The skeleton of every run: private runtime and state folders, a listening socket, the server on its own
/// thread running `sh -c` the command `command` builds from the state folder, a client attached to it, the
/// terminal resized to the benchmark grid; then `body`; then `QuitAll` and the wait for the server to exit.
///
/// When `body` fails its error is returned without waiting for the server.
fn serve<T>(
    args: &Args,
    command: impl FnOnce(&Path) -> String,
    body: impl FnOnce(&mut Session) -> anyhow::Result<T>,
) -> anyhow::Result<T> {
    let runtime = private_tempdir().context("runtime dir")?;
    let state = tempfile::tempdir().context("state dir")?;
    let dir = runtime_dir_in(runtime.path())?;
    let sock = socket_path_in(&dir);
    let listener = listen_at(&sock)?;
    let mut cfg = server_config(command(state.path()), args.scrollback, state.path());
    if args.services {
        services(&mut cfg, &dir, state.path())?;
    }
    let (done_tx, done) = mpsc::channel();
    thread::Builder::new()
        .name("drainbench-server".into())
        .spawn(move || {
            let _ = done_tx.send(run(listener, cfg));
        })?;

    let mut client = crate::client::Client::connect(&sock, args.hz, STEP_TIMEOUT)?;
    let term = client.waits.wait_terminal()?;
    client.send(&ClientMsg::Resize {
        term: TerminalId::from(term),
        cols: args.cols,
        rows: args.rows,
    })?;
    client.waits.wait_size(term, args.cols, args.rows)?;
    let mut session = Session {
        state: state.path().to_owned(),
        client,
        term,
    };
    let result = body(&mut session)?;

    // End whatever is left and wait for the server.
    let _ = session.client.send(&ClientMsg::QuitAll);
    match done.recv_timeout(STEP_TIMEOUT) {
        Ok(r) => r.context("server")?,
        Err(_) => bail!("server did not exit"),
    }
    Ok(result)
}

/// One drain run: one server, one client, one workload; returns the in-terminal drain time in ms and, with
/// `--thread-stats`, what each thread did meanwhile.
///
/// The shell waits for a newline, takes the first timestamp, runs the workload, takes the second, writes both
/// to a file, prints [`SENTINEL`] and waits for a second newline. The shell stays alive until the run has seen the
/// sentinel: once it exits the server closes the connection, and the last frame may not have been sent. That keeps
/// the terminal's reader thread alive for the `--thread-stats` snapshot too. The timed window is the two
/// timestamps. After the clock has
/// stopped the run waits for the sentinel on the terminal's screen and fails without it. A workload that ends
/// in the alternate screen prints the sentinel there, and the wait reads whichever screen the updates carry.
pub fn drain(args: &Args, workload: &Workload) -> anyhow::Result<(f64, Vec<ThreadStat>)> {
    let work = match workload {
        Workload::Cat(f) => format!("cat {}", sh_quote(&f.to_string_lossy())),
        Workload::Cmd(c) => c.clone(),
    };
    serve(
        args,
        |state| {
            format!(
                "read x; s=$(date +%s%N); {work}; e=$(date +%s%N); echo $s $e >> {}; printf '\\n%s\\n' {SENTINEL}; read y",
                sh_quote(&times_file(state).to_string_lossy()),
            )
        },
        |s| {
            let term = TerminalId::from(s.term);
            let before = args.thread_stats.then(snapshot_threads);
            s.client.send(&ClientMsg::Input {
                term,
                bytes: b"\n".to_vec(),
            })?;
            let ms = wait_times(&times_file(&s.state))?;
            let threads =
                before.map_or_else(Vec::new, |before| deltas(&before, &snapshot_threads()));
            // The clock has stopped; the workload must have reached its end.
            s.client.waits.wait_sentinel(s.term, SENTINEL)?;
            // Release the shell so it exits.
            s.client.send(&ClientMsg::Input {
                term,
                bytes: b"\n".to_vec(),
            })?;
            Ok((ms, threads))
        },
    )
}

/// Waits until the shell wrote `s e` (ns) to `out`; returns `e - s` in ms.
///
/// The timing relies on the reader parsing each read before the next: the shell's second timestamp is taken
/// when `cat` has written everything to the PTY, and the terminal's reader thread parses what it reads before it
/// reads again, so a full PTY buffer holds `cat` back until the parser has caught up. `e - s` is therefore the
/// time the server took to drain the output, not the time to fill a buffer.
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

/// The `--idle` run: the in-process server with `idle.terminals` tabs, then
/// the threads' CPU over `idle.secs`. The terminals start in `idle.cwd` by a
/// `cd` ahead of the command: the server starts every terminal from its
/// configured shell command, and `ClientMsg::NewTab` only inherits another
/// terminal's folder.
pub fn idle(args: &Args, idle: &Idle) -> anyhow::Result<()> {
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
    let cmd = format!("cd {} && {}", sh_quote(&cwd.to_string_lossy()), idle.cmd);
    serve(
        args,
        |_| cmd,
        |s| {
            for _ in 1..idle.terminals {
                s.client.send(&ClientMsg::NewTab { cwd_from: None })?;
            }
            s.client.waits.wait_tabs(idle.terminals)?;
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
            Ok(())
        },
    )
}
