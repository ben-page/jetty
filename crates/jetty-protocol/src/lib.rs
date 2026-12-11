//! Jetty wire protocol: versioned message types, length-prefixed postcard framing, the compact
//! row encoding used for screen updates, and the size caps applied to peer-supplied data.
//!
//! This crate is shared by the server and the client. It must not depend on I/O beyond
//! `std::io::{Read, Write}` framing, threads, GUI, or terminal emulation.
#![forbid(unsafe_code)]

pub mod caps;
pub mod framing;
pub mod keys;
pub mod messages;
pub mod positions;
pub mod row;
pub mod search;
pub mod version;

pub use caps::{
    CapError, MAX_ACTIVATION_TOKEN, MAX_ACTIVITY_ENTRIES, MAX_ACTIVITY_OUTPUT, MAX_AGENT_ID,
    MAX_ARG, MAX_ARGS, MAX_COMMAND, MAX_CONSENT_TEXT, MAX_DESKTOP_HINT, MAX_DIM, MAX_ENV,
    MAX_FRAME, MAX_INPUT, MAX_KEY_TEXT, MAX_LAYOUT_NODES, MAX_LINK_BYTES, MAX_LINK_RANGES,
    MAX_NOTIFY_BODY, MAX_NOTIFY_TITLE, MAX_OVERVIEW_TERMINALS, MAX_PASTE, MAX_SEARCH_ERROR,
    MAX_SEARCH_PATTERN, MAX_STATUS_MSG, MAX_TITLE, MAX_VISIBLE_MATCHES, MAX_WORD_CHARS,
    MAX_WORKSPACES, MAX_ZEROWIDTH_PER_CELL, valid_activation_token, valid_client_env_value,
    validate_client_msg, validate_server_msg,
};
pub use framing::{FrameReader, write_msg};
pub use keys::{KeyCode, KeyEvent, KeyKind, KeyName};
pub use messages::{
    ActivityEntryView, AgentView, AttachTo, AttentionView, BranchView, ClientEnv, ClientMsg,
    ClientPrefs, ConsentChoice, ConsentView, ContextView, CursorShape, CursorView,
    DesktopServicesView, EntryStateView, HandoffRequest, LaunchCwd, LaunchPlace, LaunchSpec,
    LayoutError, LayoutNode, LayoutView, LinkTargetView, LinkView, MAX_LAYOUT_DEPTH, Modes,
    MouseEvent, MouseKind, MouseMode, NotificationView, NotifySourceView, OccasionView,
    OverviewRequest, OverviewTab, OverviewTerminal, OverviewView, OverviewWorkspace, ScratchView,
    ServerMsg, SessionId, SessionView, SplitDir, StatusView, TabId, TabView, TermUpdate,
    TerminalId, TerminalView, UrgencyView, WindowId, WindowModeView, WorkspaceId, WorkspaceSummary,
    WorkspaceTarget, WorkspaceView,
};
pub use positions::{Pos, PosRange, ScreenView, SpanKind};
pub use row::{Color, DecodedCell, EncodedRow, RowBuilder, Run, Style, decode_row, flags};
pub use search::{CaseMode, Direction, PatternKind, SearchOutcome, SearchQuery};
pub use version::{SUPPORTED_PROTOS, accepts, pick_proto};

/// Protocol version exchanged in `Hello` / `Welcome`. Bumped on every wire
/// change (ADR "feedback-tuned push protocol", Wire evolution); the golden
/// bytes in `tests/golden.rs` catch an unbumped change.
///
/// - 1: the first protocol.
/// - 2: `ServerMsg::WindowClosed`, `ClientMsg::SetRatio`, and live-relative
///   `SelectText` lines.
/// - 3: Attach handshake, tab moves between windows, scratch terminal.
/// - 4: `TermUpdate::epoch` and `scrolled`, and `ClientMsg::SelectTextAbs`.
/// - 5: `ClientMsg::Launch`, `Attach.launch`, `ReopenClosed.rerun`,
///   `SessionView.last_command`.
/// - 6: `CursorShape::Unset`.
/// - 7: workspace list, switching, renaming and moves; per-terminal git context; client prefs; repo offers.
/// - 8: terminal status and agents (`TabView.status`, `TerminalView.status`, `status_msg` and
///   `agent`), `Activity`/`ActivityOutput`, consent, `TerminalNotification`, `MarkSeen`,
///   `SessionView.profile` and `ReopenClosed.launch`.
/// - 9: the Overview (`ServerMsg::Overview`, `SubscribeOverview`, `Preview`, `SetAttention`), workspace-less
///   attaches (`AttachTo::Overview`, `AttachTo::Tray`), raising (`Reveal`, `Raise`, `ShowOverview`,
///   `OpenOverview`, `OverviewRequest`), `WindowFocused` and `DesktopServices`.
/// - 10: key events and text for the server's engine to encode (`Key`, `Text`, `FocusReport`),
///   `SelectRange`, `Span` and `Search` with `ServerMsg::Span` and `SearchResult`, and
///   `TermUpdate::row_starts` and `oldest`. `Paste` is now raw text. `SelectTextAbs`, `epoch` and
///   `scrolled` are retired.
/// - 11: `ServerMsg::NeedsYou`, the count of terminals that need the user.
/// - 12: `SearchVisible` with `ServerMsg::SearchMatches`, and `ScrollTo`.
/// - 13: `ScrollToOffset`, an absolute viewport offset.
/// - 14: `MarkAllSeen`; `Preview` may name the window's own terminal, and a subscribed window's panes
///   count as hidden except its preview (#128).
/// - 15: `PromotePane`.
/// - 16: `EndWorkspace`; servers negotiate (ADR-0029).
/// - 17: a preview may resize its terminal: `ReleasePreviewSize` and `ServerMsg::SizeReleased`;
///   `WindowModeView::Single`; a launch's handoff (`AttachTo::Handoff`, `ServerMsg::HandedOff`);
///   `RaiseWorkspace`.
/// - 18: `Attach.env` (`ClientEnv`): the launching client's session variables; the server starts the tray
///   helper with the latest window's `session_bus` (#304).
/// - 19: `TerminalView.profile`.
/// - 20: a restored terminal's held command (`TerminalView::held_command`) and `AnswerHeld` (ADR-0034).
/// - 21: `MoveTerminalToNewWindow`.
/// - 22: `LinkAt` with `ServerMsg::Link`, the link under a position.
/// - 23: `AttachTo::NewWorkspace::name`, a new workspace named by the user.
pub const PROTO_VERSION: u32 = 23;
