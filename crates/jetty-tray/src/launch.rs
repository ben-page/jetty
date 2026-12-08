//! Opening windows: the helper has none of its own, so it starts `jetty` processes.

use jetty_protocol::{OverviewRequest, WorkspaceId};

/// What a new window shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Launch {
    /// The detached workspace `0` (`jetty --attach-workspace ID`).
    AttachWorkspace(WorkspaceId),
    /// A new workspace (`jetty --new-workspace`).
    NewWorkspace,
    /// A window with only the Overview (`jetty --overview`, plus `--confirm-quit-all` for Close All…).
    Overview(OverviewRequest),
}

/// Starts a window process.
///
/// Contract: called on the service's thread, so it must not wait for the window (spawn and return); `token` is
/// the desktop activation token the window should raise itself with (Wayland `XDG_ACTIVATION_TOKEN`, X11
/// `DESKTOP_STARTUP_ID`), or `None`, in which case any token the helper inherited must not be passed on.
pub trait Launcher: Send {
    /// Starts a window showing `what`.
    ///
    /// # Errors
    /// The process could not be started.
    fn launch(&self, what: Launch, token: Option<String>) -> std::io::Result<()>;
}
