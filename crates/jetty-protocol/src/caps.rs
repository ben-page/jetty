//! Size caps for peer-supplied data and the validation that enforces them.

use crate::keys::{KeyCode, KeyEvent, KeyName};
use crate::messages::{
    AttachTo, BranchView, ClientEnv, ClientMsg, ContextView, LaunchCwd, LaunchSpec, LinkTargetView,
    LinkView, OverviewTerminal, ServerMsg, TermUpdate, TerminalView,
};
use crate::search::SearchOutcome;

/// Largest frame body accepted or written (64 MiB).
pub const MAX_FRAME: usize = 64 * 1024 * 1024;
/// Largest terminal dimension (columns or rows) a client may request.
pub const MAX_DIM: u16 = 1000;
/// Largest `Input` payload (1 MiB).
pub const MAX_INPUT: usize = 1024 * 1024;
/// Largest `Paste` text (10 MiB).
pub const MAX_PASTE: usize = 10 * 1024 * 1024;
/// Longest tab title, in characters.
pub const MAX_TITLE: usize = 256;
/// Most zero-width chars (combining marks) carried per cell; the server drops
/// the rest when it copies a row, and the renderer draws no more than this.
pub const MAX_ZEROWIDTH_PER_CELL: usize = 16;
/// Most nodes a tab's flat layout may carry.
pub const MAX_LAYOUT_NODES: usize = 2 * 1024;
/// Most arguments in a launch command.
pub const MAX_ARGS: usize = 256;
/// Longest launch argument, environment key or value, or path, in bytes.
pub const MAX_ARG: usize = 4096;
/// Most environment pairs in a launch.
pub const MAX_ENV: usize = 256;
/// Longest agent id, in bytes.
pub const MAX_AGENT_ID: usize = 64;
/// Most workspaces a `Workspaces` list may carry.
pub const MAX_WORKSPACES: usize = 1024;
/// Longest command text carried in a closed session, in bytes.
pub const MAX_COMMAND: usize = jetty_core::MAX_COMMAND_LEN;
/// Longest terminal status message, in bytes.
pub const MAX_STATUS_MSG: usize = 2048;
/// Most activity entries in one `Activity` message.
pub const MAX_ACTIVITY_ENTRIES: usize = 1000;
/// Longest activity output in one `ActivityOutput` message, in bytes (1 MiB).
pub const MAX_ACTIVITY_OUTPUT: usize = 1_048_576;
/// Longest consent path or addition, in bytes.
pub const MAX_CONSENT_TEXT: usize = 16_384;
/// Longest notification title, in characters; the server pins it equal to
/// `jetty_core::MAX_NOTIFY_TITLE`.
pub const MAX_NOTIFY_TITLE: usize = MAX_TITLE;
/// Longest notification body, in characters; the server pins it equal to
/// `jetty_core::MAX_NOTIFY_BODY`.
pub const MAX_NOTIFY_BODY: usize = 2048;
/// Longest desktop activation token, in bytes.
pub const MAX_ACTIVATION_TOKEN: usize = 256;
/// Most terminals (and, separately, tabs) in one `ServerMsg::Overview`.
pub const MAX_OVERVIEW_TERMINALS: usize = 4096;
/// Longest `DesktopServices` hint, in bytes.
pub const MAX_DESKTOP_HINT: usize = 2048;
/// Longest `KeyEvent::text`, in bytes.
pub const MAX_KEY_TEXT: usize = 64;
/// Longest `Span::word_chars`, in bytes.
pub const MAX_WORD_CHARS: usize = 256;
/// Longest `SearchQuery::pattern`, in bytes.
pub const MAX_SEARCH_PATTERN: usize = 4096;
/// Longest `SearchOutcome::BadPattern` message, in bytes.
pub const MAX_SEARCH_ERROR: usize = 1024;
/// Most matches in one `ServerMsg::SearchMatches`.
pub const MAX_VISIBLE_MATCHES: usize = 1024;
/// Longest string in a `ServerMsg::Link` target, in bytes: a longer URI is never linked (spec §2).
pub const MAX_LINK_BYTES: usize = 4096;
/// Most ranges in one `ServerMsg::Link`.
pub const MAX_LINK_RANGES: usize = 64;
/// Function keys the engine names, `F1` to `F35`.
const FUNCTION_KEYS: std::ops::RangeInclusive<u8> = 1..=35;
/// Longest `client_version` string, in bytes.
const MAX_VERSION: usize = 64;

/// A client message violated a cap.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum CapError {
    /// A size or length exceeded its limit.
    #[error("{field} is {actual}, over the limit of {limit}")]
    TooLarge {
        /// The offending field.
        field: &'static str,
        /// The maximum allowed.
        limit: usize,
        /// The value received.
        actual: usize,
    },
    /// A dimension was 0 or above [`MAX_DIM`].
    #[error("{field} is {actual}, must be within 1..={limit}")]
    BadDimension {
        /// The offending field.
        field: &'static str,
        /// The maximum allowed.
        limit: u16,
        /// The value received.
        actual: u16,
    },
    /// A string held a character its field cannot carry (NUL, or an empty or
    /// `=`-containing environment key).
    #[error("{field} holds a character it cannot carry")]
    BadText {
        /// The offending field.
        field: &'static str,
    },
    /// A list did not hold the number of entries it must.
    #[error("{field} holds {actual}, expected {expected}")]
    CountMismatch {
        /// The offending field.
        field: &'static str,
        /// The count it must hold.
        expected: usize,
        /// The count received.
        actual: usize,
    },
    /// A float was NaN or infinite, or not positive where required.
    #[error("{field} is not an acceptable number")]
    BadNumber {
        /// The offending field.
        field: &'static str,
    },
}

fn check_len(field: &'static str, actual: usize, limit: usize) -> Result<(), CapError> {
    if actual > limit {
        Err(CapError::TooLarge {
            field,
            limit,
            actual,
        })
    } else {
        Ok(())
    }
}

fn check_key(event: &KeyEvent) -> Result<(), CapError> {
    check_len("key text", event.text.len(), MAX_KEY_TEXT)?;
    match event.key {
        KeyCode::Named(KeyName::F(n)) if !FUNCTION_KEYS.contains(&n) => Err(CapError::BadNumber {
            field: "function key",
        }),
        _ => Ok(()),
    }
}

fn check_dim(field: &'static str, actual: u16) -> Result<(), CapError> {
    if (1..=MAX_DIM).contains(&actual) {
        Ok(())
    } else {
        Err(CapError::BadDimension {
            field,
            limit: MAX_DIM,
            actual,
        })
    }
}

/// A launch string: within `limit` bytes and free of NUL, which no OS accepts
/// in an argument, variable or path.
fn check_launch_str(field: &'static str, s: &str, limit: usize) -> Result<(), CapError> {
    check_len(field, s.len(), limit)?;
    if s.contains('\0') {
        return Err(CapError::BadText { field });
    }
    Ok(())
}

/// Why a [`ClientEnv`] value is refused: `None` when it is acceptable. The one rule, for [`check_client_env`] and
/// [`valid_client_env_value`].
fn client_env_fault(field: &'static str, value: &str) -> Option<CapError> {
    if value.len() > MAX_ARG {
        Some(CapError::TooLarge {
            field,
            limit: MAX_ARG,
            actual: value.len(),
        })
    } else if value.is_empty() || value.contains('\0') {
        Some(CapError::BadText { field })
    } else {
        None
    }
}

/// Whether `value` is acceptable as a session variable in [`ClientEnv`]: non-empty, at most [`MAX_ARG`] bytes and
/// free of NUL (a NUL would make the helper's spawn fail). Clients use it too before sending one.
#[must_use]
pub fn valid_client_env_value(value: &str) -> bool {
    client_env_fault("", value).is_none()
}

/// The launching client's session variables: each present value passes [`valid_client_env_value`].
fn check_client_env(env: &ClientEnv) -> Result<(), CapError> {
    for (field, value) in [
        ("display", &env.display),
        ("wayland_display", &env.wayland_display),
        ("ssh_auth_sock", &env.ssh_auth_sock),
        ("session_bus", &env.session_bus),
    ] {
        if let Some(fault) = value.as_deref().and_then(|v| client_env_fault(field, v)) {
            return Err(fault);
        }
    }
    Ok(())
}

/// The shared checks for `Launch.spec` and `Attach.launch`.
fn check_launch_spec(spec: &LaunchSpec) -> Result<(), CapError> {
    check_len("profile", spec.profile.chars().count(), MAX_TITLE)?;
    if spec.profile.contains('\0') {
        return Err(CapError::BadText { field: "profile" });
    }
    check_len("command args", spec.command.len(), MAX_ARGS)?;
    for arg in &spec.command {
        check_launch_str("command arg", arg, MAX_ARG)?;
    }
    if let LaunchCwd::Path(path) = &spec.cwd {
        check_launch_str("cwd path", path, MAX_ARG)?;
    }
    check_len("env pairs", spec.env.len(), MAX_ENV)?;
    for (key, value) in &spec.env {
        check_launch_str("env key", key, MAX_ARG)?;
        if key.is_empty() || key.contains('=') {
            return Err(CapError::BadText { field: "env key" });
        }
        check_launch_str("env value", value, MAX_ARG)?;
    }
    if let Some(agent) = &spec.agent {
        check_launch_str("agent", agent, MAX_AGENT_ID)?;
    }
    Ok(())
}

// The model cuts workspace names to `jetty_core::MAX_WORKSPACE_NAME`, so every name it holds passes `check_name`.
const _: () = assert!(jetty_core::MAX_WORKSPACE_NAME <= MAX_TITLE);

/// A display name: at most [`MAX_TITLE`] characters.
fn check_name(field: &'static str, s: &str) -> Result<(), CapError> {
    check_len(field, s.chars().count(), MAX_TITLE)
}

/// Where an attach or a switch goes: a new workspace's name is a workspace
/// name, a handoff's token a valid token.
fn check_attach_to(to: &AttachTo) -> Result<(), CapError> {
    match to {
        AttachTo::NewWorkspace {
            name: Some(name), ..
        } => check_name("workspace name", name),
        AttachTo::Handoff {
            activation_token, ..
        } => check_token(activation_token.as_ref()),
        _ => Ok(()),
    }
}

/// A repo id or worktree path: at most [`MAX_ARG`] bytes.
fn check_path(field: &'static str, s: &str) -> Result<(), CapError> {
    check_len(field, s.len(), MAX_ARG)
}

/// Whether `token` is a valid desktop activation token on the wire: at most [`MAX_ACTIVATION_TOKEN`] bytes of
/// printable, non-space ASCII (`0x21..=0x7e`). The one rule for every message that carries a token; clients use
/// it too before passing a token on.
pub fn valid_activation_token(token: &str) -> bool {
    token.len() <= MAX_ACTIVATION_TOKEN && token.bytes().all(|b| b.is_ascii_graphic())
}

/// An activation token: at most [`MAX_ACTIVATION_TOKEN`] bytes of printable, non-space ASCII.
fn check_token(token: Option<&String>) -> Result<(), CapError> {
    let Some(token) = token else { return Ok(()) };
    check_len("activation token", token.len(), MAX_ACTIVATION_TOKEN)?;
    if valid_activation_token(token) {
        Ok(())
    } else {
        Err(CapError::BadText {
            field: "activation token",
        })
    }
}

/// The per-terminal caps shared by the workspace and the Overview.
fn check_terminal_view(term: &TerminalView) -> Result<(), CapError> {
    if let Some(ctx) = &term.context {
        check_context(ctx)?;
    }
    if let Some(msg) = &term.status_msg {
        check_len("status message", msg.len(), MAX_STATUS_MSG)?;
    }
    if let Some(agent) = &term.agent {
        check_len("agent adapter", agent.adapter.len(), MAX_AGENT_ID)?;
    }
    if let Some(profile) = &term.profile {
        check_len("profile", profile.chars().count(), MAX_TITLE)?;
        if profile.contains('\0') {
            return Err(CapError::BadText { field: "profile" });
        }
    }
    if let Some(cmd) = &term.held_command {
        check_len("held command", cmd.len(), MAX_COMMAND)?;
    }
    Ok(())
}

fn check_overview_terminal(term: &OverviewTerminal) -> Result<(), CapError> {
    check_terminal_view(&term.view)?;
    check_name("terminal title", &term.title)?;
    if let Some(cwd) = &term.cwd {
        check_path("cwd", cwd)?;
    }
    Ok(())
}

fn check_context(ctx: &ContextView) -> Result<(), CapError> {
    check_path("repo", &ctx.repo)?;
    check_name("repo name", &ctx.repo_name)?;
    if let Some(worktree) = &ctx.worktree {
        check_path("worktree", worktree)?;
    }
    match &ctx.branch {
        BranchView::Named(b) | BranchView::Detached(b) => check_name("branch", b),
        BranchView::Unknown => Ok(()),
    }
}

/// The caps on an Overview: counts across the whole view, then each field.
fn check_overview(view: &crate::OverviewView) -> Result<(), CapError> {
    check_len("overview workspaces", view.workspaces.len(), MAX_WORKSPACES)?;
    let mut tabs = 0usize;
    let mut terminals = 0usize;
    for w in &view.workspaces {
        check_name("workspace name", &w.name)?;
        tabs = tabs.saturating_add(w.tabs.len());
        check_len("overview tabs", tabs, MAX_OVERVIEW_TERMINALS)?;
        for tab in &w.tabs {
            check_name("tab title", &tab.title)?;
            terminals = terminals.saturating_add(tab.terminals.len());
            check_len("overview terminals", terminals, MAX_OVERVIEW_TERMINALS)?;
            for term in &tab.terminals {
                check_overview_terminal(term)?;
            }
        }
        if let Some(scratch) = &w.scratch_terminal {
            terminals = terminals.saturating_add(1);
            check_len("overview terminals", terminals, MAX_OVERVIEW_TERMINALS)?;
            check_overview_terminal(scratch)?;
        }
    }
    Ok(())
}

/// Checks every peer-supplied size in `msg` against the caps.
///
/// # Errors
/// Returns the first [`CapError`] found.
pub fn validate_client_msg(msg: &ClientMsg) -> Result<(), CapError> {
    match msg {
        ClientMsg::Hello { client_version, .. } => {
            check_len("client_version", client_version.len(), MAX_VERSION)
        }
        ClientMsg::Pace { refresh_hz } => {
            if refresh_hz.is_finite() && *refresh_hz > 0.0 {
                Ok(())
            } else {
                Err(CapError::BadNumber {
                    field: "refresh_hz",
                })
            }
        }
        ClientMsg::FrameDone { draw_ms, .. } => {
            if draw_ms.is_finite() {
                Ok(())
            } else {
                Err(CapError::BadNumber { field: "draw_ms" })
            }
        }
        ClientMsg::Input { bytes, .. } => check_len("input", bytes.len(), MAX_INPUT),
        ClientMsg::Paste { text, .. } => check_len("paste", text.len(), MAX_PASTE),
        ClientMsg::Key { event, .. } => check_key(event),
        ClientMsg::Text { text, .. } => check_len("text", text.len(), MAX_INPUT),
        ClientMsg::Span { word_chars, .. } => {
            check_len("word chars", word_chars.len(), MAX_WORD_CHARS)
        }
        ClientMsg::Search { query, .. } | ClientMsg::SearchVisible { query, .. } => {
            check_len("search pattern", query.pattern.len(), MAX_SEARCH_PATTERN)
        }
        ClientMsg::Resize { cols, rows, .. } => {
            check_dim("cols", *cols)?;
            check_dim("rows", *rows)
        }
        ClientMsg::RenameTab {
            title: Some(title), ..
        } => check_len("title", title.chars().count(), MAX_TITLE),
        ClientMsg::SetRatio { ratio, .. } => {
            if ratio.is_finite() {
                Ok(())
            } else {
                Err(CapError::BadNumber { field: "ratio" })
            }
        }
        ClientMsg::Attach { to, launch, env } => {
            check_client_env(env)?;
            if let Some(spec) = launch {
                check_launch_spec(spec)?;
            }
            check_attach_to(to)
        }
        ClientMsg::SwitchWorkspace { to, launch } => {
            if let Some(spec) = launch {
                check_launch_spec(spec)?;
            }
            check_attach_to(to)
        }
        ClientMsg::Launch { spec, .. }
        | ClientMsg::ReopenClosed {
            launch: Some(spec), ..
        } => check_launch_spec(spec),
        ClientMsg::RenameWorkspace { name, .. } => check_name("workspace name", name),
        ClientMsg::Reveal {
            activation_token, ..
        }
        | ClientMsg::RaiseWorkspace {
            activation_token, ..
        }
        | ClientMsg::ShowOverview {
            activation_token, ..
        } => check_token(activation_token.as_ref()),
        ClientMsg::DesktopServices {
            hint: Some(hint), ..
        } => check_len("desktop hint", hint.len(), MAX_DESKTOP_HINT),
        ClientMsg::Consent { adapter, .. } => check_launch_str("adapter", adapter, MAX_AGENT_ID),
        _ => Ok(()),
    }
}

/// A screen update's dimensions and counts agree with each other.
fn check_update(u: &TermUpdate) -> Result<(), CapError> {
    check_dim("cols", u.cols)?;
    check_dim("rows", u.rows)?;
    check_len("changed rows", u.changed.len(), usize::from(u.rows))?;
    for row in &u.changed {
        if row.index >= u.rows {
            return Err(CapError::TooLarge {
                field: "row index",
                limit: usize::from(u.rows) - 1,
                actual: usize::from(row.index),
            });
        }
    }
    if u.row_starts.len() != usize::from(u.rows) {
        return Err(CapError::CountMismatch {
            field: "row starts",
            expected: usize::from(u.rows),
            actual: u.row_starts.len(),
        });
    }
    Ok(())
}

/// A link: at most [`MAX_LINK_RANGES`] ranges, and every string of its target at most [`MAX_LINK_BYTES`] bytes.
fn check_link(link: &LinkView) -> Result<(), CapError> {
    check_len("link ranges", link.ranges.len(), MAX_LINK_RANGES)?;
    let text = match &link.target {
        LinkTargetView::Url(s)
        | LinkTargetView::File { path: s, .. }
        | LinkTargetView::RefusedScheme(s)
        | LinkTargetView::RefusedHost(s) => s,
    };
    check_len("link target", text.len(), MAX_LINK_BYTES)
}

/// Checks the sizes in a server message before the client allocates or indexes by them.
///
/// # Errors
/// Returns the first [`CapError`] found.
pub fn validate_server_msg(msg: &ServerMsg) -> Result<(), CapError> {
    match msg {
        ServerMsg::TermUpdate(u) => check_update(u),
        ServerMsg::SearchResult {
            outcome: SearchOutcome::BadPattern(message),
            ..
        } => check_len("search error", message.len(), MAX_SEARCH_ERROR),
        ServerMsg::SearchMatches { matches, .. } => {
            check_len("search matches", matches.len(), MAX_VISIBLE_MATCHES)
        }
        ServerMsg::Link {
            link: Some(link), ..
        } => check_link(link),
        ServerMsg::Workspace(w) => {
            for tab in &w.tabs {
                check_len("layout nodes", tab.layout.nodes.len(), MAX_LAYOUT_NODES)?;
            }
            check_len("terminals", w.terminals.len(), MAX_LAYOUT_NODES)?;
            for term in &w.terminals {
                check_terminal_view(term)?;
            }
            if let Some(repo) = &w.repo {
                check_path("repo", repo)?;
            }
            check_name("workspace name", &w.name)
        }
        ServerMsg::Workspaces(list) => {
            check_len("workspaces", list.len(), MAX_WORKSPACES)?;
            for w in list {
                check_name("workspace name", &w.name)?;
                if let Some(repo) = &w.repo {
                    check_path("repo", repo)?;
                }
            }
            Ok(())
        }
        ServerMsg::RepoOffer {
            repo, repo_name, ..
        } => {
            check_path("repo", repo)?;
            check_name("repo name", repo_name)
        }
        ServerMsg::Activity { entries, .. } => {
            check_len("activity entries", entries.len(), MAX_ACTIVITY_ENTRIES)?;
            for e in entries {
                check_len("command", e.command.len(), MAX_COMMAND)?;
            }
            Ok(())
        }
        ServerMsg::ActivityOutput { text, .. } => {
            check_len("activity output", text.len(), MAX_ACTIVITY_OUTPUT)
        }
        ServerMsg::ConsentRequest(c) => {
            check_len("consent adapter", c.adapter.len(), MAX_AGENT_ID)?;
            check_len("consent path", c.path.len(), MAX_CONSENT_TEXT)?;
            check_len("consent addition", c.addition.len(), MAX_CONSENT_TEXT)
        }
        ServerMsg::TerminalNotification(n) => {
            if let Some(title) = &n.title {
                check_len(
                    "notification title",
                    title.chars().count(),
                    MAX_NOTIFY_TITLE,
                )?;
            }
            check_len("notification body", n.body.chars().count(), MAX_NOTIFY_BODY)
        }
        ServerMsg::Overview(view) => check_overview(view),
        ServerMsg::Raise { activation_token } => check_token(activation_token.as_ref()),
        ServerMsg::ClosedSessions(sessions) => {
            for s in sessions {
                if let Some(cmd) = &s.last_command {
                    check_len("last command", cmd.len(), MAX_COMMAND)?;
                }
                if let Some(profile) = &s.profile {
                    check_len("profile", profile.chars().count(), MAX_TITLE)?;
                }
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn term() -> crate::TerminalId {
        crate::TerminalId(1)
    }

    #[test]
    fn validate_accepts_new_messages() {
        use crate::{AttachTo, TabId, WorkspaceId};
        for msg in [
            ClientMsg::Attach {
                to: AttachTo::Default,
                launch: None,
                env: Box::default(),
            },
            ClientMsg::Attach {
                to: AttachTo::Workspace(WorkspaceId(3)),
                launch: None,
                env: Box::default(),
            },
            ClientMsg::Attach {
                to: AttachTo::NewWorkspace {
                    cwd_from: Some(crate::TerminalId(3)),
                    name: Some("w".repeat(256)),
                },
                launch: None,
                env: Box::default(),
            },
            ClientMsg::MoveTabToNewWindow { tab: TabId(1) },
            ClientMsg::DropTabOutside { tab: TabId(1) },
            ClientMsg::ClaimDroppedTab {
                tab: TabId(1),
                index: Some(u32::MAX),
            },
            ClientMsg::ClaimDroppedTab {
                tab: TabId(1),
                index: None,
            },
            ClientMsg::ToggleScratch,
            ClientMsg::PromoteScratch,
            ClientMsg::PromotePane {
                term: crate::TerminalId(3),
            },
        ] {
            assert!(validate_client_msg(&msg).is_ok(), "{msg:?}");
        }
    }

    fn workspace_with_repo(n: usize) -> ServerMsg {
        use crate::{ContextView, TerminalView, WorkspaceView};
        ServerMsg::Workspace(WorkspaceView {
            terminals: vec![TerminalView {
                context: Some(ContextView {
                    repo: "r".repeat(n),
                    ..ContextView::default()
                }),
                ..TerminalView::default()
            }],
            ..WorkspaceView::default()
        })
    }

    #[test]
    fn workspace_caps_enforced() {
        use crate::{AttachTo, TerminalView, WorkspaceId, WorkspaceSummary, WorkspaceView};
        let rename = |n: usize| ClientMsg::RenameWorkspace {
            workspace: WorkspaceId(1),
            name: "\u{e9}".repeat(n),
        };
        assert!(validate_client_msg(&rename(256)).is_ok());
        assert!(validate_client_msg(&rename(257)).is_err());
        // A new workspace's name, by attach or by switch, has the same cap.
        let new = |n: usize| AttachTo::NewWorkspace {
            cwd_from: None,
            name: Some("\u{e9}".repeat(n)),
        };
        let attach = |n: usize| ClientMsg::Attach {
            to: new(n),
            launch: None,
            env: Box::default(),
        };
        let switch = |n: usize| ClientMsg::SwitchWorkspace {
            to: new(n),
            launch: None,
        };
        assert!(validate_client_msg(&attach(256)).is_ok());
        assert!(validate_client_msg(&attach(257)).is_err());
        assert!(validate_client_msg(&switch(256)).is_ok());
        assert!(validate_client_msg(&switch(257)).is_err());
        let list = |n: usize| ServerMsg::Workspaces(vec![WorkspaceSummary::default(); n]);
        assert!(validate_server_msg(&list(MAX_WORKSPACES)).is_ok());
        assert!(validate_server_msg(&list(MAX_WORKSPACES + 1)).is_err());
        let long_name = WorkspaceSummary {
            name: "x".repeat(257),
            ..WorkspaceSummary::default()
        };
        assert!(validate_server_msg(&ServerMsg::Workspaces(vec![long_name])).is_err());
        assert!(validate_server_msg(&workspace_with_repo(4096)).is_ok());
        assert!(validate_server_msg(&workspace_with_repo(4097)).is_err());
        let many = ServerMsg::Workspace(WorkspaceView {
            terminals: vec![TerminalView::default(); MAX_LAYOUT_NODES + 1],
            ..WorkspaceView::default()
        });
        assert!(validate_server_msg(&many).is_err());
        let offer = ServerMsg::RepoOffer {
            term: crate::TerminalId(1),
            repo: "r".repeat(4097),
            repo_name: "r".into(),
        };
        assert!(validate_server_msg(&offer).is_err());
    }

    /// Asserts `build(limit)` passes and `build(limit + 1)` is rejected.
    #[track_caller]
    fn at_and_over(limit: usize, build: impl Fn(usize) -> ServerMsg) {
        assert!(validate_server_msg(&build(limit)).is_ok(), "at {limit}");
        assert!(
            validate_server_msg(&build(limit + 1)).is_err(),
            "over {limit}"
        );
    }

    #[test]
    fn every_workspace_field_cap_is_enforced() {
        use crate::{
            BranchView, ContextView, TerminalView, WorkspaceId, WorkspaceSummary, WorkspaceView,
        };
        let in_ctx = |ctx: ContextView| {
            ServerMsg::Workspace(WorkspaceView {
                terminals: vec![TerminalView {
                    context: Some(ctx),
                    ..TerminalView::default()
                }],
                ..WorkspaceView::default()
            })
        };
        at_and_over(MAX_ARG, |n| {
            in_ctx(ContextView {
                worktree: Some("w".repeat(n)),
                ..ContextView::default()
            })
        });
        at_and_over(MAX_TITLE, |n| {
            in_ctx(ContextView {
                repo_name: "n".repeat(n),
                ..ContextView::default()
            })
        });
        at_and_over(MAX_TITLE, |n| {
            in_ctx(ContextView {
                branch: BranchView::Named("\u{e9}".repeat(n)),
                ..ContextView::default()
            })
        });
        at_and_over(MAX_TITLE, |n| {
            in_ctx(ContextView {
                branch: BranchView::Detached("d".repeat(n)),
                ..ContextView::default()
            })
        });
        at_and_over(MAX_ARG, |n| {
            ServerMsg::Workspace(WorkspaceView {
                repo: Some("r".repeat(n)),
                ..WorkspaceView::default()
            })
        });
        at_and_over(MAX_TITLE, |n| {
            ServerMsg::Workspace(WorkspaceView {
                name: "n".repeat(n),
                ..WorkspaceView::default()
            })
        });
        at_and_over(MAX_ARG, |n| {
            ServerMsg::Workspaces(vec![WorkspaceSummary {
                id: WorkspaceId(1),
                repo: Some("r".repeat(n)),
                ..WorkspaceSummary::default()
            }])
        });
        at_and_over(MAX_TITLE, |n| ServerMsg::RepoOffer {
            term: crate::TerminalId(1),
            repo: "r".into(),
            repo_name: "n".repeat(n),
        });
    }

    #[test]
    fn switch_workspace_launch_is_validated() {
        use crate::AttachTo;
        let spec = LaunchSpec {
            profile: "p".repeat(257),
            ..LaunchSpec::default()
        };
        let msg = ClientMsg::SwitchWorkspace {
            to: AttachTo::Default,
            launch: Some(spec),
        };
        assert!(validate_client_msg(&msg).is_err());
    }

    #[test]
    fn validate_rejects_oversized() {
        let resize = ClientMsg::Resize {
            term: term(),
            cols: 2000,
            rows: 10,
        };
        assert!(validate_client_msg(&resize).is_err());
        let input = ClientMsg::Input {
            term: term(),
            bytes: vec![0; 2 * 1024 * 1024],
        };
        assert!(validate_client_msg(&input).is_err());
        let paste = ClientMsg::Paste {
            term: term(),
            text: "x".repeat(11 * 1024 * 1024),
        };
        assert!(validate_client_msg(&paste).is_err());
    }

    fn key_msg(event: crate::KeyEvent) -> ClientMsg {
        ClientMsg::Key {
            term: term(),
            event,
        }
    }

    fn key_with_text(len: usize) -> ClientMsg {
        let mut event = crate::KeyEvent::new(crate::KeyCode::Char('a'), crate::KeyKind::Press);
        event.text = "x".repeat(len);
        key_msg(event)
    }

    #[test]
    fn key_text_over_the_cap_is_refused() {
        assert!(validate_client_msg(&key_with_text(MAX_KEY_TEXT)).is_ok());
        assert_eq!(
            validate_client_msg(&key_with_text(MAX_KEY_TEXT + 1)),
            Err(CapError::TooLarge {
                field: "key text",
                limit: MAX_KEY_TEXT,
                actual: MAX_KEY_TEXT + 1
            })
        );
    }

    #[test]
    fn f_key_out_of_range_is_refused() {
        let f = |n| {
            key_msg(crate::KeyEvent::new(
                crate::KeyCode::Named(crate::KeyName::F(n)),
                crate::KeyKind::Press,
            ))
        };
        assert!(validate_client_msg(&f(1)).is_ok());
        assert!(validate_client_msg(&f(35)).is_ok());
        assert!(validate_client_msg(&f(0)).is_err());
        assert!(validate_client_msg(&f(36)).is_err());
    }

    #[test]
    fn text_over_max_input_is_refused() {
        let text = |len| ClientMsg::Text {
            term: term(),
            text: "x".repeat(len),
        };
        assert!(validate_client_msg(&text(MAX_INPUT)).is_ok());
        assert!(validate_client_msg(&text(MAX_INPUT + 1)).is_err());
    }

    #[test]
    fn word_chars_over_the_cap_is_refused() {
        let span = |len| ClientMsg::Span {
            term: term(),
            request: 1,
            at: crate::Pos::default(),
            kind: crate::SpanKind::Word,
            word_chars: "x".repeat(len),
        };
        assert!(validate_client_msg(&span(MAX_WORD_CHARS)).is_ok());
        assert!(validate_client_msg(&span(MAX_WORD_CHARS + 1)).is_err());
    }

    #[test]
    fn search_pattern_over_the_cap_is_refused() {
        let search = |len| ClientMsg::Search {
            term: term(),
            request: 1,
            query: crate::SearchQuery::new("x".repeat(len), crate::Pos::default()),
        };
        assert!(validate_client_msg(&search(MAX_SEARCH_PATTERN)).is_ok());
        assert!(validate_client_msg(&search(MAX_SEARCH_PATTERN + 1)).is_err());
    }

    #[test]
    fn validate_rejects_long_visible_search_pattern() {
        let search = |len| ClientMsg::SearchVisible {
            term: term(),
            request: 1,
            query: crate::SearchQuery::new("x".repeat(len), crate::Pos::default()),
            within: crate::PosRange::default(),
        };
        assert!(validate_client_msg(&search(MAX_SEARCH_PATTERN)).is_ok());
        assert!(validate_client_msg(&search(MAX_SEARCH_PATTERN + 1)).is_err());
    }

    #[test]
    fn visible_matches_over_the_cap_are_refused() {
        let matches = |n| ServerMsg::SearchMatches {
            term: term(),
            request: 1,
            matches: vec![crate::PosRange::default(); n],
        };
        assert!(validate_server_msg(&matches(MAX_VISIBLE_MATCHES)).is_ok());
        assert!(validate_server_msg(&matches(MAX_VISIBLE_MATCHES + 1)).is_err());
    }

    fn link(ranges: usize, target: crate::LinkTargetView) -> ServerMsg {
        ServerMsg::Link {
            term: term(),
            request: 1,
            link: Some(crate::LinkView::new(
                vec![crate::PosRange::default(); ranges],
                target,
            )),
        }
    }

    #[test]
    fn link_ranges_over_the_cap_are_refused() {
        let url = || crate::LinkTargetView::Url("https://a.example".into());
        assert!(validate_server_msg(&link(MAX_LINK_RANGES, url())).is_ok());
        assert!(validate_server_msg(&link(MAX_LINK_RANGES + 1, url())).is_err());
    }

    #[test]
    fn link_strings_over_the_cap_are_refused() {
        use crate::LinkTargetView as T;
        let targets = |len: usize| {
            let s = "x".repeat(len);
            [
                T::Url(s.clone()),
                T::File {
                    path: s.clone(),
                    line: Some(1),
                    col: None,
                },
                T::RefusedScheme(s.clone()),
                T::RefusedHost(s),
            ]
        };
        for target in targets(MAX_LINK_BYTES) {
            assert!(validate_server_msg(&link(1, target)).is_ok());
        }
        for target in targets(MAX_LINK_BYTES + 1) {
            assert!(
                validate_server_msg(&link(1, target.clone())).is_err(),
                "{target:?}"
            );
        }
    }

    #[test]
    fn bad_pattern_message_over_the_cap_is_refused() {
        let result = |len| ServerMsg::SearchResult {
            term: term(),
            request: 1,
            outcome: crate::SearchOutcome::BadPattern("x".repeat(len)),
        };
        assert!(validate_server_msg(&result(MAX_SEARCH_ERROR)).is_ok());
        assert!(validate_server_msg(&result(MAX_SEARCH_ERROR + 1)).is_err());
    }

    #[test]
    fn row_starts_must_match_rows() {
        let update = |starts: usize| {
            ServerMsg::TermUpdate(crate::TermUpdate {
                cols: 80,
                rows: 3,
                row_starts: vec![crate::Pos::default(); starts],
                ..crate::TermUpdate::default()
            })
        };
        assert!(validate_server_msg(&update(3)).is_ok());
        assert_eq!(
            validate_server_msg(&update(2)),
            Err(CapError::CountMismatch {
                field: "row starts",
                expected: 3,
                actual: 2
            })
        );
        assert!(validate_server_msg(&update(4)).is_err());
    }

    #[test]
    fn validate_server_rejects_bad_update() {
        use crate::{EncodedRow, TermUpdate};
        let mut u = TermUpdate {
            cols: 80,
            rows: 24,
            row_starts: vec![crate::Pos::default(); 24],
            ..TermUpdate::default()
        };
        assert!(validate_server_msg(&ServerMsg::TermUpdate(u.clone())).is_ok());
        let row = EncodedRow {
            index: 24,
            ..EncodedRow::default()
        };
        u.changed.push(row);
        assert!(validate_server_msg(&ServerMsg::TermUpdate(u.clone())).is_err());
        u.changed.clear();
        u.rows = 0;
        u.row_starts.clear();
        assert!(validate_server_msg(&ServerMsg::TermUpdate(u.clone())).is_err());
        u.rows = 2000;
        assert!(validate_server_msg(&ServerMsg::TermUpdate(u.clone())).is_err());
        u.rows = 1;
        u.changed = vec![EncodedRow::default(), EncodedRow::default()];
        assert!(validate_server_msg(&ServerMsg::TermUpdate(u)).is_err());

        let mut tab = crate::TabView::default();
        tab.layout.nodes =
            vec![crate::LayoutNode::Leaf(crate::TerminalId(1)); MAX_LAYOUT_NODES + 1];
        let mut ws = crate::WorkspaceView::default();
        ws.tabs.push(tab);
        assert!(validate_server_msg(&ServerMsg::Workspace(ws)).is_err());
    }

    #[test]
    fn validate_accepts_limits_and_rejects_the_rest() {
        let ok = |cols, rows| {
            validate_client_msg(&ClientMsg::Resize {
                term: term(),
                cols,
                rows,
            })
        };
        assert!(ok(1, 1).is_ok());
        assert!(ok(MAX_DIM, MAX_DIM).is_ok());
        assert!(ok(0, 10).is_err());
        assert!(ok(10, 0).is_err());
        assert!(ok(MAX_DIM + 1, 10).is_err());

        let title = |n| {
            validate_client_msg(&ClientMsg::RenameTab {
                tab: crate::TabId(1),
                title: Some("é".repeat(n)),
            })
        };
        assert!(title(MAX_TITLE).is_ok());
        assert!(title(MAX_TITLE + 1).is_err());

        let hello = |n| {
            validate_client_msg(&ClientMsg::Hello {
                proto: 1,
                client_version: "v".repeat(n),
            })
        };
        assert!(hello(64).is_ok());
        assert!(hello(65).is_err());

        assert!(validate_client_msg(&ClientMsg::Pace { refresh_hz: 0.0 }).is_err());
        assert!(
            validate_client_msg(&ClientMsg::Pace {
                refresh_hz: f32::NAN
            })
            .is_err()
        );
        assert!(validate_client_msg(&ClientMsg::Pace { refresh_hz: 60.0 }).is_ok());
        let done = |draw_ms| validate_client_msg(&ClientMsg::FrameDone { seq: 1, draw_ms });
        assert!(done(f32::INFINITY).is_err());
        assert!(done(2.5).is_ok());

        let ratio = |ratio| {
            validate_client_msg(&ClientMsg::SetRatio {
                tab: crate::TabId(1),
                a: term(),
                b: crate::TerminalId(2),
                ratio,
            })
        };
        assert!(ratio(0.3).is_ok());
        assert!(ratio(7.0).is_ok(), "out of range is clamped, not rejected");
        assert!(ratio(f32::NAN).is_err());
        assert!(ratio(f32::INFINITY).is_err());
    }

    fn spec_at_limits() -> crate::LaunchSpec {
        crate::LaunchSpec {
            profile: "p".repeat(MAX_TITLE),
            command: vec!["a".repeat(MAX_ARG); MAX_ARGS],
            cwd: crate::LaunchCwd::Path("/".repeat(MAX_ARG)),
            env: vec![("K".repeat(MAX_ARG), "v".repeat(MAX_ARG)); MAX_ENV],
            shell_integration: true,
            agent: Some("a".repeat(MAX_AGENT_ID)),
        }
    }

    fn launch(spec: crate::LaunchSpec) -> ClientMsg {
        ClientMsg::Launch {
            spec,
            place: crate::LaunchPlace::NewTab,
        }
    }

    fn attach(spec: crate::LaunchSpec) -> ClientMsg {
        ClientMsg::Attach {
            to: crate::AttachTo::Default,
            launch: Some(spec),
            env: Box::default(),
        }
    }

    type Hurt = Box<dyn Fn(&mut crate::LaunchSpec)>;

    #[test]
    fn launch_caps_reject_hostile_specs() {
        let hostile: Vec<(&str, Hurt)> = vec![
            (
                "257 args",
                Box::new(|s| s.command = vec!["a".into(); MAX_ARGS + 1]),
            ),
            (
                "long arg",
                Box::new(|s| s.command = vec!["a".repeat(MAX_ARG + 1)]),
            ),
            ("NUL arg", Box::new(|s| s.command = vec!["a\0b".into()])),
            (
                "env key with =",
                Box::new(|s| s.env = vec![("A=B".into(), "v".into())]),
            ),
            (
                "empty env key",
                Box::new(|s| s.env = vec![(String::new(), "v".into())]),
            ),
            (
                "257 env pairs",
                Box::new(|s| s.env = vec![("A".into(), "b".into()); MAX_ENV + 1]),
            ),
            (
                "long env key",
                Box::new(|s| s.env = vec![("K".repeat(MAX_ARG + 1), "v".into())]),
            ),
            (
                "long env value",
                Box::new(|s| s.env = vec![("K".into(), "v".repeat(MAX_ARG + 1))]),
            ),
            (
                "NUL env value",
                Box::new(|s| s.env = vec![("K".into(), "v\0".into())]),
            ),
            (
                "NUL env key",
                Box::new(|s| s.env = vec![("K\0".into(), "v".into())]),
            ),
            (
                "long profile",
                Box::new(|s| s.profile = "p".repeat(MAX_TITLE + 1)),
            ),
            ("NUL profile", Box::new(|s| s.profile = "p\0".into())),
            (
                "long agent",
                Box::new(|s| s.agent = Some("a".repeat(MAX_AGENT_ID + 1))),
            ),
            ("NUL agent", Box::new(|s| s.agent = Some("a\0".into()))),
            (
                "NUL path",
                Box::new(|s| s.cwd = crate::LaunchCwd::Path("/a\0".into())),
            ),
            (
                "long path",
                Box::new(|s| s.cwd = crate::LaunchCwd::Path("/".repeat(MAX_ARG + 1))),
            ),
        ];
        for (name, hurt) in &hostile {
            let mut spec = crate::LaunchSpec::default();
            hurt(&mut spec);
            assert!(
                validate_client_msg(&launch(spec.clone())).is_err(),
                "Launch: {name}"
            );
            assert!(
                validate_client_msg(&attach(spec)).is_err(),
                "Attach: {name}"
            );
        }
        let ok = spec_at_limits();
        assert!(validate_client_msg(&launch(ok.clone())).is_ok());
        assert!(validate_client_msg(&attach(ok)).is_ok());
    }

    #[test]
    fn closed_session_command_is_capped() {
        let closed = |n| {
            let v = crate::SessionView {
                last_command: Some("c".repeat(n)),
                ..crate::SessionView::default()
            };
            validate_server_msg(&ServerMsg::ClosedSessions(vec![v]))
        };
        assert!(closed(MAX_COMMAND).is_ok());
        assert!(closed(MAX_COMMAND + 1).is_err());
    }

    #[test]
    fn held_command_is_capped() {
        use crate::{TerminalView, WorkspaceView};
        let held = |n| {
            validate_server_msg(&ServerMsg::Workspace(WorkspaceView {
                terminals: vec![TerminalView {
                    held_command: Some("c".repeat(n)),
                    ..TerminalView::default()
                }],
                ..WorkspaceView::default()
            }))
        };
        assert!(held(MAX_COMMAND).is_ok());
        assert!(held(MAX_COMMAND + 1).is_err());
    }

    fn entry(command: String) -> crate::ActivityEntryView {
        crate::ActivityEntryView {
            command,
            ..Default::default()
        }
    }

    fn activity(entries: Vec<crate::ActivityEntryView>) -> ServerMsg {
        ServerMsg::Activity {
            term: term(),
            reset: false,
            entries,
        }
    }

    #[test]
    fn activity_caps_enforced() {
        let n = |n| validate_server_msg(&activity(vec![entry("c".into()); n]));
        assert!(n(MAX_ACTIVITY_ENTRIES).is_ok());
        assert!(n(MAX_ACTIVITY_ENTRIES + 1).is_err());
        let cmd = |n| validate_server_msg(&activity(vec![entry("c".repeat(n))]));
        assert!(cmd(MAX_COMMAND).is_ok());
        assert!(cmd(MAX_COMMAND + 1).is_err());
        assert_eq!(MAX_COMMAND + 1, 16_385);
        let out = |n| {
            validate_server_msg(&ServerMsg::ActivityOutput {
                term: term(),
                entry: 1,
                text: "o".repeat(n),
                truncated: false,
            })
        };
        assert!(out(MAX_ACTIVITY_OUTPUT).is_ok());
        assert!(out(MAX_ACTIVITY_OUTPUT + 1).is_err());
    }

    #[test]
    fn terminal_status_caps_enforced() {
        let view = |msg: String, adapter: String| {
            let t = crate::TerminalView {
                status_msg: Some(msg),
                agent: Some(crate::AgentView {
                    adapter,
                    ..Default::default()
                }),
                ..Default::default()
            };
            let mut ws = crate::WorkspaceView::default();
            ws.terminals.push(t);
            validate_server_msg(&ServerMsg::Workspace(ws))
        };
        assert!(view("m".repeat(MAX_STATUS_MSG), "a".repeat(MAX_AGENT_ID)).is_ok());
        assert!(view("m".repeat(MAX_STATUS_MSG + 1), "a".into()).is_err());
        assert!(view("m".into(), "a".repeat(MAX_AGENT_ID + 1)).is_err());
    }

    #[test]
    fn terminal_profile_is_capped() {
        let view = |profile: String| {
            let t = crate::TerminalView {
                profile: Some(profile),
                ..Default::default()
            };
            let mut ws = crate::WorkspaceView::default();
            ws.terminals.push(t);
            validate_server_msg(&ServerMsg::Workspace(ws))
        };
        assert!(view("p".repeat(MAX_TITLE)).is_ok());
        assert!(view("p".repeat(MAX_TITLE + 1)).is_err());
        assert!(view("p\0".into()).is_err());
    }

    #[test]
    fn consent_caps_enforced() {
        let view = |n: usize, adapter: usize| {
            let c = crate::ConsentView {
                adapter: "a".repeat(adapter),
                addition: "x".repeat(n),
                ..Default::default()
            };
            validate_server_msg(&ServerMsg::ConsentRequest(c))
        };
        assert!(view(MAX_CONSENT_TEXT, MAX_AGENT_ID).is_ok());
        assert!(view(MAX_CONSENT_TEXT + 1, 1).is_err());
        assert!(view(1, MAX_AGENT_ID + 1).is_err());
        let c = crate::ConsentView {
            path: "p".repeat(MAX_CONSENT_TEXT + 1),
            ..Default::default()
        };
        assert!(validate_server_msg(&ServerMsg::ConsentRequest(c)).is_err());
    }

    #[test]
    fn notification_caps_enforced() {
        let note = |title: usize, body: usize| {
            let n = crate::NotificationView {
                title: Some("é".repeat(title)),
                body: "é".repeat(body),
                ..Default::default()
            };
            validate_server_msg(&ServerMsg::TerminalNotification(n))
        };
        assert!(note(MAX_NOTIFY_TITLE, MAX_NOTIFY_BODY).is_ok());
        assert!(note(MAX_NOTIFY_TITLE + 1, 0).is_err());
        assert!(note(0, MAX_NOTIFY_BODY + 1).is_err());
    }

    #[test]
    fn adapter_id_cap_enforced_on_client_consent() {
        let consent = |n| {
            validate_client_msg(&ClientMsg::Consent {
                adapter: "a".repeat(n),
                choice: crate::ConsentChoice::Add,
            })
        };
        assert!(consent(MAX_AGENT_ID).is_ok());
        assert!(consent(MAX_AGENT_ID + 1).is_err());
    }

    #[test]
    fn reopen_launch_is_validated_like_launch() {
        let reopen = |launch| {
            validate_client_msg(&ClientMsg::ReopenClosed {
                session: crate::SessionId(1),
                rerun: false,
                launch,
            })
        };
        assert!(reopen(None).is_ok());
        assert!(reopen(Some(spec_at_limits())).is_ok());
        let bad = crate::LaunchSpec {
            command: vec!["a\0b".into()],
            ..Default::default()
        };
        assert!(reopen(Some(bad)).is_err());
        let long = crate::LaunchSpec {
            profile: "p".repeat(MAX_TITLE + 1),
            ..Default::default()
        };
        assert!(reopen(Some(long)).is_err());
    }

    #[test]
    fn session_profile_is_capped() {
        let closed = |n| {
            let v = crate::SessionView {
                profile: Some("p".repeat(n)),
                ..Default::default()
            };
            validate_server_msg(&ServerMsg::ClosedSessions(vec![v]))
        };
        assert!(closed(MAX_TITLE).is_ok());
        assert!(closed(MAX_TITLE + 1).is_err());
    }

    fn token_msgs(token: String) -> [ClientMsg; 4] {
        [
            ClientMsg::Attach {
                to: crate::AttachTo::Handoff {
                    request: crate::HandoffRequest::Raise,
                    activation_token: Some(token.clone()),
                },
                launch: None,
                env: Box::default(),
            },
            ClientMsg::Reveal {
                term: term(),
                activation_token: Some(token.clone()),
            },
            ClientMsg::RaiseWorkspace {
                workspace: crate::WorkspaceId(7),
                activation_token: Some(token.clone()),
            },
            ClientMsg::ShowOverview {
                activation_token: Some(token),
                request: crate::OverviewRequest::Show,
            },
        ]
    }

    /// An `Attach` whose `env` holds `value` in each of its four variables, one at a time, with the
    /// variable's name.
    fn env_attaches(value: &str) -> Vec<(&'static str, ClientMsg)> {
        let with = |set: fn(&mut ClientEnv, String)| {
            let mut env = ClientEnv::default();
            set(&mut env, value.to_owned());
            ClientMsg::Attach {
                to: crate::AttachTo::Default,
                launch: None,
                env: Box::new(env),
            }
        };
        vec![
            ("display", with(|e, v| e.display = Some(v))),
            ("wayland_display", with(|e, v| e.wayland_display = Some(v))),
            ("ssh_auth_sock", with(|e, v| e.ssh_auth_sock = Some(v))),
            ("session_bus", with(|e, v| e.session_bus = Some(v))),
        ]
    }

    #[test]
    fn client_env_accepts_none_and_values_up_to_the_cap() {
        let none = ClientMsg::Attach {
            to: crate::AttachTo::Default,
            launch: None,
            env: Box::default(),
        };
        assert!(validate_client_msg(&none).is_ok());
        for (field, msg) in env_attaches(&"a".repeat(MAX_ARG)) {
            assert!(validate_client_msg(&msg).is_ok(), "{field}");
        }
    }

    #[test]
    fn client_env_values_over_the_cap_are_refused() {
        for (field, msg) in env_attaches(&"a".repeat(MAX_ARG + 1)) {
            assert!(
                matches!(validate_client_msg(&msg), Err(CapError::TooLarge { .. })),
                "{field}"
            );
        }
    }

    #[test]
    fn client_env_empty_values_are_refused() {
        for (field, msg) in env_attaches("") {
            assert!(
                matches!(validate_client_msg(&msg), Err(CapError::BadText { .. })),
                "{field}"
            );
        }
    }

    #[test]
    fn client_env_values_with_a_nul_are_refused() {
        for (field, msg) in env_attaches("unix:path=/a\0b") {
            assert!(
                matches!(validate_client_msg(&msg), Err(CapError::BadText { .. })),
                "{field}"
            );
        }
    }

    #[test]
    fn activation_token_cap_and_charset() {
        for m in token_msgs("a".repeat(MAX_ACTIVATION_TOKEN)) {
            assert!(validate_client_msg(&m).is_ok(), "{m:?}");
        }
        for bad in [
            "a".repeat(MAX_ACTIVATION_TOKEN + 1),
            "a b".into(),
            "a\nb".into(),
            "caf\u{e9}".into(),
        ] {
            for m in token_msgs(bad) {
                assert!(validate_client_msg(&m).is_err(), "{m:?}");
            }
        }
        let raise = |t: String| ServerMsg::Raise {
            activation_token: Some(t),
        };
        assert!(validate_server_msg(&raise("a".repeat(MAX_ACTIVATION_TOKEN))).is_ok());
        assert!(validate_server_msg(&raise("a".repeat(MAX_ACTIVATION_TOKEN + 1))).is_err());
        assert!(validate_server_msg(&raise("a b".into())).is_err());
        assert!(validate_server_msg(&raise("a\n".into())).is_err());
        assert!(valid_activation_token(
            &"~!".repeat(MAX_ACTIVATION_TOKEN / 2)
        ));
        for bad in [
            "a".repeat(MAX_ACTIVATION_TOKEN + 1),
            "a b".into(),
            "\x7f".into(),
            "caf\u{e9}".into(),
        ] {
            assert!(!valid_activation_token(&bad), "{bad:?}");
        }
        assert!(
            validate_server_msg(&ServerMsg::Raise {
                activation_token: None
            })
            .is_ok()
        );
    }

    fn overview_of(ws: crate::OverviewWorkspace) -> ServerMsg {
        ServerMsg::Overview(crate::OverviewView {
            workspaces: vec![ws],
            ..Default::default()
        })
    }

    fn overview_with(terminals: usize, edit: impl Fn(&mut crate::OverviewTerminal)) -> ServerMsg {
        let mut t = crate::OverviewTerminal::default();
        edit(&mut t);
        overview_of(crate::OverviewWorkspace {
            tabs: vec![crate::OverviewTab {
                terminals: vec![t; terminals],
                ..Default::default()
            }],
            ..Default::default()
        })
    }

    #[test]
    fn overview_caps() {
        let same = |_: &mut crate::OverviewTerminal| {};
        assert!(validate_server_msg(&overview_with(MAX_OVERVIEW_TERMINALS, same)).is_ok());
        assert!(validate_server_msg(&overview_with(MAX_OVERVIEW_TERMINALS + 1, same)).is_err());
        let title = |n: usize| overview_with(1, move |t| t.title = "t".repeat(n));
        assert!(validate_server_msg(&title(MAX_TITLE)).is_ok());
        assert!(validate_server_msg(&title(MAX_TITLE + 1)).is_err());
        let cwd = |n: usize| overview_with(1, move |t| t.cwd = Some("c".repeat(n)));
        assert!(validate_server_msg(&cwd(MAX_ARG)).is_ok());
        assert!(validate_server_msg(&cwd(MAX_ARG + 1)).is_err());
        // The embedded terminal view reuses the Workspace caps.
        let msg = |n: usize| overview_with(1, move |t| t.view.status_msg = Some("m".repeat(n)));
        assert!(validate_server_msg(&msg(MAX_STATUS_MSG)).is_ok());
        assert!(validate_server_msg(&msg(MAX_STATUS_MSG + 1)).is_err());
        let agent = |n: usize| {
            overview_with(1, move |t| {
                t.view.agent = Some(crate::AgentView {
                    adapter: "a".repeat(n),
                    ..Default::default()
                });
            })
        };
        assert!(validate_server_msg(&agent(MAX_AGENT_ID)).is_ok());
        assert!(validate_server_msg(&agent(MAX_AGENT_ID + 1)).is_err());
        // The scratch terminal and the workspace name are checked too.
        let scratch = crate::OverviewTerminal {
            title: "t".repeat(MAX_TITLE + 1),
            ..Default::default()
        };
        assert!(
            validate_server_msg(&overview_of(crate::OverviewWorkspace {
                scratch_terminal: Some(scratch),
                ..Default::default()
            }))
            .is_err()
        );
        assert!(
            validate_server_msg(&overview_of(crate::OverviewWorkspace {
                name: "n".repeat(MAX_TITLE + 1),
                ..Default::default()
            }))
            .is_err()
        );
    }

    #[test]
    fn desktop_hint_cap() {
        let hint = |n: usize| ClientMsg::DesktopServices {
            tray_host: false,
            notification_service: true,
            hint: Some("h".repeat(n)),
        };
        assert!(validate_client_msg(&hint(MAX_DESKTOP_HINT)).is_ok());
        assert!(validate_client_msg(&hint(MAX_DESKTOP_HINT + 1)).is_err());
    }
}
