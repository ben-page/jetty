//! Plain data types of the server-side model.

use crate::ids::{TabId, TerminalId, WindowId, WorkspaceId};
use crate::layout::Layout;

/// What the model knows about one terminal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TerminalInfo {
    /// The terminal's id.
    pub id: TerminalId,
    /// Last title reported by the program.
    pub title: String,
    /// Last known working folder.
    pub cwd: Option<String>,
    /// Whether the process has exited.
    pub exited: bool,
}

/// A tab: a split layout of terminals with one focused terminal.
#[derive(Clone, Debug, PartialEq)]
pub struct Tab {
    /// The tab's id.
    pub id: TabId,
    /// The split tree.
    pub layout: Layout,
    /// The focused terminal; always a leaf of `layout`.
    pub focused: TerminalId,
    /// A user-chosen title overriding the focused terminal's title.
    pub custom_title: Option<String>,
}

/// A workspace: tabs shown in at most one window.
#[derive(Clone, Debug, PartialEq)]
pub struct Workspace {
    /// The workspace's id.
    pub id: WorkspaceId,
    /// Display name, `workspace-N`.
    pub name: String,
    /// Tabs in display order.
    pub tabs: Vec<Tab>,
    /// Index of the active tab into `tabs`.
    pub active_tab: usize,
    /// The window showing this workspace, if attached.
    pub shown_in: Option<WindowId>,
    /// Unix time of the last detach, if detached.
    pub detached_at: Option<u64>,
}
