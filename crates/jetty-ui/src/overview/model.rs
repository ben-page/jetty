//! The Overview's rows: sections, sub-groups, terminals and Recently closed.

use std::collections::HashSet;

use jetty_protocol::{
    AttentionView, OverviewTerminal, OverviewView, OverviewWorkspace, SessionId, SessionView,
    StatusView, TabId, TerminalId, WindowId, WorkspaceId,
};

use crate::context::branch_label;

/// The title the scratch terminal's row carries.
pub(super) const SCRATCH_TITLE: &str = "scratch";

/// Which terminals the list shows: all of them, or those in one status
/// (the chips: Needs you, Failed, Done, Working, Gone quiet, New output).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum StateFilter {
    /// Every terminal, and Recently closed.
    #[default]
    All,
    /// Only terminals in this status.
    Only(StatusView),
}

impl StateFilter {
    /// Whether a terminal in `status` matches.
    #[must_use]
    pub fn shows(self, status: StatusView) -> bool {
        match self {
            Self::All => true,
            Self::Only(s) => s == status,
        }
    }
}

/// Where a workspace is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    /// Shown in this window.
    Window(WindowId),
    /// Shown in no window.
    Detached,
}

/// One line of the list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Row {
    /// A desktop service the tray helper did not find (what is missing and
    /// what to install).
    Notice {
        /// The line to show.
        text: String,
    },
    /// A workspace section.
    Workspace {
        /// Its id.
        id: WorkspaceId,
        /// Its name.
        name: String,
        /// Its window, or detached.
        place: Place,
        /// Shown in the window this list is drawn in.
        here: bool,
        /// Its terminals are hidden.
        collapsed: bool,
    },
    /// A sub-group of a workspace's terminals: one worktree.
    Group {
        /// The worktree's folder name (the repository's name for a bare one).
        label: String,
    },
    /// A terminal.
    Terminal {
        /// Its id.
        id: TerminalId,
        /// Its workspace.
        ws: WorkspaceId,
        /// Its tab; `None` for the workspace's scratch terminal.
        tab: Option<TabId>,
        /// Its title (`scratch` for the scratch terminal).
        title: String,
        /// Its status.
        status: StatusView,
        /// Its branch label, if it has git context.
        branch: Option<String>,
        /// Its attention setting.
        attention: AttentionView,
        /// The foreground process is not the shell.
        busy: bool,
        /// In the window this list is drawn in.
        here: bool,
        /// Listed under a [`Row::Group`] (drawn one level deeper).
        grouped: bool,
    },
    /// The Recently closed header.
    ClosedHeader {
        /// How many sessions it holds.
        count: usize,
        /// Its sessions are hidden.
        collapsed: bool,
    },
    /// A recently closed session.
    Closed {
        /// Its id.
        session: SessionId,
        /// Its title at close time.
        title: String,
        /// Its folder at close time.
        cwd: Option<String>,
        /// A command was running when it closed.
        has_command: bool,
    },
}

/// What the user folded: workspace sections and Recently closed.
#[derive(Clone, Debug, Default)]
pub struct Collapsed {
    workspaces: HashSet<WorkspaceId>,
    closed: bool,
}

impl Collapsed {
    /// Folds workspace `id` if open, opens it if folded.
    pub fn toggle_workspace(&mut self, id: WorkspaceId) {
        if !self.workspaces.remove(&id) {
            self.workspaces.insert(id);
        }
    }

    /// Folds Recently closed if open, opens it if folded.
    pub fn toggle_closed(&mut self) {
        self.closed = !self.closed;
    }

    /// Whether workspace `id` is folded.
    #[must_use]
    pub fn workspace(&self, id: WorkspaceId) -> bool {
        self.workspaces.contains(&id)
    }

    /// Whether Recently closed is folded.
    #[must_use]
    pub fn closed(&self) -> bool {
        self.closed
    }
}

/// A terminal with the tab it sits in.
struct Entry<'a> {
    term: &'a OverviewTerminal,
    tab: Option<TabId>,
    title: String,
}

/// The title a terminal's row shows: its own, else its tab's.
pub(super) fn terminal_title(t: &OverviewTerminal, tab_title: &str) -> String {
    if !t.title.is_empty() {
        t.title.clone()
    } else if !tab_title.is_empty() {
        tab_title.to_owned()
    } else {
        "terminal".to_owned()
    }
}

/// The rows of the list: the desktop notices, then every workspace (this
/// window's first, then the other shown ones in the server's order, then
/// detached ones, newest detached first) with its terminals, then Recently
/// closed.
///
/// A terminal row shows only when it matches `filter` or is `keep` (the
/// selected row, pinned while its status no longer matches); a workspace
/// with none left disappears, and so does Recently closed. Inside a workspace the
/// terminals are grouped by worktree when any has git context, those without
/// context follow ungrouped, and the scratch terminal is last. `here` is the
/// window drawing the list (`None` for a window with no workspace).
#[must_use]
pub fn rows(
    view: &OverviewView,
    closed: &[SessionView],
    filter: StateFilter,
    collapsed: &Collapsed,
    here: Option<WindowId>,
    keep: Option<TerminalId>,
) -> Vec<Row> {
    let mut out = Vec::new();
    if view.desktop.checked {
        if !view.desktop.tray_host {
            out.push(Row::Notice {
                text: "No system tray found: the tray icon needs a StatusNotifier host \
                       (GNOME needs the AppIndicator extension)."
                    .to_owned(),
            });
        }
        if !view.desktop.notification_service {
            out.push(Row::Notice {
                text: "No notification service found: install one, such as mako or dunst, \
                       for desktop notifications."
                    .to_owned(),
            });
        }
    }

    let mut order = ordered_workspaces(view);
    if here.is_some() {
        // Stable: the rest keep their order.
        order.sort_by_key(|w| w.window != here);
    }
    for ws in order {
        let shown = |t: &OverviewTerminal| filter.shows(t.view.status) || keep == Some(t.view.id);
        workspace_rows(ws, filter, &shown, collapsed, here, &mut out);
    }

    if filter == StateFilter::All && !closed.is_empty() {
        let folded = collapsed.closed();
        out.push(Row::ClosedHeader {
            count: closed.len(),
            collapsed: folded,
        });
        if !folded {
            out.extend(closed.iter().map(|s| Row::Closed {
                session: s.id,
                title: s.title.clone(),
                cwd: s.cwd.clone(),
                has_command: s.last_command.as_deref().is_some_and(|c| !c.is_empty()),
            }));
        }
    }
    out
}

/// The workspaces in list order: shown ones as the server sent them, then
/// detached ones, newest detached first.
pub(super) fn ordered_workspaces(view: &OverviewView) -> Vec<&OverviewWorkspace> {
    let mut ordered: Vec<&OverviewWorkspace> = view
        .workspaces
        .iter()
        .filter(|w| w.window.is_some())
        .collect();
    let mut detached: Vec<&OverviewWorkspace> = view
        .workspaces
        .iter()
        .filter(|w| w.window.is_none())
        .collect();
    detached.sort_by_key(|w| std::cmp::Reverse(w.detached_at_unix));
    ordered.extend(detached);
    ordered
}

fn workspace_rows(
    ws: &OverviewWorkspace,
    filter: StateFilter,
    shown: &dyn Fn(&OverviewTerminal) -> bool,
    collapsed: &Collapsed,
    here: Option<WindowId>,
    out: &mut Vec<Row>,
) {
    let entries: Vec<Entry<'_>> = ws
        .tabs
        .iter()
        .flat_map(|tab| {
            tab.terminals.iter().map(|t| Entry {
                term: t,
                tab: Some(tab.id),
                title: terminal_title(t, &tab.title),
            })
        })
        .filter(|e| shown(e.term))
        .collect();
    let scratch = ws.scratch_terminal.as_ref().filter(|t| shown(t));
    if filter != StateFilter::All && entries.is_empty() && scratch.is_none() {
        return;
    }

    let folded = collapsed.workspace(ws.id);
    out.push(Row::Workspace {
        id: ws.id,
        name: ws.name.clone(),
        place: ws.window.map_or(Place::Detached, Place::Window),
        here: here.is_some() && ws.window == here,
        collapsed: folded,
    });
    if folded {
        return;
    }
    let is_here = here.is_some() && ws.window == here;

    if entries.iter().any(|e| e.term.view.context.is_some()) {
        // Groups in order of first appearance, keyed by worktree (the repo
        // for a bare one).
        let mut keys: Vec<(&str, String)> = Vec::new();
        for e in &entries {
            if let Some(c) = &e.term.view.context {
                let key = c.worktree.as_deref().unwrap_or(&c.repo);
                if !keys.iter().any(|(k, _)| *k == key) {
                    let label = c.worktree.as_deref().map_or_else(
                        || c.repo_name.clone(),
                        |w| {
                            w.trim_end_matches('/')
                                .rsplit('/')
                                .next()
                                .unwrap_or(w)
                                .to_owned()
                        },
                    );
                    keys.push((key, label));
                }
            }
        }
        for (key, label) in keys {
            out.push(Row::Group { label });
            for e in &entries {
                let in_group = e
                    .term
                    .view
                    .context
                    .as_ref()
                    .is_some_and(|c| c.worktree.as_deref().unwrap_or(&c.repo) == key);
                if in_group {
                    out.push(terminal_row(ws.id, e.tab, &e.title, e.term, is_here, true));
                }
            }
        }
        for e in entries.iter().filter(|e| e.term.view.context.is_none()) {
            out.push(terminal_row(ws.id, e.tab, &e.title, e.term, is_here, false));
        }
    } else {
        for e in &entries {
            out.push(terminal_row(ws.id, e.tab, &e.title, e.term, is_here, false));
        }
    }
    if let Some(t) = scratch {
        out.push(terminal_row(ws.id, None, SCRATCH_TITLE, t, is_here, false));
    }
}

fn terminal_row(
    ws: WorkspaceId,
    tab: Option<TabId>,
    title: &str,
    t: &OverviewTerminal,
    here: bool,
    grouped: bool,
) -> Row {
    Row::Terminal {
        id: t.view.id,
        ws,
        tab,
        title: title.to_owned(),
        status: t.view.status,
        branch: t
            .view
            .context
            .as_ref()
            .and_then(|c| branch_label(&c.branch)),
        attention: t.attention,
        busy: t.busy,
        here,
        grouped,
    }
}

fn selectable(r: &Row) -> bool {
    matches!(
        r,
        Row::Terminal { .. }
            | Row::Workspace { .. }
            | Row::ClosedHeader { .. }
            | Row::Closed { .. }
    )
}

/// The row `delta` selectable rows (terminals, workspaces, the Recently
/// closed header, closed sessions) from `current`, stopping at the first and
/// last; notices and groups are skipped (the header is selectable so the
/// keyboard can fold and open Recently closed). From no selection (or a row that is not
/// selectable) a positive `delta` starts at the next selectable row, a
/// negative one at the previous; `None` only when nothing is selectable.
#[must_use]
pub fn select_next(rows: &[Row], current: Option<usize>, delta: isize) -> Option<usize> {
    let sel: Vec<usize> = rows
        .iter()
        .enumerate()
        .filter(|(_, r)| selectable(r))
        .map(|(i, _)| i)
        .collect();
    if sel.is_empty() {
        return None;
    }
    let last = sel.len() - 1;
    let pos = match current {
        None => {
            return Some(if delta >= 0 { sel[0] } else { sel[last] });
        }
        Some(c) => match sel.binary_search(&c) {
            Ok(p) => p,
            // Not selectable: step onto the neighbour in the direction of travel.
            Err(p) => {
                return Some(if delta >= 0 {
                    sel[p.min(last)]
                } else {
                    sel[p.saturating_sub(1)]
                });
            }
        },
    };
    let target = pos.saturating_add_signed(delta).min(last);
    Some(sel[target])
}
