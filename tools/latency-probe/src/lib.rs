//! Wayland keystroke-to-frame latency probe.
//!
//! The library holds the pure measurement logic (frame diffing, statistics,
//! sampling) plus thin adapters to the OS (portal screencast, `PipeWire`,
//! evdev). `main.rs` is the composition root that wires adapters to the
//! logic; nothing else in the crate does I/O on its own.

pub mod frame;
pub mod probe;
pub mod stats;

pub use frame::{Frame, Region, diff_bbox, region_differs};
pub use probe::{FrameSource, Key, Keyboard, Probe, ProbeConfig, ProbeError};
pub use stats::{Summary, summarize, write_csv};
