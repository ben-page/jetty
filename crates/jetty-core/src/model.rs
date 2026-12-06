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
    /// The window's drop-down terminal, if one is running.
    pub scratch: Option<Scratch>,
}

/// A window's drop-down terminal. It belongs to the workspace, so it detaches with it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Scratch {
    /// The scratch terminal.
    pub terminal: TerminalId,
    /// Whether it is dropped down over the active tab.
    pub shown: bool,
}

impl Workspace {
    /// Every terminal in the workspace: tabs in order (layout reading order), then the scratch terminal.
    #[must_use]
    pub fn terminals(&self) -> Vec<TerminalId> {
        let mut out: Vec<TerminalId> = self
            .tabs
            .iter()
            .flat_map(|t| t.layout.terminals())
            .collect();
        out.extend(self.scratch.map(|s| s.terminal));
        out
    }
}
