//! Live tests against the real desktop. All are `#[ignore]`: they need a
//! Wayland session, `/dev/uinput` access, and (for capture) a human to answer
//! the portal's screen-share dialog.
//!
//! Run: `cargo test -p latency-probe --test live -- --ignored --nocapture`

use std::path::Path;
use std::time::{Duration, Instant};

use anyhow::Context;
use latency_probe::measure::{self, CompareOptions, MeasureOptions};
use latency_probe::target::Target;
use latency_probe::{FrameSource, PortalCapture, ProbeConfig, ProbeError, UinputKeyboard};

#[test]
#[ignore = "opens the screen-share dialog; owner runs it by hand"]
fn live_capture_delivers_frames() -> Result<(), ProbeError> {
    let mut capture = PortalCapture::open()?;
    if let Some(err) = capture.restore_token_error() {
        println!("warning: {err}");
    }
    let (w, h) = capture.screen_size();
    println!("screen size {w}x{h}");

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

/// The latency gate: the spike's median keystroke-to-frame latency must be
/// within one frame of Alacritty's (ADR-0010). Same defaults as
/// `scripts/perf-latency.sh`; `REFRESH_HZ` overrides the 60 Hz default.
///
/// Needs the release binaries: `cd spike && cargo build --release --workspace`
/// and `cargo build --release -p latency-probe`. Don't touch the keyboard or
/// mouse while it runs.
#[test]
#[ignore = "needs a graphical session; types into launched windows; owner runs it by hand"]
fn live_gate_spike_vs_alacritty() -> anyhow::Result<()> {
    let refresh_hz: f64 = match std::env::var("REFRESH_HZ") {
        Ok(v) => v
            .parse()
            .ok()
            .filter(|hz: &f64| hz.is_finite() && *hz > 0.0)
            .with_context(|| format!("REFRESH_HZ `{v}` is not a positive number"))?,
        Err(_) => 60.0,
    };
    let root = std::fs::canonicalize(Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."))?;
    let alacritty = Target::preset("alacritty", &root).context("no alacritty preset")?;
    let spike = Target::preset("spike", &root).context("no spike preset")?;
    alacritty.check()?;
    spike.check()?;

    // Capture first, so the share dialog appears before any window takes focus.
    let mut capture = PortalCapture::open().context("opening the screencast")?;
    let mut keyboard = UinputKeyboard::new().context("creating the virtual keyboard")?;
    let report = measure::compare(
        &mut capture,
        &mut keyboard,
        (&alacritty, &spike),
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
    println!("A alacritty: {:?}", report.a);
    println!("B spike:     {:?}", report.b);
    println!(
        "dp50 = {:+.1} ms; one frame at {refresh_hz} Hz = {:.1} ms",
        report.delta_p50_ms, report.threshold_ms
    );
    assert!(!report.gate_failed, "spike is more than one frame slower");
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
