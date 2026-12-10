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
//! read x; s=$(date +%s%N); cat FILE; e=$(date +%s%N); echo $s $e >> OUT; printf '\n%s\n' JETTY-DRAINBENCH-DONE; read y
//! ```
//!
//! (`--cmd CMD` replaces `cat FILE` with any shell command.) The drain time
//! is `e - s`, measured inside the terminal, the same method as the Plan A
//! gate diagnosis. Prints every run and the median. Every run ends with
//! the sentinel and `read y`, so the shell (and the terminal's reader thread)
//! stays alive after the timestamps are written; with `--thread-stats` the run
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
//! see `run::services`); the run's first line says `services on` or `off`. The
//! help text ([`SERVICES_HELP`]) says what that measures and what it cannot.
//! The agent host never offers or writes a change to Claude Code's
//! `settings.json`.
//!
//! After the clock stops, a drain run waits for a sentinel line (`run::SENTINEL`), which the shell prints after the
//! timestamps are written, to show on the terminal's screen, and fails without it. The timed window is the two
//! timestamps and does not include the wait.
//!
//! Profile with, for example, `perf record -m 16 -F 2999 -p <pid>` while it
//! runs; the reader thread is `jetty-pty-read-<id>`.

mod client;
mod run;
mod waits;

use std::path::PathBuf;

use anyhow::{Context, bail};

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

/// What the terminal's shell runs between the two timestamps.
#[derive(Debug, PartialEq, Eq)]
enum Workload {
    /// `cat FILE`.
    Cat(PathBuf),
    /// An arbitrary shell command.
    Cmd(String),
}

impl Workload {
    /// For the run's first line.
    fn describe(&self) -> String {
        match self {
            Self::Cat(f) => format!("cat {}", f.display()),
            Self::Cmd(c) => format!("cmd {c}"),
        }
    }
}

/// What the run measures. A mode is a type apart from the workload: only a drain has one.
#[derive(Debug, PartialEq, Eq)]
enum Mode {
    /// The default: time a workload inside the terminal.
    Drain(Workload),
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
    mode: Mode,
}

fn parse_args() -> anyhow::Result<Args> {
    let mut args = parse_args_from(std::env::args().skip(1))?;
    if let Mode::Drain(Workload::Cat(path)) = &mut args.mode {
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
        mode: Mode::Drain(Workload::Cmd(String::new())),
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
    args.mode = if let Some(secs) = idle_secs {
        if file.is_some() {
            bail!("--idle and FILE are exclusive\n{USAGE}");
        }
        let terminals = terminals.unwrap_or(1);
        if secs == 0 || terminals == 0 {
            bail!("--idle and --terminals must be at least 1");
        }
        Mode::Idle(Idle {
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
            (Some(f), None) => Mode::Drain(Workload::Cat(f)),
            (None, Some(c)) => Mode::Drain(Workload::Cmd(c)),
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
    let workload = match &args.mode {
        Mode::Idle(idle) => return run::idle(&args, idle),
        Mode::Drain(workload) => workload,
    };
    println!(
        "jetty-drainbench: {} at {}x{}, {} runs, services {}, pid {}",
        workload.describe(),
        args.cols,
        args.rows,
        args.runs,
        run::on_off(args.services),
        std::process::id()
    );
    let mut drains = Vec::with_capacity(args.runs);
    for i in 1..=args.runs {
        let (ms, threads) = run::drain(&args, workload).with_context(|| format!("run {i}"))?;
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
            args(&["--cmd", "true"]).unwrap().mode,
            Mode::Drain(Workload::Cmd("true".into()))
        );
        assert_eq!(
            args(&["f"]).unwrap().mode,
            Mode::Drain(Workload::Cat(PathBuf::from("f")))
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
            a.mode,
            Mode::Idle(Idle {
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
        assert_eq!(a.mode, Mode::Drain(Workload::Cat(PathBuf::from("f"))));
        let a = args(&["--cmd", "true", "--services"]).unwrap();
        assert!(a.services);
        assert_eq!(a.mode, Mode::Drain(Workload::Cmd("true".into())));
        let a = args(&["--services", "--idle", "5"]).unwrap();
        assert!(a.services);
        assert!(matches!(a.mode, Mode::Idle(_)));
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
            a.mode,
            Mode::Idle(Idle {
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
