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

    let end = Instant::now() + Duration::from_secs(2);
    let mut prev = first.captured_at;
    let mut gaps = Vec::new();
    while let Some(left) = end.checked_duration_since(Instant::now()) {
        if let Some(frame) = capture.next_frame(left)? {
            gaps.push(frame.captured_at.duration_since(prev));
            prev = frame.captured_at;
        }
    }
    println!(
        "{} frames in 2 s while idle; inter-frame times: {gaps:?}",
        gaps.len()
    );
    Ok(())
}

#[test]
#[ignore = "creates a /dev/uinput device"]
fn live_uinput_device_creates_and_drops() -> Result<(), ProbeError> {
    let keyboard = UinputKeyboard::new()?;
    drop(keyboard);
    Ok(())
}
