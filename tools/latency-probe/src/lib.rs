//! Wayland keystroke-to-frame latency probe.
//!
//! The library holds the pure measurement logic (frame diffing, statistics,
//! sampling), the orchestration of runs and comparisons over ports
//! ([`session`]), and thin adapters to the OS (portal screencast, `PipeWire`,
//! evdev, launched terminals in [`target`]). `main.rs` is the composition
//! root that wires adapters to the logic; nothing else in the crate does I/O
//! on its own.

pub mod capture;
pub mod frame;
pub mod keyboard;
pub mod probe;
pub mod session;
pub mod stats;
pub mod target;
pub mod token;

pub use capture::PortalCapture;
pub use frame::{Frame, Region, diff_bbox, region_differs};
pub use keyboard::{UinputKeyboard, tap_events};
pub use probe::{FrameSource, Key, Keyboard, Probe, ProbeConfig, ProbeError};
pub use session::{BlockResult, CompareOptions, CompareReport, SessionError, SessionOptions};
pub use stats::{Summary, gate_failed, summarize, write_csv};
pub use target::{Running, Target};
pub use token::{load_token, save_token, token_path};
