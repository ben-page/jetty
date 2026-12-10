//! Live tests against the real desktop. All are `#[ignore]`: they need a
//! Wayland session, `/dev/uinput` access, and (for capture) a human to answer
//! the portal's screen-share dialog.
//!
//! Run: `cargo test -p jetty-latency-probe --test live -- --ignored --nocapture`

#![cfg(target_os = "linux")]

use std::path::Path;
use std::time::{Duration, Instant};

use anyhow::Context;
use jetty_latency_probe::gate::{self, Side};
use jetty_latency_probe::measure::{self, CompareOptions, MeasureOptions};
use jetty_latency_probe::probe::SystemClock;
use jetty_latency_probe::target::{Launches, Target};
use jetty_latency_probe::{
    FrameSource, PortalCapture, ProbeConfig, ProbeError, UinputKeyboard, summarize,
};

#[test]
#[ignore = "opens the screen-share dialog; owner runs it by hand"]
fn live_capture_delivers_frames() -> Result<(), ProbeError> {
    let mut capture = PortalCapture::open()?;
    if let Some(err) = capture.restore_token_error() {
        println!("warning: {err}");
    }
    let (w, h) = capture.screen_size();
    println!(
        "screen size {w}x{h}; negotiated max frame rate {:?} Hz",
        capture.max_framerate_hz()
    );

    let first = capture.current(Duration::from_secs(5))?;
    println!(
        "first frame {}x{} stride {} ({} bytes)",
        first.width,
        first.height,
        first.stride,
        first.data.len()
    );
    assert!(u64::from(first.width) * u64::from(first.height) > 0);
    assert!(first.stride >= first.width * 4);

    let idle = gaps_for(&mut capture, Duration::from_secs(2))?;
    println!(
        "{} frames in 2 s while idle; inter-frame times: {idle:?}",
        idle.len()
    );

    // Frame rate check: the stream must not be capped below the monitor's
    // refresh rate. The cursor is hidden in the cast, so moving the mouse
    // alone may produce no frames; something must redraw.
    println!(
        "NOW: scroll a page or drag a window continuously for the next 5 s \
         (measuring starts in 2 s)..."
    );
    // Human reaction time, not synchronization.
    std::thread::sleep(Duration::from_secs(2));
    capture.current(Duration::from_secs(1))?; // drop frames queued meanwhile
    let mut busy = gaps_for(&mut capture, Duration::from_secs(3))?;
    busy.sort();
    match (busy.first(), busy.get(busy.len() / 2)) {
        (Some(min), Some(median)) => println!(
            "{} frames in 3 s while changing; min gap {min:?}, median gap {median:?} \
             (~{:.0} fps); compare with the monitor's refresh rate",
            busy.len() + 1,
            1.0 / median.as_secs_f64()
        ),
        _ => println!("fewer than 2 frames while changing: did anything redraw?"),
    }
    Ok(())
}

#[test]
#[ignore = "creates a /dev/uinput device"]
fn live_uinput_device_creates_and_drops() -> Result<(), ProbeError> {
    let keyboard = UinputKeyboard::new()?;
    drop(keyboard);
    Ok(())
}

/// `REFRESH_HZ` from the environment, else 60.
fn refresh_hz() -> anyhow::Result<f64> {
    match std::env::var("REFRESH_HZ") {
        Ok(v) => v
            .parse()
            .ok()
            .filter(|hz: &f64| hz.is_finite() && *hz > 0.0)
            .with_context(|| format!("REFRESH_HZ `{v}` is not a positive number")),
        Err(_) => Ok(60.0),
    }
}

/// Prints the negotiated capture rate, and a warning if `REFRESH_HZ` is off
/// by more than 5%.
fn warn_on_refresh_mismatch(capture: &PortalCapture, refresh_hz: f64) {
    let negotiated = capture.max_framerate_hz();
    println!("negotiated max frame rate {negotiated:?} Hz; REFRESH_HZ {refresh_hz}");
    if negotiated.is_some_and(|hz| gate::refresh_mismatch(hz, refresh_hz)) {
        println!("warning: REFRESH_HZ differs from the negotiated rate by more than 5%");
    }
}

/// The repository root (preset binaries are looked up under it).
fn repo_root() -> anyhow::Result<std::path::PathBuf> {
    Ok(std::fs::canonicalize(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."),
    )?)
}

/// The latency gate: the spike's median keystroke-to-frame latency must be
/// within one frame of Alacritty's, and both must pass the gate's timeout and
/// plausibility checks (ADR-0013, `jetty_latency_probe::gate`). Same defaults as
/// `scripts/perf-latency.sh`; `REFRESH_HZ` overrides the 60 Hz default.
///
/// Needs the release binaries: `cd spike && cargo build --release --workspace`
/// and `cargo build --release -p jetty-latency-probe`. Don't touch the keyboard or
/// mouse while it runs. It installs no signal handler: to abort, press Ctrl-C
/// in the target window (the probe stops typing before its next key).
#[test]
#[ignore = "needs a graphical session; types into launched windows; owner runs it by hand"]
fn live_gate_spike_vs_alacritty() -> anyhow::Result<()> {
    let refresh_hz = refresh_hz()?;
    let root = repo_root()?;
    let alacritty = Target::preset("alacritty", &root).context("no alacritty preset")?;
    let spike = Target::preset("spike", &root).context("no spike preset")?;
    alacritty.check()?;
    spike.check()?;
    println!("{}", alacritty.identify().unwrap_or_default());

    // Capture first, so the share dialog appears before any window takes focus.
    let mut capture = PortalCapture::open().context("opening the screencast")?;
    warn_on_refresh_mismatch(&capture, refresh_hz);
    let mut keyboard = UinputKeyboard::new().context("creating the virtual keyboard")?;
    let launches = Launches::default();
    let report = measure::compare(
        &mut capture,
        &mut keyboard,
        &SystemClock,
        (&launches.launcher(&alacritty), &launches.launcher(&spike)),
        &MeasureOptions {
            probe: ProbeConfig {
                samples: 50,
                ..ProbeConfig::default()
            },
            ..MeasureOptions::default()
        },
        &CompareOptions {
            blocks: 4,
            refresh_hz,
        },
        &mut rand::rng(),
        &mut |_| {},
    )?;
    let gate = &report.gate;
    println!("A alacritty: {:?}", report.a);
    println!("B spike:     {:?}", report.b);
    println!(
        "gate medians: A {:.1} ms, B {:.1} ms; dp50 = {:+.1} ms; one frame at {refresh_hz} Hz \
         = {:.1} ms",
        gate.p50_a_ms, gate.p50_b_ms, gate.delta_p50_ms, gate.frame_ms
    );
    let reasons: Vec<String> = gate.failures.iter().map(ToString::to_string).collect();
    assert!(gate.passed(), "gate failed: {reasons:#?}");
    Ok(())
}

/// Spec validation: Alacritty alone gives plausible numbers. Its median is
/// within (0, 3 frames], its spread (p95 − min) is at least half a frame
/// (the random gap decorrelates samples from vsync), and at most 5% of its
/// samples time out. `REFRESH_HZ` as for the gate.
#[test]
#[ignore = "needs a graphical session; types into a launched window; owner runs it by hand"]
fn live_alacritty_is_plausible() -> anyhow::Result<()> {
    let refresh_hz = refresh_hz()?;
    let alacritty = Target::preset("alacritty", &repo_root()?).context("no alacritty preset")?;
    alacritty.check()?;
    println!("{}", alacritty.identify().unwrap_or_default());

    let mut capture = PortalCapture::open().context("opening the screencast")?;
    warn_on_refresh_mismatch(&capture, refresh_hz);
    let mut keyboard = UinputKeyboard::new().context("creating the virtual keyboard")?;
    let launches = Launches::default();
    let result = measure::run(
        &mut capture,
        &mut keyboard,
        &SystemClock,
        &launches.launcher(&alacritty),
        &MeasureOptions {
            probe: ProbeConfig {
                samples: 100,
                ..ProbeConfig::default()
            },
            ..MeasureOptions::default()
        },
        &mut rand::rng(),
        &mut |_| {},
    )?;
    println!("alacritty: {:?}", summarize(&result.samples));
    let failures = gate::check_target(Side::A, &result.samples, refresh_hz);
    let reasons: Vec<String> = failures.iter().map(ToString::to_string).collect();
    assert!(failures.is_empty(), "implausible: {reasons:#?}");
    Ok(())
}

/// Inter-arrival times of the frames that arrive within `window`.
fn gaps_for(capture: &mut PortalCapture, window: Duration) -> Result<Vec<Duration>, ProbeError> {
    let end = Instant::now() + window;
    let mut prev: Option<Instant> = None;
    let mut gaps = Vec::new();
    while let Some(left) = end.checked_duration_since(Instant::now()) {
        if let Some(frame) = capture.next_frame(left)? {
            if let Some(prev) = prev {
                gaps.push(frame.captured_at.duration_since(prev));
            }
            prev = Some(frame.captured_at);
        }
    }
    Ok(gaps)
}
