//! Jetty core: pure domain. Must not depend on I/O, threads, OS, GUI or serde.
#![forbid(unsafe_code)]

pub mod ids;
pub mod layout;

pub use ids::{IdGen, SessionId, TabId, TerminalId, WindowId, WorkspaceId};
pub use layout::{FocusDir, Layout, Rect, Removal, SplitDir, grid_dims};
