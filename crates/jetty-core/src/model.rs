//! Plain data types of the server-side model.

use crate::agent::{AdapterId, AgentSessionId};
use crate::command::CommandState;
use crate::context::{RepoId, TerminalContext};
use crate::ids::{TabId, TerminalId, WindowId, WorkspaceId};
use crate::layout::Layout;
use crate::time::UnixSeconds;

/// A terminal's working folder and how it is known.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub enum Cwd {
    /// Not known.
    #[default]
    Unknown,
    /// Known only from outside the shell: the folder it started in, or the
    /// last folder the OS reported for it. May be stale.
    Observed(String),
    /// Reported by the shell (OSC 7); current until the next report.
    Reported(String),
}

impl Cwd {
    /// The folder, however it is known; `None` when [`Cwd::Unknown`].
    #[must_use]
    pub fn path(&self) -> Option<&str> {
        match self {
            Self::Unknown => None,
            Self::Observed(p) | Self::Reported(p) => Some(p),
        }
    }

    /// Whether the shell itself reported the folder (OSC 7).
    #[must_use]
    pub fn is_reported(&self) -> bool {
        matches!(self, Self::Reported(_))
    }
}

/// How much a terminal's activity should draw the user's attention.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Attention {
    /// The default.
    #[default]
    Normal,
    /// The user does not want to be told about this terminal.
    Muted,
    /// The user wants to be told about this terminal.
    Watched,
}

/// What the model knows about one terminal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TerminalInfo {
    /// The terminal's id.
    pub id: TerminalId,
    /// Last title reported by the program.
    pub title: String,
    /// Last known working folder and how it is known.
    pub cwd: Cwd,
    /// The shell's command cycle, from integration marks.
    pub command: CommandState,
    /// The profile the terminal was launched from, if any.
    pub profile: Option<String>,
    /// The adapter the terminal was launched for, if any.
    pub agent: Option<AdapterId>,
    /// The program and arguments it was launched with; empty for the shell.
    pub launched: Vec<String>,
    /// A command restored with its workspace and held behind the re-run prompt (ADR-0032), until the user runs or
    /// dismisses it.
    pub held: Option<String>,
    /// The terminal's context; `None` until the first answer.
    pub context: Option<TerminalContext>,
    /// The agent detected in the terminal, if any.
    pub detected: Option<AgentInfo>,
    /// How much the terminal's activity should draw attention.
    pub attention: Attention,
}

/// An agent detected in a terminal, and what it has said about itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentInfo {
    /// The adapter that claimed the terminal.
    pub adapter: AdapterId,
    /// The adapter's name for the user.
    pub name: String,
    /// The agent's own title for its work (its session name), once reported.
    pub title: Option<String>,
    /// The agent's session id, once known.
    pub session: Option<AgentSessionId>,
}

/// What to start in a new terminal. The default is the server's shell.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Launch {
    /// Program and arguments; empty means the server's shell.
    pub command: Vec<String>,
    /// Extra environment, applied before the server's own variables.
    pub env: Vec<(String, String)>,
    /// Shell integration on or off; `None` means the server's default.
    pub shell_integration: Option<bool>,
    /// Name of the profile the launch came from.
    pub profile: Option<String>,
    /// The adapter the launch names, if any.
    pub agent: Option<AdapterId>,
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

/// The longest workspace name, in characters. Names are cut to it, so a
/// workspace's name always fits on the wire.
pub const MAX_WORKSPACE_NAME: usize = 256;

/// `s` cut to at most `max` characters (on a character boundary).
pub(crate) fn cut_chars(s: &str, max: usize) -> &str {
    s.char_indices().nth(max).map_or(s, |(i, _)| &s[..i])
}

/// A workspace: tabs shown in at most one window.
#[derive(Clone, Debug, PartialEq)]
pub struct Workspace {
    /// The workspace's id.
    pub id: WorkspaceId,
    /// Display name: a generated two-word name (`brave-otter`) until renamed or adopted by a repo; at
    /// most [`MAX_WORKSPACE_NAME`] characters.
    pub name: String,
    /// The repo this workspace belongs to, if any (see `Model::adopt_repo`).
    pub repo: Option<RepoId>,
    /// Whether the user named the workspace; a renamed name is never replaced.
    pub renamed: bool,
    /// Tabs in display order.
    pub tabs: Vec<Tab>,
    /// Index of the active tab into `tabs`.
    pub active_tab: usize,
    /// The window showing this workspace, if attached.
    pub shown_in: Option<WindowId>,
    /// Unix time of the last detach, if detached.
    pub detached_at: Option<UnixSeconds>,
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
