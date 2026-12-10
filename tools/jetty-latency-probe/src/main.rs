//! `latency-probe`: the binary's entry point.
//!
//! The probe drives `PipeWire` screen capture, the xdg portals and evdev, so it
//! runs on Linux only. On Linux this forwards to [`linux::main`], where the
//! composition root (command line, adapters, printing) lives; elsewhere it says so and fails.

#[cfg(target_os = "linux")]
mod linux;

#[cfg(target_os = "linux")]
fn main() -> std::process::ExitCode {
    linux::main()
}

#[cfg(not(target_os = "linux"))]
fn main() -> std::process::ExitCode {
    eprintln!("latency-probe: the latency probe is Linux-only (PipeWire, xdg portals, evdev)");
    std::process::ExitCode::FAILURE
}
