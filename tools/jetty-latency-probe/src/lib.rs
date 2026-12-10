//! Wayland keystroke-to-frame latency probe. Linux only: on other targets this crate is empty.
//!
//! The library holds the pure measurement logic (frame diffing, statistics,
//! sampling, and the gate's verdict in [`gate`]), the orchestration of runs
//! and comparisons over ports ([`measure`]), and thin adapters to the OS
//! (portal screencast, `PipeWire`, evdev, launched terminals in [`target`]).
//! `main.rs` is the composition root that wires adapters to the logic;
//! nothing else in the crate does I/O on its own.

#![cfg(target_os = "linux")]

pub mod capture;
pub mod frame;
pub mod gate;
pub mod keyboard;
pub mod measure;
pub mod probe;
pub mod stats;
pub mod target;
pub mod token;

pub use capture::PortalCapture;
pub use frame::{Frame, Region, diff_bbox, region_differs};
pub use gate::{Gate, GateFailure, Side};
pub use keyboard::{UinputKeyboard, tap_events};
pub use measure::{BlockResult, CompareOptions, CompareReport, MeasureError, MeasureOptions};
pub use probe::{FrameSource, Key, Keyboard, Probe, ProbeConfig, ProbeError};
pub use stats::{Summary, gate_failed, median_with_timeouts_ms, summarize, write_csv};
pub use target::{Running, Target};
pub use token::{load_token, save_token, token_path};
