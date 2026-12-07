//! Jetty wire protocol: versioned message types, length-prefixed postcard framing, the compact
//! row encoding used for screen updates, and the size caps applied to peer-supplied data.
//!
//! This crate is shared by the server and the client. It must not depend on I/O beyond
//! `std::io::{Read, Write}` framing, threads, GUI, or terminal emulation.
#![forbid(unsafe_code)]

pub mod caps;
pub mod framing;
pub mod messages;
pub mod row;

pub use caps::{
    CapError, MAX_AGENT_ID, MAX_ARG, MAX_ARGS, MAX_COMMAND, MAX_DIM, MAX_ENV, MAX_FRAME, MAX_INPUT,
    MAX_LAYOUT_NODES, MAX_PASTE, MAX_TITLE, MAX_WORKSPACES, MAX_ZEROWIDTH_PER_CELL,
    validate_client_msg, validate_server_msg,
};
pub use framing::{FrameReader, write_msg};
pub use messages::{
    AttachTo, BranchView, ClientMsg, ClientPrefs, ContextView, CursorShape, CursorView, LaunchCwd,
    LaunchPlace, LaunchSpec, LayoutError, LayoutNode, LayoutView, MAX_LAYOUT_DEPTH, Modes,
    MouseEvent, MouseKind, MouseMode, ScratchView, ServerMsg, SessionId, SessionView, SplitDir,
    TabId, TabView, TermUpdate, TerminalId, TerminalView, WindowId, WindowModeView, WorkspaceId,
    WorkspaceSummary, WorkspaceTarget, WorkspaceView,
};
pub use row::{Color, DecodedCell, EncodedRow, RowBuilder, Run, Style, decode_row, flags};

/// Protocol version exchanged in `Hello` / `Welcome`. Bumped on every wire
/// change (ADR "feedback-tuned push protocol", Wire evolution); the golden
/// bytes in `tests/golden.rs` catch an unbumped change.
///
/// - 1: Plan A's first protocol.
/// - 2: `ServerMsg::WindowClosed`, `ClientMsg::SetRatio`, and live-relative
///   `SelectText` lines.
/// - 3: Attach handshake, tab moves between windows, scratch terminal.
/// - 4: `TermUpdate::epoch` and `scrolled`, and `ClientMsg::SelectTextAbs`.
/// - 5: `ClientMsg::Launch`, `Attach.launch`, `ReopenClosed.rerun`,
///   `SessionView.last_command`.
/// - 6: `CursorShape::Unset`.
/// - 7: workspace list, switching, renaming and moves; per-terminal git context; client prefs; repo offers.
pub const PROTO_VERSION: u32 = 7;
