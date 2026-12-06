//! Live tests against the real desktop. All are `#[ignore]`: they need a
//! Wayland session, `/dev/uinput` access, and (for capture) a human to answer
//! the portal's screen-share dialog.
//!
//! Run: `cargo test -p latency-probe --test live -- --ignored --nocapture`

use std::time::{Duration, Instant};

use latency_probe::{FrameSource, PortalCapture, ProbeError, UinputKeyboard};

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
