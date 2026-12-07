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
//! The drain time is `e - s`, measured inside the terminal, the same method
//! as the Plan A gate diagnosis. Prints every run and the median.
//!
//! ```text
//! jetty-drainbench [--runs N] [--grid COLSxROWS] [--hz HZ] [--scrollback N] FILE
//! ```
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
use jetty_persist::JsonSessionStore;
use jetty_platform::{Stream, connect_at, listen_at, runtime_dir_in, socket_path_in};
use jetty_protocol::{
    AttachTo, ClientMsg, FrameReader, LayoutNode, PROTO_VERSION, ServerMsg, TerminalId,
    WorkspaceView, write_msg,
};
use jetty_pty::PtySpawner;
use jetty_server::{QueueBudget, ServerConfig, run};

const USAGE: &str =
    "usage: jetty-drainbench [--runs N] [--grid COLSxROWS] [--hz HZ] [--scrollback N] FILE";
/// Longest any one step may take before the run is abandoned.
const STEP_TIMEOUT: Duration = Duration::from_secs(120);

struct Args {
    runs: usize,
    cols: u16,
    rows: u16,
    hz: f32,
    scrollback: usize,
    file: PathBuf,
}

fn parse_args() -> anyhow::Result<Args> {
    let mut args = Args {
        runs: 5,
        cols: 103,
        rows: 28,
        hz: 60.0,
        scrollback: 10_000,
        file: PathBuf::new(),
    };
    let mut it = std::env::args().skip(1);
    let mut file = None;
    while let Some(a) = it.next() {
        let mut value = || {
            it.next()
                .with_context(|| format!("{a} needs a value\n{USAGE}"))
        };
        match a.as_str() {
            "--runs" => args.runs = value()?.parse().context("--runs")?,
            "--hz" => args.hz = value()?.parse().context("--hz")?,
            "--scrollback" => args.scrollback = value()?.parse().context("--scrollback")?,
            "--grid" => {
                let v = value()?;
                let (c, r) = v.split_once('x').context("--grid needs COLSxROWS")?;
                args.cols = c.parse().context("--grid COLS")?;
                args.rows = r.parse().context("--grid ROWS")?;
            }
            "-h" | "--help" => {
                println!("{USAGE}");
                std::process::exit(0);
            }
            _ if file.is_none() && !a.starts_with('-') => file = Some(PathBuf::from(a)),
            _ => bail!("unexpected argument {a}\n{USAGE}"),
        }
    }
    args.file = file
        .context(USAGE)?
        .canonicalize()
        .context("the FILE to cat")?;
    if args.runs == 0 {
        bail!("--runs must be at least 1");
    }
    Ok(args)
}

/// `s` quoted for `sh`.
fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

fn main() -> anyhow::Result<()> {
    let args = parse_args()?;
    println!(
        "jetty-drainbench: cat {} at {}x{}, {} runs, pid {}",
        args.file.display(),
        args.cols,
        args.rows,
        args.runs,
        std::process::id()
    );
    let mut drains = Vec::with_capacity(args.runs);
    for i in 1..=args.runs {
        let ms = one_run(&args).with_context(|| format!("run {i}"))?;
        println!("run {i}: drain {ms:.1} ms");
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

/// What the client's reader thread tells the run.
enum Seen {
    /// Terminals of the active tab.
    Workspace(Vec<u64>),
    /// A terminal's size from an update.
    Size(u64, u16, u16),
}

/// One server, one client, one `cat`; returns the in-terminal drain time in ms.
fn one_run(args: &Args) -> anyhow::Result<f64> {
    let runtime = tempfile::tempdir().context("runtime dir")?;
    let state = tempfile::tempdir().context("state dir")?;
    let out = state.path().join("drain-times");
    let sock = socket_path_in(&runtime_dir_in(runtime.path())?);
    let listener = listen_at(&sock)?;
    let cmd = format!(
        "read x; s=$(date +%s%N); cat {}; e=$(date +%s%N); echo $s $e >> {}",
        sh_quote(&args.file.to_string_lossy()),
        sh_quote(&out.to_string_lossy())
    );
    let cfg = ServerConfig {
        shell: vec!["sh".into(), "-c".into(), cmd],
        fallback_shells: Vec::new(),
        scrollback: args.scrollback,
        store: Box::new(JsonSessionStore::new(state.path())),
        spawner: Arc::new(PtySpawner),
        queue_budget: QueueBudget::default(),
        integration_dir: None,
        shell_integration: false,
        rerun_prompt_timeout: Duration::from_secs(5),
    };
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
    client.send(&ClientMsg::Input {
        term: TerminalId::from(term),
        bytes: b"\n".to_vec(),
    })?;
    let ms = wait_times(&out)?;

    // The shell has exited; end whatever is left and wait for the server.
    let _ = client.send(&ClientMsg::QuitAll);
    match done.recv_timeout(STEP_TIMEOUT) {
        Ok(r) => r.context("server")?,
        Err(_) => bail!("server did not exit"),
    }
    Ok(ms)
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
            bail!("the cat did not finish within {STEP_TIMEOUT:?}");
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
            if let Seen::Workspace(terms) = self.next("a terminal", deadline)?
                && let Some(&t) = terms.first()
            {
                return Ok(t);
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
            ServerMsg::Workspace(w) => Seen::Workspace(active_terms(&w)),
            _ => continue,
        };
        // The run may have finished and stopped listening; keep acking anyway.
        let _ = tx.send(seen);
    }
}
