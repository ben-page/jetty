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
/// (the workspace view's Show: Needs you, Failed, Done, Working, Gone quiet,
/// New output).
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

/// How the list groups its terminals.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum GroupBy {
    /// Under a heading per status, quiet terminals folded under Quiet.
    #[default]
    Status,
    /// Under a section per workspace.
    Workspace,
}

/// How the list is cut: its grouping, status filter and search query.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ListOptions {
    /// How the terminals are grouped.
    pub group: GroupBy,
    /// Which statuses the workspace grouping shows (the status grouping
    /// ignores it).
    pub filter: StateFilter,
    /// The search text; blank matches everything.
    pub query: String,
}

/// The selected terminal, pinned to its row while its status changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Keep {
    /// The terminal.
    pub term: TerminalId,
    /// The status it was listed under when selected.
    pub status: StatusView,
}

/// The status headings, in order; idle terminals go under Quiet.
pub const STATUS_ORDER: [StatusView; 6] = [
    StatusView::NeedsYou,
    StatusView::Failed,
    StatusView::Done,
    StatusView::Working,
    StatusView::GoneQuiet,
    StatusView::NewOutput,
];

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
    /// A status heading of the status grouping (not selectable).
    StatusHeader {
        /// The status.
        status: StatusView,
        /// The terminals listed under it.
        count: usize,
    },
    /// The Quiet heading of the status grouping: the idle terminals.
    QuietHeader {
        /// How many idle terminals there are.
        count: usize,
        /// They are hidden.
        collapsed: bool,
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
        /// Its workspace's name.
        ws_name: String,
        /// Its working directory.
        folder: Option<String>,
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

/// What the user folded: workspace sections, Recently closed and Quiet
/// (folded until opened).
#[derive(Clone, Debug)]
pub struct Collapsed {
    workspaces: HashSet<WorkspaceId>,
    closed: bool,
    quiet: bool,
}

impl Default for Collapsed {
    fn default() -> Self {
        Self {
            workspaces: HashSet::new(),
            closed: false,
            quiet: true,
        }
    }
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

    /// Folds Quiet if open, opens it if folded.
    pub fn toggle_quiet(&mut self) {
        self.quiet = !self.quiet;
    }

    /// Whether Quiet is folded.
    #[must_use]
    pub fn quiet(&self) -> bool {
        self.quiet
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

/// The rows of the list: the desktop notices, then the terminals grouped as
/// `opts.group` says. `here` is the window drawing the list (`None` for a
/// window with no workspace).
///
/// By workspace: every workspace (this window's first, then the other shown
/// ones in the server's order, then detached ones, newest detached first)
/// with its terminals, then Recently closed. A terminal shows when it
/// matches `opts.filter` or is `keep` (the selected row, pinned while its
/// status no longer matches), and matches the query; a workspace or
/// Recently closed with nothing left disappears. Inside a workspace the
/// terminals are grouped by worktree when any has git context, those without
/// context follow ungrouped, and the scratch terminal is last.
///
/// By status: a heading per status that has terminals (see
/// [`STATUS_ORDER`]), its terminals in workspace, tab, then pane order, and
/// Quiet last for the idle ones; the filter, the scratch terminals and
/// Recently closed are left out. `keep` lists its terminal under the status
/// it was selected in.
///
/// A non-empty query opens every fold.
#[must_use]
pub fn rows(
    view: &OverviewView,
    closed: &[SessionView],
    opts: &ListOptions,
    collapsed: &Collapsed,
    here: Option<WindowId>,
    keep: Option<Keep>,
) -> Vec<Row> {
    let mut out = notices(view);
    let mut order = ordered_workspaces(view);
    if here.is_some() {
        // Stable: the rest keep their order.
        order.sort_by_key(|w| w.window != here);
    }
    let query = opts.query.trim().to_lowercase();
    match opts.group {
        GroupBy::Workspace => {
            workspace_view(
                &order, closed, opts, &query, collapsed, here, keep, &mut out,
            );
        }
        GroupBy::Status => status_view(&order, &query, collapsed, here, keep, &mut out),
    }
    out
}

fn notices(view: &OverviewView) -> Vec<Row> {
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
    out
}

/// Whether a terminal matches the lowercased `query`: a substring of its
/// title, workspace name, folder or branch label.
pub(super) fn matches(
    query_lower: &str,
    title: &str,
    ws_name: &str,
    folder: Option<&str>,
    branch: Option<&str>,
) -> bool {
    let query = query_lower.trim();
    query.is_empty()
        || [Some(title), Some(ws_name), folder, branch]
            .into_iter()
            .flatten()
            .any(|field| field.to_lowercase().contains(query))
}

fn terminal_matches(
    query: &str,
    ws: &OverviewWorkspace,
    title: &str,
    t: &OverviewTerminal,
) -> bool {
    // The branch label is only built when there is something to match.
    query.is_empty() || {
        let branch = t
            .view
            .context
            .as_ref()
            .and_then(|c| branch_label(&c.branch));
        matches(query, title, &ws.name, t.cwd.as_deref(), branch.as_deref())
    }
}

#[allow(clippy::too_many_arguments)]
fn workspace_view(
    order: &[&OverviewWorkspace],
    closed: &[SessionView],
    opts: &ListOptions,
    query: &str,
    collapsed: &Collapsed,
    here: Option<WindowId>,
    keep: Option<Keep>,
    out: &mut Vec<Row>,
) {
    let filter = opts.filter;
    let kept = keep.map(|k| k.term);
    let searching = !query.is_empty();
    for ws in order {
        let shown = |t: &OverviewTerminal, title: &str| {
            (filter.shows(t.view.status) || kept == Some(t.view.id))
                && terminal_matches(query, ws, title, t)
        };
        workspace_rows(
            ws,
            filter != StateFilter::All || searching,
            searching,
            &shown,
            collapsed,
            here,
            out,
        );
    }

    if filter != StateFilter::All {
        return;
    }
    let lower = |s: &SessionView| s.title.to_lowercase().contains(query);
    let sessions: Vec<&SessionView> = closed.iter().filter(|s| !searching || lower(s)).collect();
    if sessions.is_empty() {
        return;
    }
    let folded = collapsed.closed() && !searching;
    out.push(Row::ClosedHeader {
        count: sessions.len(),
        collapsed: folded,
    });
    if !folded {
        out.extend(sessions.into_iter().map(|s| Row::Closed {
            session: s.id,
            title: s.title.clone(),
            cwd: s.cwd.clone(),
            has_command: s.last_command.as_deref().is_some_and(|c| !c.is_empty()),
        }));
    }
}

fn status_view(
    order: &[&OverviewWorkspace],
    query: &str,
    collapsed: &Collapsed,
    here: Option<WindowId>,
    keep: Option<Keep>,
    out: &mut Vec<Row>,
) {
    // The status each terminal is listed under, with its row.
    let mut placed: Vec<(StatusView, Row)> = Vec::new();
    for ws in order {
        let is_here = here.is_some() && ws.window == here;
        for tab in &ws.tabs {
            for t in &tab.terminals {
                let title = terminal_title(t, &tab.title);
                if !terminal_matches(query, ws, &title, t) {
                    continue;
                }
                let under = match keep {
                    Some(k) if k.term == t.view.id => k.status,
                    _ => t.view.status,
                };
                placed.push((
                    under,
                    terminal_row(ws, Some(tab.id), &title, t, is_here, false),
                ));
            }
        }
    }

    for status in STATUS_ORDER {
        let rows: Vec<&Row> = placed
            .iter()
            .filter(|(s, _)| *s == status)
            .map(|(_, r)| r)
            .collect();
        if !rows.is_empty() {
            out.push(Row::StatusHeader {
                status,
                count: rows.len(),
            });
            out.extend(rows.into_iter().cloned());
        }
    }

    let quiet: Vec<&Row> = placed
        .iter()
        .filter(|(s, _)| !STATUS_ORDER.contains(s))
        .map(|(_, r)| r)
        .collect();
    if !quiet.is_empty() {
        let folded = collapsed.quiet() && query.is_empty();
        out.push(Row::QuietHeader {
            count: quiet.len(),
            collapsed: folded,
        });
        if !folded {
            out.extend(quiet.into_iter().cloned());
        }
    }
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
    hide_empty: bool,
    open_all: bool,
    shown: &dyn Fn(&OverviewTerminal, &str) -> bool,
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
        .filter(|e| shown(e.term, &e.title))
        .collect();
    let scratch = ws
        .scratch_terminal
        .as_ref()
        .filter(|t| shown(t, SCRATCH_TITLE));
    if hide_empty && entries.is_empty() && scratch.is_none() {
        return;
    }

    let folded = collapsed.workspace(ws.id) && !open_all;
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
                    out.push(terminal_row(ws, e.tab, &e.title, e.term, is_here, true));
                }
            }
        }
        for e in entries.iter().filter(|e| e.term.view.context.is_none()) {
            out.push(terminal_row(ws, e.tab, &e.title, e.term, is_here, false));
        }
    } else {
        for e in &entries {
            out.push(terminal_row(ws, e.tab, &e.title, e.term, is_here, false));
        }
    }
    if let Some(t) = scratch {
        out.push(terminal_row(ws, None, SCRATCH_TITLE, t, is_here, false));
    }
}

fn terminal_row(
    ws: &OverviewWorkspace,
    tab: Option<TabId>,
    title: &str,
    t: &OverviewTerminal,
    here: bool,
    grouped: bool,
) -> Row {
    Row::Terminal {
        id: t.view.id,
        ws: ws.id,
        tab,
        title: title.to_owned(),
        ws_name: ws.name.clone(),
        folder: t.cwd.clone(),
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
            | Row::QuietHeader { .. }
            | Row::Closed { .. }
    )
}

/// The row `delta` selectable rows (terminals, workspaces, the Recently
/// closed and Quiet headers, closed sessions) from `current`, stopping at the
/// first and last; notices, groups and status headings are skipped (the
/// headers are selectable so the keyboard can fold and open them). From no selection (or a row that is not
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
