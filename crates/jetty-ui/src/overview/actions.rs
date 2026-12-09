//! What a row offers and what choosing it does, as data.

use jetty_config::WindowMode;
use jetty_protocol::{
    AttachTo, AttentionView, ClientMsg, ContextView, OverviewTerminal, OverviewView,
    OverviewWorkspace, SessionId, StatusView, TabId, TerminalId, WorkspaceId, WorkspaceSummary,
    WorkspaceTarget,
};

use super::model::{Place, Row, SCRATCH_TITLE, ordered_workspaces, terminal_title};
use crate::app::WindowTarget;

/// One thing a row can do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowAction {
    /// Show the terminal.
    Open,
    /// Show the terminal's tab in a window of its own.
    OpenInNewWindow,
    /// Move the terminal into this workspace.
    MoveToWorkspace(WorkspaceId),
    /// Move the terminal into a workspace of its own.
    MoveToNewWorkspace,
    /// Move the terminal into its repository's workspace.
    MoveToRepoWorkspace(TerminalId),
    /// Rename the terminal's tab.
    Rename,
    /// Clear Done, Failed or New output.
    MarkSeen,
    /// Never notify for the terminal.
    Mute,
    /// Notify for the terminal by the rules again.
    Unmute,
    /// Notify on every status change of the terminal.
    Watch,
    /// Stop notifying on every change.
    Unwatch,
    /// Close the terminal.
    End,
    /// Show a detached workspace.
    OpenWorkspace,
    /// End the workspace and every terminal in it, after asking.
    EndWorkspace,
    /// Reopen a recently closed session.
    Restore,
}

/// What the overlay does for a chosen action, in order.
///
/// `AttachHere` is the window with no workspace taking one in place; the app
/// sends `SwitchWorkspace { to, launch: None }` for it (the server attaches
/// an `AttachTo::Overview` connection instead of swapping a window's workspace).
#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    /// Send this message.
    Send(ClientMsg),
    /// Send `Reveal` for this terminal with a fresh desktop activation token
    /// (the app asks the platform for one; it may have none).
    RevealWithToken(TerminalId),
    /// Attach this window, which has no workspace, to this one.
    AttachHere(AttachTo),
    /// Open a window for this target.
    Launch(WindowTarget),
    /// Ask first; send `then` on confirmation.
    Confirm {
        /// The question.
        text: String,
        /// Sent when the user agrees.
        then: ClientMsg,
    },
    /// Ask for this tab's new name.
    RenameDialog(TabId),
    /// Ask whether to run this session's last command again.
    RerunDialog(SessionId),
    /// Close the Overview, keeping the window.
    CloseOverlay,
    /// Close this window (it has no workspace and the Overview was its only content).
    CloseWindow,
}

fn workspace(view: &OverviewView, id: WorkspaceId) -> Option<&OverviewWorkspace> {
    view.workspaces.iter().find(|w| w.id == id)
}

/// The terminal has a repository and its workspace `ws` is not that
/// repository's workspace (`homes` is the window's workspace list).
fn in_other_repo_workspace(
    term: TerminalId,
    ws: WorkspaceId,
    view: &OverviewView,
    homes: &[WorkspaceSummary],
) -> bool {
    let Some(repo) = repo_of(view, term).map(|c| &c.repo) else {
        return false;
    };
    !homes
        .iter()
        .any(|h| h.id == ws && h.repo.as_ref() == Some(repo))
}

/// The git context of terminal `term`, if it has one.
pub(super) fn repo_of(view: &OverviewView, term: TerminalId) -> Option<&ContextView> {
    view.workspaces
        .iter()
        .flat_map(|w| {
            w.tabs
                .iter()
                .flat_map(|t| &t.terminals)
                .chain(&w.scratch_terminal)
        })
        .find(|t| t.view.id == term)
        .and_then(|t| t.view.context.as_ref())
}

/// The actions `row` offers, in menu order. Headers, groups and notices
/// offer none, and a window in single window mode (`mode`) no Open in New
/// Window.
#[must_use]
pub fn row_actions(
    row: &Row,
    view: &OverviewView,
    homes: &[WorkspaceSummary],
    mode: WindowMode,
) -> Vec<RowAction> {
    match row {
        Row::Terminal {
            ws,
            tab,
            status,
            attention,
            id,
            ..
        } => {
            let mut out = vec![RowAction::Open];
            let Some(wk) = workspace(view, *ws) else {
                return out;
            };
            if tab.is_some() {
                if wk.tabs.len() > 1 && crate::workspaces::opens_windows(mode) {
                    out.push(RowAction::OpenInNewWindow);
                }
                // The server leaves a workspace's only terminal where it is.
                let terminals: usize = wk.tabs.iter().map(|t| t.terminals.len()).sum();
                if terminals > 1 {
                    out.extend(
                        view.workspaces
                            .iter()
                            .filter(|w| w.id != *ws)
                            .map(|w| RowAction::MoveToWorkspace(w.id)),
                    );
                    out.push(RowAction::MoveToNewWorkspace);
                    if in_other_repo_workspace(*id, *ws, view, homes) {
                        out.push(RowAction::MoveToRepoWorkspace(*id));
                    }
                }
                out.push(RowAction::Rename);
            }
            if matches!(
                status,
                StatusView::NewOutput | StatusView::Done | StatusView::Failed
            ) {
                out.push(RowAction::MarkSeen);
            }
            out.push(if *attention == AttentionView::Muted {
                RowAction::Unmute
            } else {
                RowAction::Mute
            });
            out.push(if *attention == AttentionView::Watched {
                RowAction::Unwatch
            } else {
                RowAction::Watch
            });
            if tab.is_some() {
                out.push(RowAction::End);
            }
            out
        }
        Row::Workspace {
            place: Place::Detached,
            ..
        } => vec![RowAction::OpenWorkspace, RowAction::EndWorkspace],
        Row::Workspace {
            place: Place::Window(_),
            here: false,
            ..
        } => vec![RowAction::Open, RowAction::EndWorkspace],
        Row::Workspace { .. } => vec![RowAction::EndWorkspace],
        Row::Closed { .. } => vec![RowAction::Restore],
        Row::Group { .. }
        | Row::Notice { .. }
        | Row::StatusHeader { .. }
        | Row::QuietHeader { .. }
        | Row::ClosedHeader { .. } => Vec::new(),
    }
}

/// What choosing `action` on `row` does. `has_workspace` is false in a
/// window that shows only the Overview. An action the row does not offer
/// does nothing (empty).
#[must_use]
pub fn outcome(
    action: RowAction,
    row: &Row,
    view: &OverviewView,
    has_workspace: bool,
) -> Vec<Outcome> {
    match (action, row) {
        (RowAction::Open, Row::Terminal { id, ws, here, .. }) => {
            let reveal = ClientMsg::Reveal {
                term: *id,
                activation_token: None,
            };
            if *here {
                return vec![Outcome::Send(reveal), Outcome::CloseOverlay];
            }
            match workspace(view, *ws).map(|w| w.window.is_some()) {
                Some(true) if has_workspace => vec![Outcome::RevealWithToken(*id)],
                Some(true) => vec![Outcome::RevealWithToken(*id), Outcome::CloseWindow],
                Some(false) if has_workspace => vec![Outcome::Send(reveal)],
                Some(false) => vec![
                    Outcome::AttachHere(AttachTo::Workspace(*ws)),
                    Outcome::Send(reveal),
                    Outcome::CloseOverlay,
                ],
                None => Vec::new(),
            }
        }
        (
            RowAction::Open | RowAction::OpenWorkspace,
            Row::Workspace {
                id, place, here, ..
            },
        ) => open_workspace(*id, *place, *here, view, has_workspace),
        (RowAction::EndWorkspace, Row::Workspace { id, .. }) => workspace(view, *id)
            .map(|w| Outcome::Confirm {
                text: crate::end_workspace::overview_question(w),
                then: ClientMsg::EndWorkspace { workspace: *id },
            })
            .into_iter()
            .collect(),
        (RowAction::OpenInNewWindow, Row::Terminal { ws, tab, .. }) => {
            let only_tab = workspace(view, *ws).is_some_and(|w| w.tabs.len() <= 1);
            match tab {
                Some(tab) if !only_tab => {
                    vec![Outcome::Send(ClientMsg::MoveTabToNewWindow { tab: *tab })]
                }
                _ => outcome(RowAction::Open, row, view, has_workspace),
            }
        }
        // The server moves the terminal's tab with it when it is alone there.
        (RowAction::MoveToWorkspace(to), Row::Terminal { id, .. }) => {
            move_to(*id, WorkspaceTarget::Existing(to))
        }
        (RowAction::MoveToNewWorkspace, Row::Terminal { id, .. }) => {
            move_to(*id, WorkspaceTarget::New)
        }
        (RowAction::MoveToRepoWorkspace(_), Row::Terminal { id, .. }) => {
            move_to(*id, WorkspaceTarget::Repo)
        }
        (RowAction::Rename, Row::Terminal { tab: Some(tab), .. }) => {
            vec![Outcome::RenameDialog(*tab)]
        }
        (RowAction::MarkSeen, Row::Terminal { id, .. }) => {
            vec![Outcome::Send(ClientMsg::MarkSeen { term: *id })]
        }
        (RowAction::Mute, Row::Terminal { id, .. }) => attention(*id, AttentionView::Muted),
        (RowAction::Watch, Row::Terminal { id, .. }) => attention(*id, AttentionView::Watched),
        (RowAction::Unmute | RowAction::Unwatch, Row::Terminal { id, .. }) => {
            attention(*id, AttentionView::Normal)
        }
        (
            RowAction::End,
            Row::Terminal {
                id,
                tab: Some(_),
                title,
                busy,
                ..
            },
        ) => end_terminal(*id, title, *busy),
        (
            RowAction::Restore | RowAction::Open,
            Row::Closed {
                session,
                has_command,
                ..
            },
        ) => {
            // The server reopens into this window's workspace, or into a new
            // detached one attached in place when the window has none.
            if *has_command {
                vec![Outcome::RerunDialog(*session)]
            } else {
                vec![Outcome::Send(ClientMsg::ReopenClosed {
                    session: *session,
                    rerun: false,
                    launch: None,
                })]
            }
        }
        _ => Vec::new(),
    }
}

/// Opening a workspace row: raise its window, or show it (detached) here or in
/// a new window.
fn open_workspace(
    id: WorkspaceId,
    place: Place,
    here: bool,
    view: &OverviewView,
    has_workspace: bool,
) -> Vec<Outcome> {
    match place {
        Place::Window(_) if here => vec![Outcome::CloseOverlay],
        Place::Window(_) => {
            // Raise its window at its active tab's first terminal, else its first.
            let target = workspace(view, id).and_then(|w| {
                w.tabs
                    .get(w.active_tab as usize)
                    .and_then(|t| t.terminals.first())
                    .or_else(|| w.tabs.iter().find_map(|t| t.terminals.first()))
                    .map(|t| t.view.id)
            });
            match target {
                Some(t) if has_workspace => vec![Outcome::RevealWithToken(t)],
                Some(t) => vec![Outcome::RevealWithToken(t), Outcome::CloseWindow],
                None => Vec::new(),
            }
        }
        Place::Detached if has_workspace => vec![Outcome::Launch(WindowTarget::Workspace(id))],
        Place::Detached => vec![
            Outcome::AttachHere(AttachTo::Workspace(id)),
            Outcome::CloseOverlay,
        ],
    }
}

/// Closing a terminal: at once, or after asking while it is running.
fn end_terminal(id: TerminalId, title: &str, busy: bool) -> Vec<Outcome> {
    let close = ClientMsg::CloseTerminal { term: id };
    if busy {
        vec![Outcome::Confirm {
            text: format!("\"{title}\" is still running. End it?"),
            then: close,
        }]
    } else {
        vec![Outcome::Send(close)]
    }
}

fn move_to(term: TerminalId, to: WorkspaceTarget) -> Vec<Outcome> {
    vec![Outcome::Send(ClientMsg::MoveTerminalToWorkspace {
        term,
        to,
    })]
}

fn attention(term: TerminalId, attention: AttentionView) -> Vec<Outcome> {
    vec![Outcome::Send(ClientMsg::SetAttention { term, attention })]
}

/// The list the "Quit and End Everything" confirmation shows: every
/// terminal of every workspace, shown and detached, grouped by workspace.
#[must_use]
pub fn quit_all_text(view: &OverviewView) -> String {
    let mut out =
        String::from("This ends every terminal in every workspace, including detached ones.\n");
    let mut any = false;
    for ws in ordered_workspaces(view) {
        let titles: Vec<String> = ws
            .tabs
            .iter()
            .flat_map(|tab| {
                tab.terminals
                    .iter()
                    .map(|t| line(t, &terminal_title(t, &tab.title)))
            })
            .chain(ws.scratch_terminal.iter().map(|t| line(t, SCRATCH_TITLE)))
            .collect();
        if titles.is_empty() {
            continue;
        }
        any = true;
        out.push('\n');
        out.push_str(&ws.name);
        if ws.window.is_none() {
            out.push_str(" (detached)");
        }
        out.push('\n');
        for t in titles {
            out.push_str("  ");
            out.push_str(&t);
            out.push('\n');
        }
    }
    if !any {
        out.push_str("\nThere are no terminals.\n");
    }
    out
}

fn line(t: &OverviewTerminal, title: &str) -> String {
    if t.busy {
        format!("{title} (running)")
    } else {
        title.to_owned()
    }
}
