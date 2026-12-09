//! Jetty's VT engine: a byte parser, screen state, replies and input encoding.
//!
//! The crate is pure. It depends on no Jetty crate, no `serde`, and does no I/O, threading or clock reads; time
//! arrives as an argument. The embedder builds a [`Terminal`], feeds it the program's output with
//! [`Terminal::feed`], reads the screen back through [`Terminal::grid`] and [`Terminal::take_damage`], and sends
//! what [`Terminal::encode_key`] and its siblings produce to the program.
//!
//! The architecture is described in `docs/engineering/jetty-vt.md`.

#![forbid(unsafe_code)]

#[macro_use]
mod flags;
mod config;
mod dispatch;
mod event;
mod grid;
mod input;
mod ops;
mod parser;
mod query;
mod state;
mod terminal;
mod width;

pub use config::{Config, Features, Identity, ReplyKind, ReplyKinds, Size};
pub use event::{
    Discard, Event, MarkProtocol, Notification, NotifySource, ProgressReport, ProgressState,
    ShellMark, Sink,
};
pub use grid::{
    Attrs, Blink, Cell, CellKind, Color, DamageReport, Grid, History, LinkId, MarkKinds, Point,
    Position, Row, ScreenKind, Style, StyleId, Styles, Underline,
};
pub use input::{Key, KeyEvent, KeyKind, Modifiers, MouseButton, MouseEvent, MouseKind, NamedKey};
pub use query::{
    CaseMode, Direction, LineText, LinkAt, PatternKind, QueryError, RangeStep, Search, SearchError,
    SearchStep, SpanKind, TextProgress, TextRange, TextShape,
};
pub use state::{
    AnsiMode, CursorShape, DecMode, Keypad, KittyFlags, Modes, ModifyOtherKeys, MouseEncoding,
    MouseTracking,
};
pub use terminal::{CursorState, Terminal};
pub use width::UNICODE_VERSION;
