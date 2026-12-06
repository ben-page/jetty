//! Jetty core: pure domain. Must not depend on I/O, threads, OS, GUI or serde.
#![forbid(unsafe_code)]

pub mod ids;

pub use ids::{IdGen, SessionId, TabId, TerminalId, WindowId, WorkspaceId};
