//! The composition root of `latency-probe` on Linux.
//!
//! Parses the command line, wires the real adapters (portal screencast,
//! uinput keyboard, launched targets) into [`jetty_latency_probe::measure`],
//! installs the Ctrl-C / SIGTERM / SIGHUP handler, and prints results. All measuring logic lives
//! in the library.

use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use anyhow::Context;
use clap::{Args, Parser, Subcommand};
use jetty_latency_probe::gate;
use jetty_latency_probe::measure::{self, CompareOptions, MeasureOptions, Progress};
use jetty_latency_probe::target::{Launches, PRESETS, Target};
use jetty_latency_probe::{
    PortalCapture, ProbeConfig, Summary, SystemClock, UinputKeyboard, write_csv,
};

/// What the numbers mean; printed once per invocation.
const SCOPE: &str =
    "scope: measures key injection → composited frame received; excludes display scan-out";

/// Shown after every `--help`: exit codes, the dialog, safety, aborting.
const AFTER_HELP: &str = "\
Exit codes: 0 ok, 1 gate failed (compare --gate), 2 error, 130 cancelled (Ctrl-C, SIGTERM, SIGHUP).
Opens the screen-share dialog unless a saved restore token lets the portal skip it.
Don't touch keyboard or mouse while it runs: keys go to the focused window.
To abort: press Ctrl-C in the probe's own terminal (exit 130), or in the target window: that ends
the target, and the probe stops typing before its next key (exit 2, \"not running\").";

/// Exit code when the gate fails.
const EXIT_GATE_FAILED: u8 = 1;
/// Exit code for any error.
const EXIT_ERROR: u8 = 2;
/// Exit code after Ctrl-C, SIGTERM or SIGHUP (128 + SIGINT, as for Ctrl-C).
const EXIT_CANCELLED: u8 = 130;

/// Wayland keystroke-to-frame latency probe.
///
/// Types `.` and Backspace into a freshly launched terminal through a virtual
/// keyboard and times how long the change takes to show up in a screencast.
#[derive(Parser)]
#[command(version, after_help = AFTER_HELP)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Measure one terminal.
    #[command(after_help = AFTER_HELP)]
    Run(RunArgs),
    /// Compare two terminals in alternating blocks (A, B, A, B, ...).
    #[command(after_help = AFTER_HELP)]
    Compare(CompareArgs),
}

#[derive(Args)]
struct RunArgs {
    #[command(flatten)]
    which: Which,
    /// Number of samples; odd counts are rounded up to even so sampling ends
    /// on Backspace and leaves no `.` behind.
    #[arg(long, default_value_t = 200, value_parser = clap::value_parser!(u32).range(1..=100_000))]
    samples: u32,
    /// Write the samples as CSV (`sample,latency_ms`; empty latency = timeout).
    #[arg(long, value_name = "FILE")]
    csv: Option<PathBuf>,
    #[command(flatten)]
    common: Common,
}

/// The terminal to measure: a preset or a command.
#[derive(Args)]
#[group(required = true, multiple = false)]
struct Which {
    /// A preset terminal.
    #[arg(long, value_parser = PRESETS)]
    target: Option<String>,
    /// A shell command (run by `sh -c`) that opens a terminal window and stays
    /// in the foreground. It should run `cat > /dev/null` (or similar), not a
    /// shell, and must not blink its cursor: a blinking cursor fails
    /// calibration.
    #[arg(long, value_name = "COMMAND")]
    cmd: Option<String>,
}

#[derive(Args)]
struct CompareArgs {
    /// Baseline terminal: a preset (alacritty, spike, jetty) or else a shell command
    /// (see `run --cmd` for its requirements).
    a: String,
    /// Terminal under test, same forms as A.
    b: String,
    /// Blocks per terminal; each block launches the terminal fresh and
    /// recalibrates.
    #[arg(long, default_value_t = 4, value_parser = clap::value_parser!(u32).range(1..=1000))]
    blocks: u32,
    /// Samples per block; odd counts are rounded up to even (ends on
    /// Backspace, leaves no `.`).
    #[arg(long, default_value_t = 50, value_parser = clap::value_parser!(u32).range(1..=100_000))]
    samples_per_block: u32,
    /// Display refresh rate in Hz; one frame (1000 / Hz ms) is the gate. Set
    /// it to the monitor's rate: a warning is printed when it is more than 5%
    /// off the capture's negotiated max frame rate.
    #[arg(long, default_value_t = 60.0, value_parser = positive_hz)]
    refresh_hz: f64,
    /// Exit with code 1, printing every reason, if p50(B) − p50(A) exceeds
    /// one frame (medians rank timeouts as slowest), if more than 5% of either
    /// terminal's samples timed out, or if either looks implausible: p50
    /// outside (0, 3 frames], or spread (p95 − min) under half a frame.
    #[arg(long)]
    gate: bool,
    /// The Alacritty binary to measure, in place of the `alacritty` preset's
    /// own lookup (the bundled build, else `PATH`). The latency gate passes
    /// the pinned reference build here.
    #[arg(long, value_name = "PATH")]
    alacritty: Option<PathBuf>,
    #[command(flatten)]
    common: Common,
}

#[derive(Args)]
struct Common {
    /// Don't maximize preset terminals (a smaller window may render faster).
    #[arg(long)]
    no_maximize: bool,
    /// Milliseconds to wait after launching a terminal before typing, for its
    /// window to map and take focus.
    #[arg(long, default_value_t = 1500, value_name = "MS")]
    settle_ms: u64,
    /// Repository root, where preset binaries are looked up (default: the
    /// checkout this probe was built from).
    #[arg(long, value_name = "DIR")]
    repo_root: Option<PathBuf>,
}

impl Common {
    fn repo_root(&self) -> PathBuf {
        let root = self
            .repo_root
            .clone()
            .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."));
        std::fs::canonicalize(&root).unwrap_or(root)
    }

    fn options(&self, samples: u32, cancel: Arc<AtomicBool>) -> MeasureOptions {
        MeasureOptions {
            probe: ProbeConfig {
                samples: samples as usize,
                cancel: Some(cancel),
                ..ProbeConfig::default()
            },
            settle: Duration::from_millis(self.settle_ms),
            maximized: !self.no_maximize,
            ..MeasureOptions::default()
        }
    }
}

fn positive_hz(s: &str) -> Result<f64, String> {
    match s.parse::<f64>() {
        Ok(hz) if hz.is_finite() && hz > 0.0 => Ok(hz),
        _ => Err(format!("`{s}` is not a positive refresh rate")),
    }
}

/// The real ports, opened in the required order. Dropping it destroys the
/// virtual keyboard and ends the screencast.
struct Devices {
    keyboard: UinputKeyboard,
    capture: PortalCapture,
}

impl Devices {
    /// Opens capture first (so the share dialog appears before any target
    /// window takes focus), then installs the handler for Ctrl-C, SIGTERM and
    /// SIGHUP (ctrlc's `termination` feature), then creates the keyboard. A
    /// signal during the dialog still ends the process the default way;
    /// nothing needs cleaning up yet.
    fn open(cancel: &Arc<AtomicBool>) -> anyhow::Result<Self> {
        let capture = PortalCapture::open().context("opening the screencast")?;
        if let Some(warning) = capture.restore_token_error() {
            eprintln!("warning: {warning}");
        }
        let (w, h) = capture.screen_size();
        match capture.max_framerate_hz() {
            Some(hz) => {
                println!("capturing a {w}x{h} monitor; negotiated max frame rate {hz:.1} Hz");
            }
            None => println!("capturing a {w}x{h} monitor; the compositor reported no frame rate"),
        }
        let flag = Arc::clone(cancel);
        ctrlc::set_handler(move || flag.store(true, Ordering::Relaxed))
            .context("installing the Ctrl-C/SIGTERM/SIGHUP handler")?;
        let keyboard = UinputKeyboard::new().context("creating the virtual keyboard")?;
        Ok(Self { keyboard, capture })
    }
}

pub fn main() -> ExitCode {
    let cli = Cli::parse();
    println!("{SCOPE}");
    let outcome = match cli.command {
        Command::Run(args) => run(&args),
        Command::Compare(args) => compare(&args),
    };
    // Every device and child process was dropped inside `run`/`compare`.
    outcome.unwrap_or_else(|e| {
        eprintln!("error: {e:#}");
        ExitCode::from(EXIT_ERROR)
    })
}

fn run(args: &RunArgs) -> anyhow::Result<ExitCode> {
    let root = args.common.repo_root();
    let target = match (&args.which.target, &args.which.cmd) {
        (Some(name), _) => {
            Target::preset(name, &root).with_context(|| format!("unknown preset `{name}`"))?
        }
        (None, Some(cmd)) => Target::Command(cmd.clone()),
        (None, None) => anyhow::bail!("give --target or --cmd"),
    };
    target.check()?;
    print_identity(&target);
    note_rounding("--samples", args.samples);

    let cancel = Arc::new(AtomicBool::new(false));
    let mut devices = Devices::open(&cancel)?;
    let launches = Launches::default();
    let result = measure::run(
        &mut devices.capture,
        &mut devices.keyboard,
        &SystemClock,
        &launches.launcher(&target),
        &args.common.options(args.samples, cancel),
        &mut rand::rng(),
        &mut print_progress,
    );
    drop(devices);
    let result = match result {
        Err(e) if e.is_cancelled() => return Ok(cancelled()),
        r => r?,
    };

    print_summary(
        target.label(),
        &jetty_latency_probe::summarize(&result.samples),
        result.evicted,
    );
    if let Some(path) = &args.csv {
        let mut out = BufWriter::new(
            File::create(path).with_context(|| format!("creating {}", path.display()))?,
        );
        write_csv(&mut out, &result.samples)
            .and_then(|()| out.flush())
            .with_context(|| format!("writing {}", path.display()))?;
        println!("wrote {}", path.display());
    }
    Ok(ExitCode::SUCCESS)
}

fn compare(args: &CompareArgs) -> anyhow::Result<ExitCode> {
    let root = args.common.repo_root();
    let pinned = args.alacritty.as_deref();
    let a = Target::parse(&args.a, &root).with_alacritty(pinned);
    let b = Target::parse(&args.b, &root).with_alacritty(pinned);
    a.check()?;
    b.check()?;
    print_identity(&a);
    if b != a {
        print_identity(&b);
    }
    note_rounding("--samples-per-block", args.samples_per_block);

    let cancel = Arc::new(AtomicBool::new(false));
    let mut devices = Devices::open(&cancel)?;
    if let Some(hz) = devices.capture.max_framerate_hz()
        && gate::refresh_mismatch(hz, args.refresh_hz)
    {
        eprintln!(
            "warning: --refresh-hz {} differs from the negotiated capture rate {hz:.1} Hz by \
             more than 5%; the gate's one frame ({:.1} ms) may be wrong. Set it to the \
             monitor's refresh rate.",
            args.refresh_hz,
            1000.0 / args.refresh_hz
        );
    }
    // One count for both sides: the Jetty trace files of a comparison number
    // on from 1 across A and B, and the trace folder is emptied once.
    let launches = Launches::default();
    let report = measure::compare(
        &mut devices.capture,
        &mut devices.keyboard,
        &SystemClock,
        (&launches.launcher(&a), &launches.launcher(&b)),
        &args.common.options(args.samples_per_block, cancel),
        &CompareOptions {
            blocks: args.blocks as usize,
            refresh_hz: args.refresh_hz,
        },
        &mut rand::rng(),
        &mut print_progress,
    );
    drop(devices);
    let report = match report {
        Err(e) if e.is_cancelled() => return Ok(cancelled()),
        r => r?,
    };

    print_summary(&format!("A {}", a.label()), &report.a, report.evicted_a);
    print_summary(&format!("B {}", b.label()), &report.b, report.evicted_b);
    let gate = &report.gate;
    println!(
        "gate medians (timeouts rank slowest): A {:.1} ms, B {:.1} ms; Δp50 = {:+.1} ms; \
         one frame at {} Hz = {:.1} ms",
        gate.p50_a_ms, gate.p50_b_ms, gate.delta_p50_ms, args.refresh_hz, gate.frame_ms
    );
    if args.gate {
        if !gate.passed() {
            println!("gate: FAIL");
            for failure in &gate.failures {
                println!("  - {failure}");
            }
            return Ok(ExitCode::from(EXIT_GATE_FAILED));
        }
        println!("gate: PASS");
    }
    Ok(ExitCode::SUCCESS)
}

fn cancelled() -> ExitCode {
    println!("cancelled");
    ExitCode::from(EXIT_CANCELLED)
}

/// Which Alacritty build runs, if the target is the Alacritty preset.
fn print_identity(target: &Target) {
    if let Some(identity) = target.identify() {
        println!("{identity}");
    }
}

fn note_rounding(flag: &str, n: u32) {
    let even = measure::even(n as usize);
    if even != n as usize {
        println!("{flag} {n} rounded up to {even} (sampling ends on Backspace)");
    }
}

fn print_progress(progress: Progress<'_>) {
    match progress {
        Progress::Launching { label, block, of } => {
            println!("[{block}/{of}] {label}: launching");
        }
        Progress::Recalibrating {
            label,
            attempt,
            of,
            cause,
        } => println!(
            "        {label}: {cause}\n        {label}: calibration attempt {attempt}/{of}"
        ),
        Progress::NotSaved { label, error } => {
            eprintln!("warning: {label}: {}", chain(error));
        }
        Progress::Calibrated { label, region } => {
            println!("        {label}: calibrated {region} region");
        }
        Progress::Sampled { label, samples } => {
            let s = jetty_latency_probe::summarize(samples);
            println!(
                "        {label}: {} samples, {} timeouts, p50 {:.1} ms",
                s.n, s.timeouts, s.p50_ms
            );
        }
    }
}

fn print_summary(label: &str, s: &Summary, evicted: u64) {
    println!(
        "{label}: n={} timeouts={} | min {:.1}  p50 {:.1}  p95 {:.1}  max {:.1}  mean {:.1}  sd {:.1} ms",
        s.n, s.timeouts, s.min_ms, s.p50_ms, s.p95_ms, s.max_ms, s.mean_ms, s.stddev_ms
    );
    println!("{label}: evicted frames: {evicted}");
}

/// `error` and each of its sources, outermost first, joined by `: `.
fn chain(error: &dyn std::error::Error) -> String {
    let mut text = error.to_string();
    let mut source = error.source();
    while let Some(inner) = source {
        text.push_str(": ");
        text.push_str(&inner.to_string());
        source = inner.source();
    }
    text
}
