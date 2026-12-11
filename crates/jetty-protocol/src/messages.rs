//! Client and server messages, and the view types they carry.
//!
//! Ids and [`SplitDir`] mirror the `jetty-core` types so serde never enters the core crate;
//! `From` conversions exist both ways. All public enums and structs are `#[non_exhaustive]`:
//! match enums with a `_` arm, and build structs with `Default` plus field assignment.

use crate::keys::KeyEvent;
use crate::positions::{Pos, PosRange, SpanKind};
use crate::row::EncodedRow;
use crate::search::{SearchOutcome, SearchQuery};
use serde::{Deserialize, Serialize};

macro_rules! wire_id {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        #[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
        #[non_exhaustive]
        pub struct $name(pub u64);

        impl From<jetty_core::$name> for $name {
            fn from(id: jetty_core::$name) -> Self {
                Self(id.get())
            }
        }

        impl From<$name> for jetty_core::$name {
            fn from(id: $name) -> Self {
                Self::from(id.0)
            }
        }

        impl From<u64> for $name {
            fn from(raw: u64) -> Self {
                Self(raw)
            }
        }
    };
}

wire_id!(
    /// Wire form of a window id.
    WindowId
);
wire_id!(
    /// Wire form of a workspace id.
    WorkspaceId
);
wire_id!(
    /// Wire form of a tab id.
    TabId
);
wire_id!(
    /// Wire form of a terminal id.
    TerminalId
);
wire_id!(
    /// Wire form of a session id.
    SessionId
);

/// Direction of a split.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum SplitDir {
    /// Side by side.
    #[default]
    Right,
    /// Stacked.
    Down,
}

impl From<jetty_core::SplitDir> for SplitDir {
    fn from(d: jetty_core::SplitDir) -> Self {
        match d {
            jetty_core::SplitDir::Right => Self::Right,
            jetty_core::SplitDir::Down => Self::Down,
        }
    }
}

impl From<SplitDir> for jetty_core::SplitDir {
    fn from(d: SplitDir) -> Self {
        match d {
            SplitDir::Right => Self::Right,
            SplitDir::Down => Self::Down,
        }
    }
}

/// Which mouse events the terminal application asked to receive.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum MouseMode {
    /// No mouse reporting.
    #[default]
    Off,
    /// Button presses and releases.
    Click,
    /// Plus motion while a button is held.
    Drag,
    /// All motion.
    Motion,
}

/// Terminal modes. The client reads `mouse` and `alt_screen`; the server
/// encodes input (since `PROTO_VERSION` 10), so the other fields are filled
/// truthfully but no longer drive the client.
// Independent terminal mode switches (programs set each one on its own); a state machine would not model them.
#[allow(clippy::struct_excessive_bools)]
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct Modes {
    /// Application cursor keys.
    pub app_cursor: bool,
    /// Application keypad.
    pub app_keypad: bool,
    /// Bracketed paste.
    pub bracketed_paste: bool,
    /// Alternate screen active.
    pub alt_screen: bool,
    /// Mouse reporting mode.
    pub mouse: MouseMode,
    /// SGR mouse encoding.
    pub sgr_mouse: bool,
    /// Focus in/out reporting.
    pub focus_events: bool,
}

/// Cursor shape.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum CursorShape {
    /// Filled block.
    #[default]
    Block,
    /// Vertical bar.
    Beam,
    /// Underline.
    Underline,
    /// The program chose no shape; the client draws its configured cursor
    /// style. Appended in `PROTO_VERSION` 6.
    Unset,
}

/// Cursor position and appearance.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct CursorView {
    /// Viewport row.
    pub row: u16,
    /// Viewport column.
    pub col: u16,
    /// Whether the cursor is shown.
    pub visible: bool,
    /// Cursor shape.
    pub shape: CursorShape,
}

/// What happened to a mouse button or wheel.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum MouseKind {
    /// Button pressed.
    #[default]
    Press,
    /// Button released.
    Release,
    /// Pointer moved.
    Move,
    /// Wheel up.
    WheelUp,
    /// Wheel down.
    WheelDown,
}

/// A mouse event in terminal cell coordinates.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct MouseEvent {
    /// What happened.
    pub kind: MouseKind,
    /// Button number (0 left, 1 middle, 2 right).
    pub button: u8,
    /// Cell column.
    pub col: u16,
    /// Cell row.
    pub row: u16,
    /// Modifier bits (1 shift, 2 alt, 4 ctrl).
    pub mods: u8,
}

/// A screen update for one terminal.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[non_exhaustive]
pub struct TermUpdate {
    /// The terminal.
    pub term: TerminalId,
    /// Update sequence number, echoed back in `FrameDone`.
    pub seq: u64,
    /// Viewport columns.
    pub cols: u16,
    /// Viewport rows.
    pub rows: u16,
    /// Rows that changed (all rows if `full`).
    pub changed: Vec<EncodedRow>,
    /// True if `changed` replaces the whole viewport.
    pub full: bool,
    /// Cursor state.
    pub cursor: CursorView,
    /// Terminal modes.
    pub modes: Modes,
    /// Lines scrolled back from the bottom (0 = live).
    pub display_offset: u32,
    /// Lines of scrollback available.
    pub history: u32,
    /// Retired in `PROTO_VERSION` 10: always 0. Positions ([`Pos`]) replace
    /// epochs; they survive a resize and a clear.
    pub epoch: u32,
    /// Retired in `PROTO_VERSION` 10: always 0 (see [`TermUpdate::row_starts`]).
    pub scrolled: u64,
    /// The position of each viewport row's first cell, one per row. A cell's
    /// position is its row's start plus its column. Appended in
    /// `PROTO_VERSION` 10.
    pub row_starts: Vec<Pos>,
    /// The oldest position the update's screen holds: its first history row,
    /// or its top row with no history. A selection starting before it has been
    /// evicted. Appended in `PROTO_VERSION` 10.
    pub oldest: Pos,
}

/// Deepest layout tree [`LayoutView::to_layout`] accepts.
pub const MAX_LAYOUT_DEPTH: usize = 64;

/// One node of a flattened layout tree.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub enum LayoutNode {
    /// A single terminal.
    Leaf(TerminalId),
    /// Two subtrees divided along `dir`, followed by the `a` subtree then the `b` subtree.
    Split {
        /// Split direction.
        dir: SplitDir,
        /// Fraction given to `a`.
        ratio: f32,
    },
}

/// Layout of a tab as a flat preorder node list (flat so hostile input cannot force deep
/// recursion while deserializing or dropping).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[non_exhaustive]
pub struct LayoutView {
    /// Nodes in preorder.
    pub nodes: Vec<LayoutNode>,
}

/// A [`LayoutView`] could not be converted to a layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum LayoutError {
    /// No nodes.
    #[error("layout is empty")]
    Empty,
    /// The node list ended inside a split.
    #[error("layout is truncated")]
    Truncated,
    /// Nodes remain after the root tree is complete.
    #[error("layout has trailing nodes")]
    Trailing,
    /// Nesting deeper than [`MAX_LAYOUT_DEPTH`].
    #[error("layout is deeper than {MAX_LAYOUT_DEPTH}")]
    TooDeep,
    /// A split ratio was NaN or infinite.
    #[error("layout has a non-finite ratio")]
    BadRatio,
}

impl LayoutView {
    /// Converts to a core layout, clamping ratios to 0.05..=0.95.
    ///
    /// # Errors
    /// See [`LayoutError`].
    pub fn to_layout(&self) -> Result<jetty_core::Layout, LayoutError> {
        fn build(
            nodes: &[LayoutNode],
            at: &mut usize,
            depth: usize,
        ) -> Result<jetty_core::Layout, LayoutError> {
            if depth > MAX_LAYOUT_DEPTH {
                return Err(LayoutError::TooDeep);
            }
            let node = *nodes.get(*at).ok_or(LayoutError::Truncated)?;
            *at += 1;
            match node {
                LayoutNode::Leaf(t) => Ok(jetty_core::Layout::Leaf(t.into())),
                LayoutNode::Split { dir, ratio } => {
                    if !ratio.is_finite() {
                        return Err(LayoutError::BadRatio);
                    }
                    let a = build(nodes, at, depth + 1)?;
                    let b = build(nodes, at, depth + 1)?;
                    Ok(jetty_core::Layout::Split {
                        dir: dir.into(),
                        ratio: ratio.clamp(0.05, 0.95),
                        a: Box::new(a),
                        b: Box::new(b),
                    })
                }
            }
        }
        if self.nodes.is_empty() {
            return Err(LayoutError::Empty);
        }
        let mut at = 0;
        let layout = build(&self.nodes, &mut at, 0)?;
        if at != self.nodes.len() {
            return Err(LayoutError::Trailing);
        }
        Ok(layout)
    }
}

impl From<&jetty_core::Layout> for LayoutView {
    fn from(layout: &jetty_core::Layout) -> Self {
        fn push(layout: &jetty_core::Layout, nodes: &mut Vec<LayoutNode>) {
            match layout {
                jetty_core::Layout::Leaf(t) => nodes.push(LayoutNode::Leaf((*t).into())),
                jetty_core::Layout::Split { dir, ratio, a, b } => {
                    nodes.push(LayoutNode::Split {
                        dir: (*dir).into(),
                        ratio: *ratio,
                    });
                    push(a, nodes);
                    push(b, nodes);
                }
            }
        }
        let mut nodes = Vec::new();
        push(layout, &mut nodes);
        Self { nodes }
    }
}

/// A tab, as shown to clients.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[non_exhaustive]
pub struct TabView {
    /// Tab id.
    pub id: TabId,
    /// Display title.
    pub title: String,
    /// Terminal layout.
    pub layout: LayoutView,
    /// Focused terminal.
    pub focused: TerminalId,
    /// The tab's status: the loudest of its terminals'.
    pub status: StatusView,
}

/// A workspace, as shown to clients. Sent in full on every change.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[non_exhaustive]
pub struct WorkspaceView {
    /// Workspace id.
    pub id: WorkspaceId,
    /// Workspace name.
    pub name: String,
    /// Tabs in order.
    pub tabs: Vec<TabView>,
    /// Index of the active tab.
    pub active_tab: u32,
    /// The workspace's scratch terminal, once started.
    pub scratch: Option<ScratchView>,
    /// Every terminal in the workspace (the scratch terminal last), with
    /// its git context, status and agent.
    pub terminals: Vec<TerminalView>,
    /// The id of the repository this workspace belongs to, if any (at most 4096 bytes): assigned when the server
    /// created it as that repo's workspace, or adopted from its only terminal. Its terminals may be in other repos.
    pub repo: Option<String>,
}

/// A terminal's branch, as shown to clients.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum BranchView {
    /// Not known (unborn, or not read yet).
    #[default]
    Unknown,
    /// On this branch (at most 256 chars; the server cuts a longer name).
    Named(String),
    /// Detached at this short commit id (at most 256 chars; the server cuts a longer one).
    Detached(String),
}

/// The git context of a terminal's folder.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct ContextView {
    /// The repository id: its common git directory (at most 4096 bytes).
    pub repo: String,
    /// The repository's display name (at most 256 chars; the server cuts a longer name).
    pub repo_name: String,
    /// The root of the worktree the folder is in, main or linked (at most 4096 bytes); `None` only for a bare
    /// repository or a folder inside the git directory.
    pub worktree: Option<String>,
    /// The checked-out branch.
    pub branch: BranchView,
}

/// A terminal, as shown to clients.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct TerminalView {
    /// Terminal id.
    pub id: TerminalId,
    /// Its git context; `None` outside a repository, before its first lookup answers, or when its repo id or
    /// worktree path is longer than the wire carries.
    pub context: Option<ContextView>,
    /// Its status. Appended in `PROTO_VERSION` 8.
    pub status: StatusView,
    /// A short message with the status (at most 2048 bytes), if any.
    pub status_msg: Option<String>,
    /// The agent in it, if one was detected or launched.
    pub agent: Option<AgentView>,
    /// The name of the profile it was launched from (at most 256 chars), if any: a split
    /// duplicates it when it runs a shell. Appended in `PROTO_VERSION` 19.
    pub profile: Option<String>,
    /// The command it holds behind the re-run prompt (at most [`MAX_COMMAND`](crate::MAX_COMMAND) bytes): a
    /// restored terminal's, until [`ClientMsg::AnswerHeld`] runs or drops it (ADR-0034). Appended in
    /// `PROTO_VERSION` 20.
    pub held_command: Option<String>,
}

/// One workspace in the list of every workspace.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct WorkspaceSummary {
    /// Workspace id.
    pub id: WorkspaceId,
    /// Workspace name (at most 256 chars).
    pub name: String,
    /// Whether a window shows it.
    pub shown: bool,
    /// The id of the repository this workspace belongs to, if any (at most 4096 bytes); as
    /// [`WorkspaceView::repo`].
    pub repo: Option<String>,
    /// How many tabs it has.
    pub tabs: u32,
}

/// How a window shows its workspaces (mirrors the client setting).
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum WindowModeView {
    /// One workspace per window.
    #[default]
    Window,
    /// A switcher moves the window between workspaces.
    Switcher,
    /// As [`Switcher`](Self::Switcher), and nothing opens a second window: a
    /// detached workspace delivered to this window is shown in it, "Move Tab
    /// to New Window" leaves the tab in a new detached workspace, and while
    /// any window says this, the tray's opens go to the window used most
    /// recently. Appended in protocol 17.
    Single,
}

impl WindowModeView {
    /// Whether the window switches between workspaces in place:
    /// [`Switcher`](Self::Switcher) and [`Single`](Self::Single).
    #[must_use]
    pub fn switches(self) -> bool {
        match self {
            Self::Window => false,
            Self::Switcher | Self::Single => true,
        }
    }
}

/// A window's workspace preferences.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct ClientPrefs {
    /// How the window shows workspaces.
    pub window_mode: WindowModeView,
    /// Auto workspace per repo. When on, for this window: new tabs and reopened sessions are placed in their
    /// folder's repo workspace (created when missing); its workspace adopts the repo its only terminal starts in or
    /// enters, when that repo has no workspace; and a terminal that can move out and enters another repo gets a
    /// [`ServerMsg::RepoOffer`].
    pub auto_workspace_per_repo: bool,
}

/// Where a moved tab or terminal goes.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum WorkspaceTarget {
    /// This workspace.
    Existing(WorkspaceId),
    /// A new workspace.
    New,
    /// The workspace for the moved terminal's repo.
    Repo,
}

/// A terminal's or tab's status, from quiet to loud (the server picks a
/// tab's as its loudest terminal's).
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum StatusView {
    /// Nothing to report.
    #[default]
    Idle,
    /// Output the user has not seen.
    NewOutput,
    /// A command or agent is working.
    Working,
    /// Working, then silent for a while.
    GoneQuiet,
    /// Finished successfully.
    Done,
    /// Finished with an error.
    Failed,
    /// Waiting for the user.
    NeedsYou,
}

/// The agent running in a terminal.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct AgentView {
    /// Adapter id (at most 64 bytes).
    pub adapter: String,
    /// Display name of the agent.
    pub name: String,
    /// The agent's own title for its work, if it reports one.
    pub title: Option<String>,
    /// The agent's session id, if known.
    pub session_id: Option<String>,
}

/// How an activity entry ended.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum EntryStateView {
    /// Still running.
    #[default]
    Running,
    /// Exited with status 0.
    Passed,
    /// Exited with an error.
    Failed {
        /// The exit status, if known.
        exit: Option<i32>,
    },
    /// Interrupted before it finished.
    Interrupted,
}

/// One command in a terminal's activity log.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct ActivityEntryView {
    /// Entry id, unique within its terminal.
    pub id: u64,
    /// The command line (at most 16 KiB).
    pub command: String,
    /// How it is going or ended.
    pub state: EntryStateView,
    /// When it started, in milliseconds since the Unix epoch, if known.
    pub started_unix_ms: Option<u64>,
    /// How long it ran, in milliseconds, once it ended.
    pub duration_ms: Option<u64>,
    /// Bytes of output kept for it.
    pub output_bytes: u32,
    /// Whether its output was cut short.
    pub output_truncated: bool,
}

/// A request to add a Jetty hook to an agent's global settings.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct ConsentView {
    /// Adapter id (at most 64 bytes).
    pub adapter: String,
    /// Display name of the agent.
    pub agent_name: String,
    /// The exact settings file the addition goes to.
    pub path: String,
    /// The exact text that would be added.
    pub addition: String,
}

/// The user's answer to a [`ConsentView`].
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum ConsentChoice {
    /// Write the addition.
    #[default]
    Add,
    /// Ask again later.
    NotNow,
    /// Never ask for this adapter again.
    Never,
}

/// Which escape sequence carried a notification.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum NotifySourceView {
    /// `OSC 9`.
    #[default]
    Osc9,
    /// `OSC 99` (kitty).
    Osc99,
    /// `OSC 777;notify` (urxvt).
    Osc777,
}

/// A notification's urgency, when the program gave one.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum UrgencyView {
    /// Low.
    Low,
    /// Normal.
    #[default]
    Normal,
    /// Critical.
    Critical,
}

/// When a notification should show, when the program gave one.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum OccasionView {
    /// Always.
    #[default]
    Always,
    /// While the window is not focused.
    Unfocused,
    /// While the terminal is not visible.
    Invisible,
}

/// A desktop notification a terminal asked for. One per event, never merged.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct NotificationView {
    /// The terminal that asked.
    pub term: TerminalId,
    /// The sequence that carried it.
    pub source: NotifySourceView,
    /// Title (at most 256 chars), if any.
    pub title: Option<String>,
    /// Body (at most 2048 chars).
    pub body: String,
    /// Urgency, if given.
    pub urgency: Option<UrgencyView>,
    /// Occasion, if given.
    pub occasion: Option<OccasionView>,
}

/// A workspace's scratch terminal.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct ScratchView {
    /// The scratch terminal.
    pub term: TerminalId,
    /// Whether it is shown.
    pub shown: bool,
}

/// Which workspace a new connection's window shows. Later variants (the
/// switcher, the Overview) append.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum AttachTo {
    /// The most recently detached workspace, else a new one.
    #[default]
    Default,
    /// This workspace, if it exists and is detached.
    Workspace(WorkspaceId),
    /// A new workspace with one tab (New Window, New Workspace); never a
    /// detached one.
    NewWorkspace {
        /// The tab starts in this terminal's folder (it may belong to
        /// another window; only its folder is read). `None` or unknown: the
        /// default folder.
        cwd_from: Option<TerminalId>,
        /// The name the user gave it, taken as a rename takes one (trimmed
        /// and cut; it is then never named after its repo). `None` or blank:
        /// a generated name. Appended in `PROTO_VERSION` 23.
        name: Option<String>,
    },
    /// A window with no workspace yet, showing only the Overview. Appended in
    /// `PROTO_VERSION` 9; only `Attach` takes it. The window then picks a workspace with
    /// `SwitchWorkspace`.
    Overview,
    /// The tray helper: no window, no workspace; it receives the Overview and raises. Appended in
    /// `PROTO_VERSION` 9; only `Attach` takes it.
    Tray,
    /// A launch in single window mode (ADR-0031): with a window connected, the server carries out
    /// `request` in the window used most recently, raises it with `activation_token`, and answers
    /// [`ServerMsg::HandedOff`]; with none, this connection attaches as
    /// [`HandoffRequest::attach_to`] says. Appended in `PROTO_VERSION` 17; only `Attach` takes it.
    Handoff {
        /// What the launch asks for.
        request: HandoffRequest,
        /// The desktop activation token the launch was started with (at most 256 bytes of
        /// printable ASCII), for the raise.
        activation_token: Option<String>,
    },
}

/// What a launch in single window mode hands to the window used most recently
/// ([`AttachTo::Handoff`]). Appended in `PROTO_VERSION` 17.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum HandoffRequest {
    /// Only raise it (a plain `jetty`).
    #[default]
    Raise,
    /// Switch it to a new workspace (`jetty --new-workspace`), its tab started in `cwd_from`'s
    /// folder.
    NewWorkspace {
        /// As for [`AttachTo::NewWorkspace`].
        cwd_from: Option<TerminalId>,
    },
    /// Switch it to this workspace (`jetty --attach-workspace`).
    Workspace(WorkspaceId),
}

impl HandoffRequest {
    /// The attach this request makes when no window is connected: `Default`, `NewWorkspace` or
    /// `Workspace`, as the same launch outside single window mode.
    #[must_use]
    pub fn attach_to(self) -> AttachTo {
        match self {
            Self::Raise => AttachTo::Default,
            Self::NewWorkspace { cwd_from } => AttachTo::NewWorkspace {
                cwd_from,
                name: None,
            },
            Self::Workspace(id) => AttachTo::Workspace(id),
        }
    }
}

/// What the Overview is opened for.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum OverviewRequest {
    /// Just show it.
    #[default]
    Show,
    /// Show it with the "quit Jetty" confirmation raised.
    ConfirmQuitAll,
}

/// How much a terminal may interrupt the user.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum AttentionView {
    /// Notifies by the configured rules.
    #[default]
    Normal,
    /// Never notifies.
    Muted,
    /// Notifies on every change of status.
    Watched,
}

/// Which desktop services the tray helper found. Appended in `PROTO_VERSION` 9.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct DesktopServicesView {
    /// Whether a tray helper has reported yet.
    pub checked: bool,
    /// Whether a tray host (status notifier) is present.
    pub tray_host: bool,
    /// Whether a notification service is present.
    pub notification_service: bool,
}

/// One terminal in the Overview.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct OverviewTerminal {
    /// The terminal as every window sees it: id, context, status, status message and agent.
    pub view: TerminalView,
    /// Its title (at most 256 chars).
    pub title: String,
    /// Its working directory (at most 4096 bytes).
    pub cwd: Option<String>,
    /// Its attention setting.
    pub attention: AttentionView,
    /// Shown in a focused window's active tab, or previewed in a focused window's open Overview.
    pub looking: bool,
    /// The foreground process is not the shell.
    pub busy: bool,
}

/// One tab in the Overview.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct OverviewTab {
    /// Tab id.
    pub id: TabId,
    /// Display title (at most 256 chars).
    pub title: String,
    /// The loudest status of its terminals.
    pub status: StatusView,
    /// Its terminals.
    pub terminals: Vec<OverviewTerminal>,
}

/// One workspace in the Overview.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct OverviewWorkspace {
    /// Workspace id.
    pub id: WorkspaceId,
    /// Workspace name (at most 256 chars).
    pub name: String,
    /// The window showing it, or `None` when detached.
    pub window: Option<WindowId>,
    /// When it was detached, in seconds since the Unix epoch.
    pub detached_at_unix: Option<u64>,
    /// Index of its active tab.
    pub active_tab: u32,
    /// Its tabs.
    pub tabs: Vec<OverviewTab>,
    /// Its scratch terminal, if it has one.
    pub scratch_terminal: Option<OverviewTerminal>,
}

/// Every workspace with its tabs and terminals, for the Overview and the tray.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct OverviewView {
    /// All workspaces, shown and detached.
    pub workspaces: Vec<OverviewWorkspace>,
    /// What the tray helper found on the desktop.
    pub desktop: DesktopServicesView,
}

/// A recently closed session.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct SessionView {
    /// Session id.
    pub id: SessionId,
    /// Title at close time.
    pub title: String,
    /// Working directory at close time.
    pub cwd: Option<String>,
    /// The command that was running when Jetty closed the terminal, if its
    /// shell reported it through Jetty's integration (nonce-carrying marks).
    /// None for an idle shell, or a shell that exited on its own.
    pub last_command: Option<String>,
    /// Name of the profile the terminal was launched from (at most 256
    /// chars), if any.
    pub profile: Option<String>,
}

/// Where a launched terminal starts.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum LaunchCwd {
    /// The server's default folder.
    #[default]
    Default,
    /// The working directory of this terminal (it may belong to another
    /// window; only its folder is read). Unknown: the default folder.
    FromTerminal(TerminalId),
    /// This absolute path, already resolved by the client.
    Path(String),
}

/// The launching client's session variables (ADR-0030's list), each `None` when the client has none.
/// The server starts the tray helper with the latest window's `session_bus`; applying the rest to
/// shells is #294. Appended in `PROTO_VERSION` 18.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct ClientEnv {
    /// `DISPLAY`.
    pub display: Option<String>,
    /// `WAYLAND_DISPLAY`.
    pub wayland_display: Option<String>,
    /// `SSH_AUTH_SOCK`.
    pub ssh_auth_sock: Option<String>,
    /// `DBUS_SESSION_BUS_ADDRESS`: the D-Bus session bus the tray helper connects to.
    pub session_bus: Option<String>,
}

/// What to start: a profile resolved by the client, sent as plain data.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct LaunchSpec {
    /// Profile name (at most 256 chars; empty for none): kept with the
    /// terminal, and named in the notice when its command fails right after
    /// starting.
    pub profile: String,
    /// Program and arguments; empty means the user's shell.
    pub command: Vec<String>,
    /// Where it starts.
    pub cwd: LaunchCwd,
    /// Extra environment variables, applied in order.
    pub env: Vec<(String, String)>,
    /// Whether to inject shell integration when the program is a shell.
    pub shell_integration: bool,
    /// Opaque agent id (at most 64 bytes) when the profile hosts an agent.
    pub agent: Option<String>,
}

/// Where a launched terminal goes.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum LaunchPlace {
    /// A new tab.
    #[default]
    NewTab,
    /// A split of an existing terminal.
    Split {
        /// Terminal to split.
        term: TerminalId,
        /// Split direction.
        dir: SplitDir,
    },
}

/// Messages from client to server.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum ClientMsg {
    /// First message: protocol version and client build.
    Hello {
        /// Protocol version the client speaks.
        proto: u32,
        /// Client version string (at most 64 bytes).
        client_version: String,
    },
    /// The client display's refresh rate.
    Pace {
        /// Refresh rate in Hz.
        refresh_hz: f32,
    },
    /// The client finished drawing update `seq`.
    FrameDone {
        /// Sequence number of the update.
        seq: u64,
        /// Time spent drawing, in milliseconds.
        draw_ms: f32,
    },
    /// Keyboard input bytes for a terminal, written as given. The Jetty
    /// client sends [`ClientMsg::Key`] and [`ClientMsg::Text`] instead since
    /// `PROTO_VERSION` 10; tests and tools still use this.
    Input {
        /// Target terminal.
        term: TerminalId,
        /// Bytes to write to the PTY.
        bytes: Vec<u8>,
    },
    /// Text to paste: raw text, which the server encodes for the terminal's
    /// modes (bracketed when the program asked for it). Meaning changed in
    /// `PROTO_VERSION` 10; before it the client framed the text itself.
    Paste {
        /// Target terminal.
        term: TerminalId,
        /// Text to paste.
        text: String,
    },
    /// The terminal's viewport size changed.
    Resize {
        /// Target terminal.
        term: TerminalId,
        /// Columns.
        cols: u16,
        /// Rows.
        rows: u16,
    },
    /// Scroll the viewport; positive is toward older lines.
    Scroll {
        /// Target terminal.
        term: TerminalId,
        /// Lines to scroll.
        delta: i32,
    },
    /// Return the viewport to the live bottom.
    ScrollToBottom {
        /// Target terminal.
        term: TerminalId,
    },
    /// A mouse event for a terminal that requested reporting.
    Mouse {
        /// Target terminal.
        term: TerminalId,
        /// The event.
        event: MouseEvent,
    },
    /// Asks for the text between two `(line, column)` positions, answered with
    /// [`ServerMsg::SelectedText`]. Lines are live-relative: 0 is the top line of
    /// the live screen and negative lines are history. The server resolves them
    /// against its own scroll position, so the client's (possibly stale)
    /// `display_offset` plays no part: viewport row `r` is line
    /// `r - display_offset` of the update that showed it.
    SelectText {
        /// Target terminal.
        term: TerminalId,
        /// Selection start.
        start: (i32, u16),
        /// Selection end.
        end: (i32, u16),
        /// Rectangular selection.
        block: bool,
    },
    /// Open a new tab, optionally in another terminal's working directory.
    NewTab {
        /// Terminal whose cwd to inherit.
        cwd_from: Option<TerminalId>,
    },
    /// Split a terminal.
    Split {
        /// Terminal to split.
        term: TerminalId,
        /// Split direction.
        dir: SplitDir,
    },
    /// Close a terminal.
    CloseTerminal {
        /// Terminal to close.
        term: TerminalId,
    },
    /// Close a tab and its terminals.
    CloseTab {
        /// Tab to close.
        tab: TabId,
    },
    /// Focus a terminal.
    Focus {
        /// Terminal to focus.
        term: TerminalId,
    },
    /// Activate the tab at `index`.
    SelectTab {
        /// Tab index.
        index: u32,
    },
    /// Move a tab.
    MoveTab {
        /// Current index.
        from: u32,
        /// New index.
        to: u32,
    },
    /// Rename a tab; `None` clears the custom title.
    RenameTab {
        /// Tab to rename.
        tab: TabId,
        /// New title (at most 256 chars).
        title: Option<String>,
    },
    /// Reopen a recently closed session.
    ReopenClosed {
        /// Session to reopen.
        session: SessionId,
        /// Also re-run the session's last command once the shell is ready.
        rerun: bool,
        /// Reopen through this launch (a profile) instead of the plain shell.
        /// Validated as `Launch` is.
        launch: Option<LaunchSpec>,
    },
    /// Close everything and stop the server.
    QuitAll,
    /// Disconnect, leaving the workspace running.
    Detach,
    /// Set the ratio of the split separating terminals `a` and `b` in a tab
    /// (their lowest common split). Sent once at the end of a separator drag.
    SetRatio {
        /// The tab.
        tab: TabId,
        /// A terminal on one side of the split.
        a: TerminalId,
        /// A terminal on the other side.
        b: TerminalId,
        /// Fraction given to the left/top side; the server clamps it to
        /// 0.05..=0.95. Must be finite.
        ratio: f32,
    },
    /// Second message, right after `Hello`: what this window shows.
    Attach {
        /// The workspace to show.
        to: AttachTo,
        /// What the first tab runs when this attach creates a workspace
        /// (`AttachTo::NewWorkspace`, or `Default` with nothing detached);
        /// ignored otherwise. A `LaunchCwd::FromTerminal` in it is ignored:
        /// `NewWorkspace.cwd_from` says the folder.
        launch: Option<LaunchSpec>,
        /// The launching client's session variables. Appended in `PROTO_VERSION` 18. Boxed: by value it makes
        /// this the largest `ClientMsg` variant by a wide margin, and every enum that holds a message larger.
        env: Box<ClientEnv>,
    },
    /// Move a tab of this window's workspace into a new window.
    MoveTabToNewWindow {
        /// The tab to move.
        tab: TabId,
    },
    /// A tab was dragged out and released outside this window.
    DropTabOutside {
        /// The dragged tab.
        tab: TabId,
    },
    /// This window takes a tab offered with `TabDropOffered`, at `index`
    /// (`None` appends).
    ClaimDroppedTab {
        /// The offered tab.
        tab: TabId,
        /// Where to insert it; the server clamps it.
        index: Option<u32>,
    },
    /// Show or hide this window's scratch terminal (starting it the first time).
    ToggleScratch,
    /// Turn this window's scratch terminal into a tab.
    PromoteScratch,
    /// Retired in `PROTO_VERSION` 10: answered with exactly one empty
    /// [`ServerMsg::SelectedText`]. Use [`ClientMsg::SelectRange`]. It was
    /// [`ClientMsg::SelectText`] with absolute lines that output cannot shift.
    SelectTextAbs {
        /// Target terminal.
        term: TerminalId,
        /// The [`TermUpdate::epoch`] the lines were taken from.
        epoch: u32,
        /// Selection start `(absolute line, column)`.
        start: (u64, u16),
        /// Selection end.
        end: (u64, u16),
        /// Rectangular selection.
        block: bool,
    },
    /// Start a terminal from a resolved profile.
    Launch {
        /// What to run.
        spec: LaunchSpec,
        /// Where it goes.
        place: LaunchPlace,
    },
    /// The window's workspace preferences; sent once the handshake completes, and again when they change.
    SetPrefs(ClientPrefs),
    /// Show another workspace in this window (`Default` is ignored). A workspace shown elsewhere is swapped.
    ///
    /// From a workspace-less window (attached with `AttachTo::Overview`) it attaches the chosen
    /// detached workspace, or a new one, into this window; a workspace shown in another window is
    /// refused with a notice, never swapped.
    SwitchWorkspace {
        /// The workspace to show.
        to: AttachTo,
        /// A terminal to start in it, as for `Attach`.
        launch: Option<LaunchSpec>,
    },
    /// Rename a workspace.
    RenameWorkspace {
        /// The workspace.
        workspace: WorkspaceId,
        /// The new name (at most 256 chars).
        name: String,
    },
    /// Move a tab to another workspace.
    MoveTabToWorkspace {
        /// The tab.
        tab: TabId,
        /// Where it goes.
        to: WorkspaceTarget,
    },
    /// Move a terminal to another workspace.
    MoveTerminalToWorkspace {
        /// The terminal.
        term: TerminalId,
        /// Where it goes.
        to: WorkspaceTarget,
    },
    /// The user looked at this terminal: clear its unseen-output status.
    MarkSeen {
        /// The terminal.
        term: TerminalId,
    },
    /// Ask for the kept output of an activity entry; answered with
    /// `ServerMsg::ActivityOutput`.
    ActivityOutput {
        /// The terminal.
        term: TerminalId,
        /// The entry id.
        entry: u64,
    },
    /// The user's answer to a `ServerMsg::ConsentRequest`.
    Consent {
        /// Adapter id the request named (at most 64 bytes).
        adapter: String,
        /// The answer.
        choice: ConsentChoice,
    },
    /// Start or stop receiving `ServerMsg::Overview`; sent by a window showing the Overview and by the
    /// tray. Appended in `PROTO_VERSION` 9.
    SubscribeOverview {
        /// Whether to receive it.
        on: bool,
    },
    /// The Overview previews this terminal (or none): it counts as looked at while the window is
    /// focused.
    Preview {
        /// The terminal, or `None` to stop.
        term: Option<TerminalId>,
    },
    /// Bring a terminal to the front: show it in a window, reopening its workspace if detached.
    Reveal {
        /// The terminal.
        term: TerminalId,
        /// A desktop activation token to pass to the window raise (at most 256 bytes of printable ASCII).
        activation_token: Option<String>,
    },
    /// Set a terminal's attention.
    SetAttention {
        /// The terminal.
        term: TerminalId,
        /// The new attention.
        attention: AttentionView,
    },
    /// This window gained or lost focus.
    WindowFocused {
        /// Whether it has focus now.
        focused: bool,
    },
    /// Open the Overview in a window (any window, or a new one).
    ShowOverview {
        /// A desktop activation token, as for `Reveal`.
        activation_token: Option<String>,
        /// What to open it for.
        request: OverviewRequest,
    },
    /// From the tray helper only: which desktop services it found.
    DesktopServices {
        /// Whether a tray host is present.
        tray_host: bool,
        /// Whether a notification service is present.
        notification_service: bool,
        /// A short hint for the user when something is missing (at most 2048 bytes).
        hint: Option<String>,
    },
    /// A key event for a terminal; the server's engine decides which bytes
    /// the program receives. Appended in `PROTO_VERSION` 10.
    Key {
        /// Target terminal.
        term: TerminalId,
        /// The event.
        event: KeyEvent,
    },
    /// Text with no key behind it, such as an input-method commit. Appended in
    /// `PROTO_VERSION` 10.
    Text {
        /// Target terminal.
        term: TerminalId,
        /// The text (at most `MAX_INPUT` bytes).
        text: String,
    },
    /// The terminal gained or lost the keyboard's focus. The server sends the
    /// program a focus report if it asked for them. Appended in
    /// `PROTO_VERSION` 10.
    FocusReport {
        /// Target terminal.
        term: TerminalId,
        /// Whether it has focus.
        focused: bool,
    },
    /// Ask for the text between two positions. Answered with exactly one
    /// [`ServerMsg::SelectedText`], empty if a position names text the
    /// terminal no longer holds. Appended in `PROTO_VERSION` 10.
    SelectRange {
        /// Target terminal.
        term: TerminalId,
        /// The range, both ends included.
        range: PosRange,
        /// Rectangular selection.
        block: bool,
    },
    /// Ask for the word or line around a position. Answered with exactly one
    /// [`ServerMsg::Span`] carrying the same `request`. Appended in
    /// `PROTO_VERSION` 10.
    Span {
        /// Target terminal.
        term: TerminalId,
        /// The client's id for this request, echoed in the answer.
        request: u32,
        /// The position.
        at: Pos,
        /// Word or line.
        kind: SpanKind,
        /// Characters besides letters and digits that belong to a word (at
        /// most `MAX_WORD_CHARS` bytes).
        word_chars: String,
    },
    /// Search a terminal's text. Answered with exactly one
    /// [`ServerMsg::SearchResult`] carrying the same `request`. Appended in
    /// `PROTO_VERSION` 10.
    Search {
        /// Target terminal.
        term: TerminalId,
        /// The client's id for this request, echoed in the answer.
        request: u32,
        /// What to search for, and from where.
        query: SearchQuery,
    },
    /// Every match of a pattern whose first cell lies in a range. Answered with
    /// exactly one [`ServerMsg::SearchMatches`] carrying the same `request`.
    /// `query.from` and `query.direction` are ignored. Appended in
    /// `PROTO_VERSION` 12.
    SearchVisible {
        /// Target terminal.
        term: TerminalId,
        /// The client's id for this request, echoed in the answer.
        request: u32,
        /// What to search for.
        query: SearchQuery,
        /// Where matches may start, both ends included.
        within: PosRange,
    },
    /// Scroll the viewport so the row of `at` shows: unchanged when it already
    /// does, otherwise that row goes to the viewport's middle. No answer; a
    /// position the terminal no longer holds does nothing. Appended in
    /// `PROTO_VERSION` 12.
    ScrollTo {
        /// Target terminal.
        term: TerminalId,
        /// The position to reveal.
        at: Pos,
    },
    /// Scroll the viewport to exactly `offset` rows back from the live
    /// screen, clamped to the history the terminal holds; 0 is the live
    /// screen, as [`ClientMsg::ScrollToBottom`]. No answer. Appended in
    /// `PROTO_VERSION` 13.
    ScrollToOffset {
        /// Target terminal.
        term: TerminalId,
        /// The wanted `display_offset`.
        offset: u32,
    },
    /// The Overview's Clear all: mark every terminal in every workspace seen,
    /// as `MarkSeen` does for one. Appended in `PROTO_VERSION` 14.
    MarkAllSeen,
    /// Turn a pane of this window's workspace into a new tab after its own.
    /// Appended in `PROTO_VERSION` 15.
    PromotePane {
        /// The pane's terminal.
        term: TerminalId,
    },
    /// Ends a workspace: every terminal of it ends and its sessions go to Recently closed (spec §5.2). Appended in
    /// `PROTO_VERSION` 16.
    EndWorkspace {
        /// The workspace to end, shown or detached.
        workspace: WorkspaceId,
    },
    /// The window's preview lets go of the size it gave `term` with [`ClientMsg::Resize`] (the keyboard left
    /// the preview). The window showing `term`, if another, gets [`ServerMsg::SizeReleased`]. Appended in
    /// `PROTO_VERSION` 17.
    ReleasePreviewSize {
        /// The previewed terminal.
        term: TerminalId,
    },
    /// Bring the window showing `workspace` to the front and change nothing in it: not its tab, its focused pane or
    /// its scratch terminal (the Overview opening a workspace row; [`ClientMsg::Reveal`] focuses a terminal). A
    /// detached workspace is delivered as `Reveal` delivers one. Appended in `PROTO_VERSION` 17.
    RaiseWorkspace {
        /// The workspace.
        workspace: WorkspaceId,
        /// A desktop activation token, as for `Reveal`.
        activation_token: Option<String>,
    },
    /// The answer to `term`'s re-run prompt ([`TerminalView::held_command`]): with `run` the server types the held
    /// command at the shell's prompt, without it drops the command. A terminal running a program keeps its command
    /// and the window gets a notice. Appended in `PROTO_VERSION` 20.
    AnswerHeld {
        /// The terminal, in the window's workspace.
        term: TerminalId,
        /// Run the command (`false`: drop it).
        run: bool,
    },
    /// Move terminal `term`, in whichever workspace holds it, into a new workspace and open a window on it (the
    /// Overview's "Move to New Window"): alone in its tab the tab goes, from a split it becomes the new workspace's
    /// only tab. A workspace's only terminal and the scratch terminal stay. In single window mode the new workspace
    /// stays detached (ADR-0031). Appended in `PROTO_VERSION` 21.
    MoveTerminalToNewWindow {
        /// The terminal.
        term: TerminalId,
    },
    /// Ask for the link under a position. Answered with exactly one [`ServerMsg::Link`] carrying the same
    /// `request`. Appended in `PROTO_VERSION` 22.
    LinkAt {
        /// Target terminal.
        term: TerminalId,
        /// The client's id for this request, echoed in the answer.
        request: u32,
        /// The position.
        at: Pos,
    },
}

/// Messages from server to client.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum ServerMsg {
    /// Handshake accepted.
    Welcome {
        /// Protocol version.
        proto: u32,
        /// Server version string.
        server_version: String,
    },
    /// Handshake refused: versions do not match.
    Incompatible {
        /// The server's protocol version.
        server_proto: u32,
        /// Server version string.
        server_version: String,
    },
    /// The attached workspace, in full.
    Workspace(WorkspaceView),
    /// A screen update.
    TermUpdate(TermUpdate),
    /// The text of the current selection.
    SelectedText {
        /// Selected text.
        text: String,
    },
    /// The recently closed list.
    ClosedSessions(Vec<SessionView>),
    /// Whether a terminal's foreground process is something other than the shell.
    ForegroundBusy {
        /// The terminal.
        term: TerminalId,
        /// True if busy.
        busy: bool,
    },
    /// A message to show the user.
    Notice {
        /// Message text.
        text: String,
    },
    /// This client's window was closed on purpose (its last terminal ended,
    /// or Quit all). Sent last; the connection closes right after, and the
    /// client should exit instead of reporting a lost server.
    WindowClosed,
    /// Open a new window (a new client process) showing `workspace`.
    OpenWindow {
        /// The workspace the new window shows.
        workspace: WorkspaceId,
    },
    /// Another window released `tab` outside itself; claim it if the pointer
    /// just entered this window.
    TabDropOffered {
        /// The offered tab.
        tab: TabId,
    },
    /// Every workspace, sent on attach and whenever the list, a name, or what is shown changes.
    Workspaces(Vec<WorkspaceSummary>),
    /// `term` moved into another repo; offer to move it to that repo's workspace.
    RepoOffer {
        /// The terminal that moved.
        term: TerminalId,
        /// The repository id (at most 4096 bytes).
        repo: String,
        /// The repository's display name (at most 256 chars).
        repo_name: String,
    },
    /// Changed entries of a terminal's activity log: each is inserted, or
    /// replaces the entry with the same `id`.
    Activity {
        /// The terminal.
        term: TerminalId,
        /// Empty the terminal's list first.
        reset: bool,
        /// Entries to upsert (at most 1000).
        entries: Vec<ActivityEntryView>,
    },
    /// The kept output of one activity entry.
    ActivityOutput {
        /// The terminal.
        term: TerminalId,
        /// The entry id.
        entry: u64,
        /// The output text (at most 1 MiB).
        text: String,
        /// Whether the output was cut short.
        truncated: bool,
    },
    /// Ask the user before adding a Jetty hook to an agent's settings;
    /// answered with `ClientMsg::Consent`.
    ConsentRequest(ConsentView),
    /// A terminal asked for a desktop notification. One message per event,
    /// never merged.
    TerminalNotification(NotificationView),
    /// The Overview; sent to subscribers on every change. Appended in `PROTO_VERSION` 9.
    Overview(OverviewView),
    /// Raise this window to the front.
    Raise {
        /// A desktop activation token (at most 256 bytes of printable ASCII).
        activation_token: Option<String>,
    },
    /// There is no window to show the Overview in: the requester spawns `jetty --overview`.
    OpenOverview {
        /// What to open it for.
        request: OverviewRequest,
    },
    /// Open the Overview in this window with this request.
    OverviewRequest(OverviewRequest),
    /// The answer to [`ClientMsg::Span`]; `None` when the position names no
    /// text. Appended in `PROTO_VERSION` 10.
    Span {
        /// The terminal.
        term: TerminalId,
        /// The request's id.
        request: u32,
        /// The span, both ends included.
        range: Option<PosRange>,
    },
    /// The answer to [`ClientMsg::Search`]. Appended in `PROTO_VERSION` 10.
    SearchResult {
        /// The terminal.
        term: TerminalId,
        /// The request's id.
        request: u32,
        /// What the search found.
        outcome: SearchOutcome,
    },
    /// How many terminals need the user (Needs you, not muted) across every workspace. Sent to every window
    /// showing a workspace when it attaches and whenever the count changes; a window with no workspace (an
    /// observer) never gets it. Appended in `PROTO_VERSION` 11.
    NeedsYou {
        /// The count.
        count: u32,
    },
    /// The answer to [`ClientMsg::SearchVisible`]: the matches that start in
    /// its range, in text order, at most `MAX_VISIBLE_MATCHES`; empty when
    /// the pattern is bad or the position is gone. Appended in
    /// `PROTO_VERSION` 12.
    SearchMatches {
        /// The terminal.
        term: TerminalId,
        /// The request's id.
        request: u32,
        /// The matches, both ends included.
        matches: Vec<PosRange>,
    },
    /// Another window's preview let go of the size it gave `term`, a terminal of this window's workspace: the
    /// window sends `term`'s size again. Appended in `PROTO_VERSION` 17.
    SizeReleased {
        /// The terminal.
        term: TerminalId,
    },
    /// The answer to an [`AttachTo::Handoff`] attach when the server carried out the request in
    /// another window: the connection closes right after, and the launching process exits
    /// without showing a window. Appended in `PROTO_VERSION` 17.
    HandedOff,
    /// The answer to [`ClientMsg::LinkAt`]; `None` when no link is under the position, the position is gone, or
    /// the terminal is not the client's. Appended in `PROTO_VERSION` 22.
    Link {
        /// The terminal.
        term: TerminalId,
        /// The request's id.
        request: u32,
        /// The link.
        link: Option<LinkView>,
    },
}

/// A link under a position: the text it covers and what it names. Appended in `PROTO_VERSION` 22.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct LinkView {
    /// The text the link covers, in text order, both ends of each included (at most `MAX_LINK_RANGES`). An OSC 8
    /// link with an `id` may cover several runs; a detected link covers one, which may wrap across rows.
    pub ranges: Vec<PosRange>,
    /// What the link names.
    pub target: LinkTargetView,
}

impl LinkView {
    /// A link covering `ranges` that names `target`.
    #[must_use]
    pub fn new(ranges: Vec<PosRange>, target: LinkTargetView) -> Self {
        Self { ranges, target }
    }
}

/// What a link names, resolved by the server. Only `Url` and `File` open; the refused kinds are shown but never
/// opened. Every string is at most `MAX_LINK_BYTES` bytes. Appended in `PROTO_VERSION` 22.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum LinkTargetView {
    /// An `http` or `https` URL.
    Url(String),
    /// A local file.
    File {
        /// Absolute and normalised.
        path: String,
        /// The 1-based line.
        line: Option<u32>,
        /// The 1-based column.
        col: Option<u32>,
    },
    /// A URI whose scheme is not `http`, `https` or `file`; the scheme.
    RefusedScheme(String),
    /// A `file://` URL naming another machine; the host.
    RefusedHost(String),
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::row::{Color, Run, Style};
    use crate::{FrameReader, KeyCode, KeyKind, KeyName, ScreenView, write_msg};

    fn t(n: u64) -> TerminalId {
        TerminalId(n)
    }

    fn full_spec() -> LaunchSpec {
        LaunchSpec {
            profile: "Claude Code here".into(),
            command: vec!["claude".into(), "--resume".into()],
            cwd: LaunchCwd::FromTerminal(TerminalId(3)),
            env: vec![("FOO".into(), "bar".into())],
            shell_integration: true,
            agent: Some("claude-code".into()),
        }
    }

    fn client_msgs() -> Vec<ClientMsg> {
        let mut msgs = vec![
            ClientMsg::Hello {
                proto: 1,
                client_version: "0.1.0".into(),
            },
            ClientMsg::Pace { refresh_hz: 144.0 },
            ClientMsg::FrameDone {
                seq: 9,
                draw_ms: 1.5,
            },
            ClientMsg::Input {
                term: t(1),
                bytes: vec![0, 1, 255],
            },
            ClientMsg::Paste {
                term: t(1),
                text: "héllo".into(),
            },
            ClientMsg::Resize {
                term: t(1),
                cols: 80,
                rows: 24,
            },
            ClientMsg::Scroll {
                term: t(1),
                delta: -5,
            },
            ClientMsg::ScrollToBottom { term: t(2) },
            ClientMsg::Mouse {
                term: t(1),
                event: MouseEvent {
                    kind: MouseKind::WheelUp,
                    button: 1,
                    col: 3,
                    row: 4,
                    mods: 5,
                },
            },
            ClientMsg::SelectText {
                term: t(1),
                start: (-3, 2),
                end: (4, 9),
                block: true,
            },
            ClientMsg::NewTab {
                cwd_from: Some(t(3)),
            },
            ClientMsg::NewTab { cwd_from: None },
            ClientMsg::Split {
                term: t(1),
                dir: SplitDir::Down,
            },
            ClientMsg::CloseTerminal { term: t(1) },
            ClientMsg::CloseTab { tab: TabId(4) },
            ClientMsg::Focus { term: t(2) },
            ClientMsg::SelectTab { index: 2 },
            ClientMsg::MoveTab { from: 0, to: 3 },
            ClientMsg::RenameTab {
                tab: TabId(4),
                title: Some("build".into()),
            },
            ClientMsg::RenameTab {
                tab: TabId(4),
                title: None,
            },
            ClientMsg::ReopenClosed {
                session: SessionId(8),
                rerun: true,
                launch: None,
            },
            ClientMsg::ReopenClosed {
                session: SessionId(8),
                rerun: false,
                launch: Some(full_spec()),
            },
            ClientMsg::MarkSeen { term: t(3) },
            ClientMsg::ActivityOutput {
                term: t(3),
                entry: 77,
            },
            ClientMsg::Consent {
                adapter: "claude-code".into(),
                choice: ConsentChoice::NotNow,
            },
            ClientMsg::QuitAll,
            ClientMsg::Detach,
            ClientMsg::SetRatio {
                tab: TabId(4),
                a: t(1),
                b: t(2),
                ratio: 0.3,
            },
        ];
        msgs.extend(client_msgs_since_3());
        msgs.extend(client_msgs_since_10());
        msgs.extend(client_msgs_since_12());
        msgs.extend(client_msgs_since_13());
        msgs.extend(client_msgs_since_14_to_17());
        msgs.extend(client_msgs_since_20());
        msgs
    }

    /// Client messages appended in `PROTO_VERSION` 20 and 21, then those of 22.
    fn client_msgs_since_20() -> Vec<ClientMsg> {
        let mut msgs = vec![
            ClientMsg::AnswerHeld {
                term: TerminalId(3),
                run: true,
            },
            // Appended in `PROTO_VERSION` 21.
            ClientMsg::MoveTerminalToNewWindow {
                term: TerminalId(3),
            },
        ];
        msgs.extend(client_msgs_since_22());
        msgs
    }

    /// Client messages appended in `PROTO_VERSION` 22.
    fn client_msgs_since_22() -> Vec<ClientMsg> {
        vec![ClientMsg::LinkAt {
            term: t(1),
            request: 9,
            at: Pos::new(ScreenView::Alternate, 4, 3),
        }]
    }

    /// Client messages appended in `PROTO_VERSION` 15.
    fn client_msgs_since_15() -> Vec<ClientMsg> {
        vec![ClientMsg::PromotePane {
            term: TerminalId(3),
        }]
    }

    /// Client messages appended in `PROTO_VERSION` 14 to 17.
    fn client_msgs_since_14_to_17() -> Vec<ClientMsg> {
        let mut msgs = client_msgs_since_14();
        msgs.extend(client_msgs_since_15());
        msgs.extend(client_msgs_since_16());
        msgs.extend(client_msgs_since_17());
        msgs
    }

    /// Client messages appended in `PROTO_VERSION` 17.
    fn client_msgs_since_17() -> Vec<ClientMsg> {
        let handoff = |request| ClientMsg::Attach {
            to: AttachTo::Handoff {
                request,
                activation_token: Some("tok".into()),
            },
            launch: None,
            env: Box::default(),
        };
        vec![
            ClientMsg::ReleasePreviewSize {
                term: TerminalId(3),
            },
            ClientMsg::RaiseWorkspace {
                workspace: WorkspaceId(7),
                activation_token: Some("tok".into()),
            },
            ClientMsg::RaiseWorkspace {
                workspace: WorkspaceId(7),
                activation_token: None,
            },
            handoff(HandoffRequest::Raise),
            handoff(HandoffRequest::NewWorkspace {
                cwd_from: Some(TerminalId(4)),
            }),
            handoff(HandoffRequest::Workspace(WorkspaceId(7))),
            ClientMsg::Attach {
                to: AttachTo::Handoff {
                    request: HandoffRequest::NewWorkspace { cwd_from: None },
                    activation_token: None,
                },
                launch: Some(full_spec()),
                env: Box::default(),
            },
        ]
    }

    /// Client messages appended in `PROTO_VERSION` 16.
    fn client_msgs_since_16() -> Vec<ClientMsg> {
        vec![ClientMsg::EndWorkspace {
            workspace: WorkspaceId(7),
        }]
    }

    /// Client messages appended in `PROTO_VERSION` 14.
    fn client_msgs_since_14() -> Vec<ClientMsg> {
        vec![ClientMsg::MarkAllSeen]
    }

    /// Client messages appended in `PROTO_VERSION` 13.
    fn client_msgs_since_13() -> Vec<ClientMsg> {
        vec![ClientMsg::ScrollToOffset {
            term: t(1),
            offset: 42,
        }]
    }

    /// Client messages appended in `PROTO_VERSION` 12.
    fn client_msgs_since_12() -> Vec<ClientMsg> {
        vec![
            ClientMsg::SearchVisible {
                term: t(1),
                request: 4,
                query: SearchQuery::new("a.c".into(), Pos::default()),
                within: PosRange::new(
                    Pos::new(ScreenView::Primary, 4, 0),
                    Pos::new(ScreenView::Primary, 9, 0),
                ),
            },
            ClientMsg::ScrollTo {
                term: t(1),
                at: Pos::new(ScreenView::Primary, 4, 3),
            },
        ]
    }

    /// Client messages appended in `PROTO_VERSION` 10.
    fn client_msgs_since_10() -> Vec<ClientMsg> {
        vec![
            ClientMsg::Key {
                term: t(1),
                event: KeyEvent::new(KeyCode::Named(KeyName::PageUp), KeyKind::Repeat),
            },
            ClientMsg::Text {
                term: t(1),
                text: "日本".into(),
            },
            ClientMsg::FocusReport {
                term: t(1),
                focused: false,
            },
            ClientMsg::SelectRange {
                term: t(1),
                range: PosRange::new(
                    Pos::new(ScreenView::Primary, 4, 0),
                    Pos::new(ScreenView::Primary, 6, 9),
                ),
                block: true,
            },
            ClientMsg::Span {
                term: t(1),
                request: 2,
                at: Pos::new(ScreenView::Primary, 4, 3),
                kind: SpanKind::Word,
                word_chars: "-_".into(),
            },
            ClientMsg::Search {
                term: t(1),
                request: 3,
                query: SearchQuery::new("a.c".into(), Pos::new(ScreenView::Primary, 4, 3)),
            },
        ]
    }

    /// The client messages appended since `PROTO_VERSION` 3.
    fn client_msgs_since_3() -> Vec<ClientMsg> {
        vec![
            ClientMsg::Attach {
                to: AttachTo::Default,
                launch: None,
                env: Box::default(),
            },
            ClientMsg::Attach {
                to: AttachTo::NewWorkspace {
                    cwd_from: None,
                    name: None,
                },
                launch: Some(full_spec()),
                env: Box::default(),
            },
            ClientMsg::Attach {
                to: AttachTo::Workspace(WorkspaceId(7)),
                launch: None,
                env: Box::default(),
            },
            ClientMsg::Attach {
                to: AttachTo::NewWorkspace {
                    cwd_from: Some(t(3)),
                    name: Some("w".repeat(256)),
                },
                launch: None,
                env: Box::default(),
            },
            ClientMsg::MoveTabToNewWindow { tab: TabId(4) },
            ClientMsg::DropTabOutside { tab: TabId(4) },
            ClientMsg::ClaimDroppedTab {
                tab: TabId(4),
                index: Some(2),
            },
            ClientMsg::ClaimDroppedTab {
                tab: TabId(4),
                index: None,
            },
            ClientMsg::ToggleScratch,
            ClientMsg::PromoteScratch,
            ClientMsg::SelectTextAbs {
                term: t(1),
                epoch: 2,
                start: (300, 2),
                end: (301, 9),
                block: true,
            },
            ClientMsg::Launch {
                spec: full_spec(),
                place: LaunchPlace::Split {
                    term: t(2),
                    dir: SplitDir::Down,
                },
            },
            ClientMsg::Launch {
                spec: LaunchSpec::default(),
                place: LaunchPlace::NewTab,
            },
            ClientMsg::SetPrefs(ClientPrefs {
                window_mode: WindowModeView::Switcher,
                auto_workspace_per_repo: true,
            }),
            ClientMsg::SetPrefs(ClientPrefs::default()),
            ClientMsg::SwitchWorkspace {
                to: AttachTo::Workspace(WorkspaceId(7)),
                launch: None,
            },
            ClientMsg::SwitchWorkspace {
                to: AttachTo::NewWorkspace {
                    cwd_from: None,
                    name: None,
                },
                launch: Some(full_spec()),
            },
            ClientMsg::RenameWorkspace {
                workspace: WorkspaceId(7),
                name: "jetty".into(),
            },
            ClientMsg::MoveTabToWorkspace {
                tab: TabId(3),
                to: WorkspaceTarget::Existing(WorkspaceId(2)),
            },
            ClientMsg::MoveTabToWorkspace {
                tab: TabId(3),
                to: WorkspaceTarget::New,
            },
            ClientMsg::MoveTerminalToWorkspace {
                term: t(5),
                to: WorkspaceTarget::Repo,
            },
        ]
    }

    /// Client messages appended in `PROTO_VERSION` 9.
    fn client_msgs_since_9() -> Vec<ClientMsg> {
        vec![
            ClientMsg::Attach {
                to: AttachTo::Overview,
                launch: None,
                env: Box::default(),
            },
            ClientMsg::Attach {
                to: AttachTo::Tray,
                launch: None,
                env: Box::default(),
            },
            ClientMsg::SwitchWorkspace {
                to: AttachTo::Workspace(WorkspaceId(2)),
                launch: None,
            },
            ClientMsg::SubscribeOverview { on: true },
            ClientMsg::Preview { term: Some(t(4)) },
            ClientMsg::Preview { term: None },
            ClientMsg::Reveal {
                term: t(7),
                activation_token: Some("tok".into()),
            },
            ClientMsg::Reveal {
                term: t(7),
                activation_token: None,
            },
            ClientMsg::SetAttention {
                term: t(7),
                attention: AttentionView::Watched,
            },
            ClientMsg::WindowFocused { focused: true },
            ClientMsg::ShowOverview {
                activation_token: Some("tok".into()),
                request: OverviewRequest::ConfirmQuitAll,
            },
            ClientMsg::ShowOverview {
                activation_token: None,
                request: OverviewRequest::Show,
            },
            ClientMsg::DesktopServices {
                tray_host: true,
                notification_service: false,
                hint: Some("no tray host".into()),
            },
        ]
    }

    /// Server messages appended in `PROTO_VERSION` 9.
    fn server_msgs_since_9() -> Vec<ServerMsg> {
        let term = OverviewTerminal {
            view: TerminalView {
                id: t(3),
                status: StatusView::Working,
                status_msg: Some("busy".into()),
                ..TerminalView::default()
            },
            title: "zsh".into(),
            cwd: Some("/home".into()),
            attention: AttentionView::Watched,
            looking: true,
            busy: true,
        };
        let view = OverviewView {
            workspaces: vec![
                OverviewWorkspace {
                    id: WorkspaceId(1),
                    name: "one".into(),
                    window: Some(WindowId(2)),
                    detached_at_unix: None,
                    active_tab: 1,
                    tabs: vec![OverviewTab {
                        id: TabId(4),
                        title: "tab".into(),
                        status: StatusView::Done,
                        terminals: vec![term.clone()],
                    }],
                    scratch_terminal: Some(term),
                },
                OverviewWorkspace::default(),
            ],
            desktop: DesktopServicesView {
                checked: true,
                tray_host: true,
                notification_service: false,
            },
        };
        vec![
            ServerMsg::Overview(view),
            ServerMsg::Overview(OverviewView::default()),
            ServerMsg::Raise {
                activation_token: Some("tok".into()),
            },
            ServerMsg::Raise {
                activation_token: None,
            },
            ServerMsg::OpenOverview {
                request: OverviewRequest::ConfirmQuitAll,
            },
            ServerMsg::OverviewRequest(OverviewRequest::Show),
        ]
    }

    fn sample_workspace() -> WorkspaceView {
        let layout = LayoutView {
            nodes: vec![
                LayoutNode::Split {
                    dir: SplitDir::Right,
                    ratio: 0.25,
                },
                LayoutNode::Leaf(t(1)),
                LayoutNode::Leaf(t(2)),
            ],
        };
        WorkspaceView {
            id: WorkspaceId(1),
            name: "workspace-1".into(),
            tabs: vec![TabView {
                id: TabId(1),
                title: "zsh".into(),
                layout,
                focused: t(2),
                status: StatusView::NeedsYou,
            }],
            active_tab: 0,
            scratch: Some(ScratchView {
                term: t(9),
                shown: true,
            }),
            terminals: vec![
                TerminalView {
                    id: t(1),
                    context: Some(ContextView {
                        repo: "/r/.git".into(),
                        repo_name: "r".into(),
                        worktree: Some("/r/wt".into()),
                        branch: BranchView::Named("main".into()),
                    }),
                    ..TerminalView::default()
                },
                TerminalView {
                    id: t(2),
                    context: Some(ContextView {
                        repo: "/r/.git".into(),
                        repo_name: "r".into(),
                        worktree: None,
                        branch: BranchView::Detached("abc1234".into()),
                    }),
                    status: StatusView::Working,
                    status_msg: Some("thinking".into()),
                    agent: Some(AgentView {
                        adapter: "claude-code".into(),
                        name: "Claude Code".into(),
                        title: Some("fix the bug".into()),
                        session_id: None,
                    }),
                    profile: Some("Claude Code here".into()),
                    held_command: Some("npm run dev".into()),
                },
                TerminalView {
                    id: t(3),
                    context: Some(ContextView::default()),
                    ..TerminalView::default()
                },
                TerminalView::default(),
            ],
            repo: Some("/r/.git".into()),
        }
    }

    fn server_msgs() -> Vec<ServerMsg> {
        let style = Style {
            fg: Color::Rgb(1, 2, 3),
            bg: Color::Indexed(4),
            flags: 33,
        };
        let update = TermUpdate {
            term: t(1),
            seq: 77,
            cols: 80,
            rows: 24,
            changed: vec![EncodedRow {
                index: 2,
                runs: vec![Run {
                    style,
                    text: "日e".into(),
                }],
                zerowidth: vec![(2, "\u{301}".into())],
            }],
            full: true,
            cursor: CursorView {
                row: 1,
                col: 2,
                visible: true,
                shape: CursorShape::Beam,
            },
            modes: Modes {
                app_cursor: true,
                app_keypad: true,
                bracketed_paste: true,
                alt_screen: true,
                mouse: MouseMode::Drag,
                sgr_mouse: true,
                focus_events: true,
            },
            display_offset: 12,
            history: 3400,
            epoch: 0,
            scrolled: 0,
            row_starts: (0..24)
                .map(|r| Pos::new(ScreenView::Alternate, 90 + r, 0))
                .collect(),
            oldest: Pos::new(ScreenView::Alternate, 7, 3),
        };
        let mut msgs = vec![
            ServerMsg::Welcome {
                proto: 1,
                server_version: "0.1.0".into(),
            },
            ServerMsg::Incompatible {
                server_proto: 2,
                server_version: "0.2.0".into(),
            },
            ServerMsg::Workspace(sample_workspace()),
            ServerMsg::TermUpdate(update.clone()),
            ServerMsg::SelectedText { text: "sel".into() },
            ServerMsg::ClosedSessions(vec![SessionView {
                id: SessionId(5),
                title: "vim".into(),
                cwd: Some("/tmp".into()),
                last_command: Some("cargo test".into()),
                profile: Some("Claude Code here".into()),
            }]),
            ServerMsg::ForegroundBusy {
                term: t(1),
                busy: true,
            },
            ServerMsg::Notice { text: "hi".into() },
            ServerMsg::WindowClosed,
            ServerMsg::OpenWindow {
                workspace: WorkspaceId(7),
            },
            ServerMsg::TabDropOffered { tab: TabId(4) },
            ServerMsg::Workspaces(vec![WorkspaceSummary {
                id: WorkspaceId(7),
                name: "jetty".into(),
                shown: true,
                repo: Some("/r/.git".into()),
                tabs: 2,
            }]),
            ServerMsg::RepoOffer {
                term: t(5),
                repo: "/r/.git".into(),
                repo_name: "r".into(),
            },
        ];
        msgs.extend(server_msgs_since_5(update));
        msgs.extend(server_msgs_since_7());
        msgs.push(ServerMsg::SizeReleased { term: t(3) });
        msgs.push(ServerMsg::HandedOff);
        msgs.extend(server_msgs_since_22());
        msgs
    }

    /// Server messages appended in `PROTO_VERSION` 22: the link under a position, every target kind.
    fn server_msgs_since_22() -> Vec<ServerMsg> {
        let range = PosRange::new(
            Pos::new(ScreenView::Primary, 4, 3),
            Pos::new(ScreenView::Primary, 5, 1),
        );
        let link = |target| ServerMsg::Link {
            term: t(1),
            request: 9,
            link: Some(LinkView::new(vec![range, range], target)),
        };
        vec![
            link(LinkTargetView::Url("https://a.example".into())),
            link(LinkTargetView::File {
                path: "/src/x.rs".into(),
                line: Some(3),
                col: None,
            }),
            link(LinkTargetView::RefusedScheme("ssh".into())),
            link(LinkTargetView::RefusedHost("elsewhere".into())),
            ServerMsg::Link {
                term: t(1),
                request: 10,
                link: None,
            },
        ]
    }

    /// Server messages carrying values appended since `PROTO_VERSION` 5:
    /// `CursorShape::Unset`.
    fn server_msgs_since_5(mut update: TermUpdate) -> Vec<ServerMsg> {
        update.cursor.shape = CursorShape::Unset;
        vec![ServerMsg::TermUpdate(update)]
    }

    /// Server messages appended since `PROTO_VERSION` 7: activity, consent
    /// and terminal notifications.
    fn server_msgs_since_7() -> Vec<ServerMsg> {
        let entry = |id, state| ActivityEntryView {
            id,
            command: "cargo test".into(),
            state,
            started_unix_ms: Some(1_700_000_000_000),
            duration_ms: None,
            output_bytes: 12,
            output_truncated: true,
        };
        vec![
            ServerMsg::Activity {
                term: t(2),
                reset: true,
                entries: vec![
                    entry(1, EntryStateView::Running),
                    entry(2, EntryStateView::Passed),
                    entry(3, EntryStateView::Failed { exit: Some(-1) }),
                    entry(4, EntryStateView::Failed { exit: None }),
                    entry(5, EntryStateView::Interrupted),
                ],
            },
            ServerMsg::ActivityOutput {
                term: t(2),
                entry: 3,
                text: "out".into(),
                truncated: true,
            },
            ServerMsg::ConsentRequest(ConsentView {
                adapter: "claude-code".into(),
                agent_name: "Claude Code".into(),
                path: "/home/u/.claude/settings.json".into(),
                addition: "{}".into(),
            }),
            ServerMsg::TerminalNotification(NotificationView {
                term: t(2),
                source: NotifySourceView::Osc777,
                title: None,
                body: "done".into(),
                urgency: Some(UrgencyView::Low),
                occasion: Some(OccasionView::Invisible),
            }),
            ServerMsg::Span {
                term: t(1),
                request: 2,
                range: Some(PosRange::new(
                    Pos::new(ScreenView::Primary, 4, 3),
                    Pos::new(ScreenView::Primary, 4, 7),
                )),
            },
            ServerMsg::SearchResult {
                term: t(1),
                request: 3,
                outcome: SearchOutcome::BadPattern("unclosed group".into()),
            },
            ServerMsg::SearchMatches {
                term: t(1),
                request: 4,
                matches: vec![PosRange::new(
                    Pos::new(ScreenView::Primary, 4, 3),
                    Pos::new(ScreenView::Primary, 4, 5),
                )],
            },
        ]
    }

    fn roundtrip<T>(values: Vec<T>)
    where
        T: Serialize + serde::de::DeserializeOwned + PartialEq + std::fmt::Debug,
    {
        let mut wire = Vec::new();
        for v in &values {
            write_msg(&mut wire, v).unwrap();
        }
        let mut r = FrameReader::new(wire.as_slice());
        for v in values {
            assert_eq!(r.read_msg::<T>().unwrap(), Some(v));
        }
        assert_eq!(r.read_msg::<T>().unwrap(), None);
    }

    #[test]
    fn roundtrip_every_message_variant() {
        // Extend these two lists when a variant is added.
        roundtrip(client_msgs());
        roundtrip(server_msgs());
        roundtrip(client_msgs_since_9());
        roundtrip(server_msgs_since_9());
    }

    #[test]
    fn hello_layout_is_unchanged() {
        let mut wire = Vec::new();
        write_msg(
            &mut wire,
            &ClientMsg::Hello {
                proto: 8,
                client_version: "jetty".into(),
            },
        )
        .unwrap();
        let mut r = FrameReader::new(wire.as_slice());
        assert_eq!(
            r.read_msg::<ClientMsg>().unwrap(),
            Some(ClientMsg::Hello {
                proto: 8,
                client_version: "jetty".into(),
            })
        );
    }

    #[test]
    fn attach_to_new_workspace_roundtrips_every_form() {
        let attach = |cwd_from, name: Option<&str>| ClientMsg::Attach {
            to: AttachTo::NewWorkspace {
                cwd_from,
                name: name.map(str::to_owned),
            },
            launch: None,
            env: Box::default(),
        };
        roundtrip(vec![
            attach(None, None),
            attach(Some(t(7)), None),
            attach(None, Some("release prep")),
            attach(Some(t(7)), Some("")),
        ]);
    }

    fn sample_core() -> jetty_core::Layout {
        use jetty_core::{Layout, SplitDir as CoreDir, TerminalId as CoreT};
        Layout::Split {
            dir: CoreDir::Down,
            ratio: 0.4,
            a: Box::new(Layout::Leaf(CoreT::from(1))),
            b: Box::new(Layout::Split {
                dir: CoreDir::Right,
                ratio: 0.5,
                a: Box::new(Layout::Leaf(CoreT::from(2))),
                b: Box::new(Layout::Leaf(CoreT::from(3))),
            }),
        }
    }

    #[test]
    fn layout_view_roundtrips_through_core_layout() {
        let core = sample_core();
        let view = LayoutView::from(&core);
        assert_eq!(view.nodes.len(), 5);
        assert_eq!(view.nodes[1], LayoutNode::Leaf(t(1)));
        assert_eq!(view.to_layout().unwrap(), core);
    }

    #[test]
    fn layout_view_clamps_and_rejects_bad_ratio() {
        let mut v = LayoutView {
            nodes: vec![
                LayoutNode::Split {
                    dir: SplitDir::Right,
                    ratio: 7.0,
                },
                LayoutNode::Leaf(t(1)),
                LayoutNode::Leaf(t(2)),
            ],
        };
        match v.to_layout().unwrap() {
            jetty_core::Layout::Split { ratio, .. } => assert!((ratio - 0.95).abs() < 1e-6),
            jetty_core::Layout::Leaf(_) => panic!("expected a split"),
        }
        v.nodes[0] = LayoutNode::Split {
            dir: SplitDir::Right,
            ratio: f32::NAN,
        };
        assert_eq!(v.to_layout(), Err(LayoutError::BadRatio));
    }

    #[test]
    fn layout_view_rejects_too_deep() {
        let deep = |splits: usize| {
            let mut v = LayoutView::default();
            for _ in 0..splits {
                v.nodes.push(LayoutNode::Split {
                    dir: SplitDir::Right,
                    ratio: 0.5,
                });
            }
            v.nodes.push(LayoutNode::Leaf(t(1)));
            for _ in 0..splits {
                v.nodes.push(LayoutNode::Leaf(t(1)));
            }
            v
        };
        assert!(deep(MAX_LAYOUT_DEPTH).to_layout().is_ok());
        assert_eq!(
            deep(MAX_LAYOUT_DEPTH + 1).to_layout(),
            Err(LayoutError::TooDeep)
        );
        assert_eq!(deep(1_000_000).to_layout(), Err(LayoutError::TooDeep));
    }

    #[test]
    fn layout_view_rejects_truncated_and_trailing() {
        let mut v = LayoutView::from(&sample_core());
        v.nodes.push(LayoutNode::Leaf(t(9)));
        assert_eq!(v.to_layout(), Err(LayoutError::Trailing));
        v.nodes.truncate(3);
        assert_eq!(v.to_layout(), Err(LayoutError::Truncated));
        v.nodes.clear();
        assert_eq!(v.to_layout(), Err(LayoutError::Empty));
    }

    #[test]
    fn ids_convert_both_ways() {
        let core = jetty_core::TerminalId::from(42);
        let wire = TerminalId::from(core);
        assert_eq!(wire, TerminalId(42));
        assert_eq!(jetty_core::TerminalId::from(wire), core);
        assert_eq!(
            jetty_core::SplitDir::from(SplitDir::from(jetty_core::SplitDir::Down)),
            jetty_core::SplitDir::Down
        );
    }
}
