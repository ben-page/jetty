//! Jetty's VT engine: a byte parser, screen state, replies and input encoding.
//!
//! The crate is pure. It depends on no Jetty crate, no `serde`, and does no I/O, threading or clock reads; time
//! arrives as an argument. The architecture is described in `docs/engineering/jetty-vt.md`.

#![forbid(unsafe_code)]
#![allow(
    dead_code,
    reason = "scaffold: Terminal (Task 6) uses every item; Task 6 deletes this line"
)]

#[macro_use]
mod flags;
mod config;
mod event;
mod grid;
mod ops;
mod parser;
mod state;
mod width;

pub use config::{Config, Features, Identity, ReplyKind, ReplyKinds, Size};
pub use event::{
    Discard, Event, MarkProtocol, Notification, NotifySource, ProgressReport, ProgressState,
    ShellMark, Sink,
};

pub use grid::{
    Attrs, Blink, Cell, CellKind, Color, DamageReport, Grid, History, MarkKinds, Point, Row,
    ScreenKind, Style, StyleId, Styles, Underline,
};
pub use state::{
    AnsiMode, CursorShape, DecMode, Keypad, KittyFlags, Modes, ModifyOtherKeys, MouseEncoding,
    MouseTracking,
};
pub use width::UNICODE_VERSION;
