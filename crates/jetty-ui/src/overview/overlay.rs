//! The overlay's state: the cached rows, selection, grouping, filter and
//! search, keyboard focus, the previewed terminal, the row menu, and what
//! the window must do ([`Effect`]s and an [`OverviewDialog`]).
//!
//! Logic only, tested without a window: the window feeds it views, events
//! and screen updates, draws it (`draw`) and carries out its effects. Rows
//! are rebuilt when the view, the list options, the folds or the window's
//! inputs (Recently closed, its workspace) change, never per frame.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use egui::Pos2;
use jetty_config::{Action, Chord, WindowMode};
use jetty_core::OverviewLayout;
use jetty_protocol::{
    AttachTo, ClientMsg, OverviewRequest, OverviewView, SessionId, SessionView, StatusView,
    TermUpdate, TerminalId, TerminalView, WorkspaceId, WorkspaceSummary,
};

use super::actions::{Outcome, RowAction, outcome, quit_all_text, row_actions};
use super::dialogs::OverviewDialog;
use super::list::{self, RowText};
use super::model::{
    Collapsed, GroupBy, Keep, ListOptions, Row, STATUS_ORDER, StateFilter, rows, select_next,
};
use super::preview::PreviewGrid;
use crate::app::WindowTarget;
use crate::input_router::{ClickCounter, KeyRouter, MULTI_CLICK_SECS};
use crate::status::seen_to_send;
use crate::term_view::TermView;

/// Where the overlay's keys go.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Focus {
    /// The rows: arrows select, Enter opens.
    #[default]
    List,
    /// The toolbar: search, grouping and (in the workspace view) Show.
    Toolbar,
    /// The preview: keys are typed into the previewed terminal.
    Preview,
}

impl Focus {
    /// The next one in Ctrl+Tab order: List, Toolbar, Preview, List.
    #[must_use]
    pub fn next(self) -> Self {
        match self {
            Self::List => Self::Toolbar,
            Self::Toolbar => Self::Preview,
            Self::Preview => Self::List,
        }
    }

    /// The previous one (Ctrl+Shift+Tab).
    #[must_use]
    pub fn prev(self) -> Self {
        match self {
            Self::List => Self::Preview,
            Self::Toolbar => Self::List,
            Self::Preview => Self::Toolbar,
        }
    }
}

/// The toolbar's item the keyboard is on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub(crate) enum ToolbarItem {
    /// The search box: typing edits the query.
    #[default]
    Search,
    /// Group by Status or Workspace: Left, Right or Space toggles.
    GroupBy,
    /// The status filter (the workspace view only): Left and Right pick.
    Show,
}

impl ToolbarItem {
    /// The next one in Tab order under grouping `group`: Search, Group by,
    /// then Show in the workspace view, back to Search.
    #[must_use]
    pub(crate) fn next(self, group: GroupBy) -> Self {
        match (self, group) {
            (Self::Search, _) => Self::GroupBy,
            (Self::GroupBy, GroupBy::Workspace) => Self::Show,
            (Self::GroupBy | Self::Show, _) => Self::Search,
        }
    }

    /// The previous one (Shift+Tab).
    #[must_use]
    pub(crate) fn prev(self, group: GroupBy) -> Self {
        match (self, group) {
            (Self::Search, GroupBy::Workspace) => Self::Show,
            (Self::Search, GroupBy::Status) | (Self::Show, _) => Self::GroupBy,
            (Self::GroupBy, _) => Self::Search,
        }
    }
}

/// The Show menu's choices (the workspace view's filter), in order.
pub(super) const SHOW_FILTERS: [StateFilter; 7] = [
    StateFilter::All,
    StateFilter::Only(StatusView::NeedsYou),
    StateFilter::Only(StatusView::Failed),
    StateFilter::Only(StatusView::Done),
    StateFilter::Only(StatusView::Working),
    StateFilter::Only(StatusView::GoneQuiet),
    StateFilter::Only(StatusView::NewOutput),
];

/// How long a preview is on screen in a focused window before it counts as
/// seen.
pub(crate) const SEEN_DWELL: Duration = Duration::from_secs(1);

/// Rows a page key moves before the list has been drawn.
const DEFAULT_PAGE: usize = 10;

/// Something the window does for the overlay.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Effect {
    /// Send this message.
    Send(ClientMsg),
    /// Close the overlay.
    Close,
    /// Run this shortcut action (the Overview's own binding: one owner).
    RunAction(Action),
    /// Ask for the clipboard; its text arrives as a paste for the preview.
    RequestPaste,
    /// Show this notice.
    Notice(String),
    /// Raise the window showing this terminal (with an activation token).
    Reveal(TerminalId),
    /// Raise the window showing this workspace as it is, with an activation
    /// token.
    RaiseWorkspace(WorkspaceId),
    /// Attach this window, which has no workspace, to this one.
    AttachHere(AttachTo),
    /// Open a window for this target.
    Launch(WindowTarget),
    /// Close this window, which has no workspace.
    CloseWindow,
    /// The server stops streaming this terminal: updates for it still in
    /// flight are dropped (see [`route_update`]).
    StreamStopped(TerminalId),
}

/// Where a screen update goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum UpdateRoute {
    /// The window's own copy (`ClientApp::terms`).
    Window,
    /// The Overview's preview screen.
    Preview,
    /// Nowhere (still acknowledged): a preview the window stopped, whose
    /// updates were in flight.
    Drop,
}

/// Where an update for `term` goes: the window's copy when the terminal is
/// in its workspace, the preview when it is the streamed one, nowhere when
/// its stream was stopped (`stopped`, until the next workspace view) and
/// the window `has_workspace` (whose copies a stale update must not
/// replace), else the window's copy (a terminal whose workspace view has
/// not arrived yet).
///
/// A window with no workspace keeps such an update: it has no copy to
/// protect, and the update may be the first full one of a terminal joining
/// the workspace it just chose. Where an update is dropped and later needed
/// after all, the full update the server sends for the new pane's `Resize`
/// heals the screen.
pub(crate) fn route_update(
    term: TerminalId,
    in_workspace: bool,
    has_workspace: bool,
    streamed: Option<TerminalId>,
    stopped: &[TerminalId],
) -> UpdateRoute {
    if in_workspace {
        UpdateRoute::Window
    } else if streamed == Some(term) {
        UpdateRoute::Preview
    } else if has_workspace && stopped.contains(&term) {
        UpdateRoute::Drop
    } else {
        UpdateRoute::Window
    }
}

/// The status view's heading for `status`: its own, or `None` for Quiet.
fn heading(status: StatusView) -> Option<StatusView> {
    STATUS_ORDER.contains(&status).then_some(status)
}

/// What identifies a selectable row across rebuilds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RowKey {
    Terminal(TerminalId),
    Workspace(WorkspaceId),
    Closed(SessionId),
    ClosedHeader,
    QuietHeader,
}

pub(super) fn key_of(r: &Row) -> Option<RowKey> {
    match r {
        Row::Terminal { id, .. } => Some(RowKey::Terminal(*id)),
        Row::Workspace { id, .. } => Some(RowKey::Workspace(*id)),
        Row::Closed { session, .. } => Some(RowKey::Closed(*session)),
        Row::ClosedHeader { .. } => Some(RowKey::ClosedHeader),
        Row::QuietHeader { .. } => Some(RowKey::QuietHeader),
        Row::Notice { .. } | Row::Group { .. } | Row::StatusHeader { .. } => None,
    }
}

/// The open row menu.
pub(super) struct RowMenu {
    /// The row it is for.
    key: RowKey,
    /// Its entries, in order, with their labels.
    pub(super) actions: Vec<RowAction>,
    pub(super) labels: Vec<String>,
    /// The entry the keyboard is on.
    pub(super) highlight: usize,
    /// Where it was asked for with the mouse; `None`: beside the row.
    pub(super) at: Option<Pos2>,
    /// Not drawn yet: the click that opened it is not a click elsewhere.
    pub(super) fresh: bool,
}

/// The Overview overlay of one window.
// The public fields are the brief's interface; the bools are independent: pending-work flags (`stale`, `quit_all`,
// `scroll_to_selected`) and one derived fact (`clearable`).
#[allow(clippy::struct_excessive_bools)]
pub(crate) struct OverviewState {
    /// How the list is grouped, filtered and searched.
    pub(crate) list: ListOptions,
    /// What the user folded.
    pub(crate) collapsed: Collapsed,
    /// The selected row's index in the rows.
    pub(crate) selected: Option<usize>,
    /// Where the keys go.
    pub(crate) focus: Focus,
    /// The toolbar's item the keys go to while the toolbar has them.
    pub(crate) toolbar: ToolbarItem,
    /// The terminal the preview shows (the selected terminal row's).
    pub(crate) preview: Option<TerminalId>,
    /// The previewed terminal's screen as the server streams it, for a
    /// terminal outside this window's workspace.
    pub(crate) preview_view: Option<TermView>,
    /// A dialog for the window to show.
    pub(crate) dialog: Option<OverviewDialog>,
    /// The part of the previewed grid the window draws.
    pub(crate) shown: PreviewGrid,

    view: Option<OverviewView>,
    rows: Vec<Row>,
    pub(super) texts: Vec<RowText>,
    /// The Show menu's entries with their counts, rebuilt with the view.
    pub(super) show_labels: Vec<String>,
    /// The Show menu button's label, rebuilt with the filter.
    pub(super) show_label: String,
    /// The user's home folder (rows show `~` for it).
    home: Option<String>,
    /// Which rows take two lines (status-view terminals, workspace
    /// headers), set when drawn.
    pub(super) lines: list::Lines,
    /// Each row's top in the list, then the list's height: rebuilt with
    /// the rows and when the line mode changes.
    pub(super) tops: Vec<f32>,
    /// The preview's heading, rebuilt when the preview or rows change.
    pub(super) title: String,
    stale: bool,
    /// The options the rows were last built with: a selected row is pinned
    /// only while they stay (its status changed, not the grouping, filter
    /// or query).
    built: ListOptions,
    /// The pin the rows were last built with, while the selection stays on
    /// its terminal.
    built_keep: Option<Keep>,
    /// Some terminal is Done, Failed or New output (Clear all), from the
    /// view.
    clearable: bool,
    rebuilds: u64,
    selected_key: Option<RowKey>,
    /// The terminal to select first (the window's focused one).
    initial: Option<TerminalId>,
    /// The terminal the server streams as the preview: the previewed one
    /// unless it is this window's own (whose screen the window has).
    streamed: Option<TerminalId>,
    /// A Quit and End Everything list waits for the view.
    quit_all: bool,
    /// The terminal a requested paste is for (the preview when asked).
    pub(super) paste_for: Option<TerminalId>,
    /// The configured chords the preview does not type: the Overview's and
    /// Paste's, kept from the bindings.
    pub(super) exempt: Vec<(Chord, Action)>,
    pub(super) menu: Option<RowMenu>,
    pub(super) keys: KeyRouter,
    /// Every terminal's status from the view, for marking the preview seen.
    terminals: HashMap<TerminalId, TerminalView>,
    seen_sent: HashMap<TerminalId, StatusView>,
    /// The previewed terminal and since when it has been on screen in the
    /// focused window (see [`SEEN_DWELL`]).
    dwell: Option<(TerminalId, Instant)>,
    /// The previewed terminal was typed or pasted into: it is seen at once.
    pub(super) typed: Option<TerminalId>,
    pub(super) effects: Vec<Effect>,
    /// Rows a page key moves (the list's visible rows, set when drawn).
    pub(super) page: usize,
    /// The selection moved: the list scrolls it into view when drawn.
    pub(super) scroll_to_selected: bool,
    /// Where the selected row was drawn (the row menu opens beside it).
    pub(super) selected_rect: Option<egui::Rect>,
    /// The list's scroll offset when last drawn.
    pub(super) list_offset: f32,
    /// The window's workspace list (which repository each workspace is for).
    homes: Vec<WorkspaceSummary>,
    /// The window mode: single window mode offers no Move to New Window.
    window_mode: WindowMode,
    /// Presses on rows, counted as a pane counts them: the second press on
    /// a row within `MULTI_CLICK_SECS` of the first is a double click.
    pub(super) row_presses: ClickCounter<RowKey>,
    /// The latest press on a row: its row and its click count.
    pub(super) row_press: Option<(RowKey, u8)>,
    /// When the latest press on a row was (egui seconds), while a press
    /// could still continue its click sequence: the rows are not rebuilt
    /// till then, so the next press lands on the row the last one did even
    /// when a click dropped a pin above it or the view changed (#218).
    click_hold: Option<f64>,
}

impl OverviewState {
    /// The overlay as it opens for `request`, with `focus` (the window's
    /// focused terminal) to select once the rows arrive, the configured
    /// `bindings` and the `list` options it had when last closed. Its first
    /// effect subscribes to the Overview; the next previews `focus`, so the
    /// server counts the focused pane as looked at from the start (the
    /// first selection sends a preview only if it differs).
    pub(crate) fn new(
        request: OverviewRequest,
        focus: Option<TerminalId>,
        bindings: &[(Chord, Action)],
        list: ListOptions,
    ) -> Self {
        let mut s = Self {
            built: list.clone(),
            show_label: list::show_label(list.filter),
            list,
            collapsed: Collapsed::default(),
            selected: None,
            focus: Focus::List,
            toolbar: ToolbarItem::Search,
            preview: focus,
            preview_view: None,
            dialog: None,
            shown: PreviewGrid::default(),
            view: None,
            rows: Vec::new(),
            texts: Vec::new(),
            show_labels: list::show_labels(None),
            home: None,
            lines: list::Lines::default(),
            tops: vec![0.0],
            title: String::new(),
            stale: true,
            built_keep: None,
            clearable: false,
            rebuilds: 0,
            selected_key: None,
            initial: focus,
            streamed: None,
            quit_all: request == OverviewRequest::ConfirmQuitAll,
            paste_for: None,
            exempt: Vec::new(),
            menu: None,
            keys: KeyRouter::default(),
            terminals: HashMap::new(),
            seen_sent: HashMap::new(),
            dwell: None,
            typed: None,
            effects: vec![Effect::Send(ClientMsg::SubscribeOverview { on: true })],
            page: DEFAULT_PAGE,
            scroll_to_selected: false,
            selected_rect: None,
            list_offset: 0.0,
            homes: Vec::new(),
            window_mode: WindowMode::default(),
            row_presses: ClickCounter::default(),
            row_press: None,
            click_hold: None,
        };
        if focus.is_some() {
            s.effects
                .push(Effect::Send(ClientMsg::Preview { term: focus }));
        }
        s.set_bindings(bindings);
        s
    }

    /// Keeps the chords the preview does not type (the Overview's and
    /// Paste's) from the configured `bindings`; on open and on reload.
    pub(crate) fn set_bindings(&mut self, bindings: &[(Chord, Action)]) {
        self.exempt.clear();
        self.exempt.extend(
            bindings
                .iter()
                .filter(|(_, a)| matches!(a, Action::OpenOverview | Action::Paste))
                .cloned(),
        );
    }

    /// The terminal the keyboard types into: the previewed one while the
    /// keys are in the preview, else none (the list and filter take them).
    #[must_use]
    pub(crate) fn typing_target(&self) -> Option<TerminalId> {
        self.preview.filter(|_| self.focus == Focus::Preview)
    }

    /// The previewed terminal's screen: `own`, the window's copy when the
    /// terminal is in its workspace, else the streamed one. A window copy of
    /// a terminal outside the workspace is never passed (it would be stale).
    pub(crate) fn screen<'a>(&'a self, own: Option<&'a TermView>) -> Option<&'a TermView> {
        own.or(self.preview_view.as_ref())
    }

    /// Opened again while open: a Quit and End Everything request raises
    /// its list (once the view is in).
    pub(crate) fn request(&mut self, request: OverviewRequest) {
        if request == OverviewRequest::ConfirmQuitAll {
            self.quit_all = true;
            self.offer_quit_all();
        }
    }

    /// What closing sends: the subscription and the preview stop (the
    /// server keeps a window subscribed until it says so).
    pub(crate) fn closing() -> [ClientMsg; 2] {
        [
            ClientMsg::SubscribeOverview { on: false },
            ClientMsg::Preview { term: None },
        ]
    }

    /// What the overlay asks of a link that just became live: the window
    /// drops messages while it is not, so a subscribe (and preview) sent
    /// while connecting never reached the server.
    pub(crate) fn resubscribe(&self) -> Vec<ClientMsg> {
        let mut out = vec![ClientMsg::SubscribeOverview { on: true }];
        if let Some(term) = self.preview {
            out.push(ClientMsg::Preview { term: Some(term) });
        }
        out
    }

    /// Takes the window's workspace list, for the repository's workspace.
    pub(crate) fn set_homes(&mut self, homes: &[WorkspaceSummary]) {
        self.homes = homes.to_vec();
    }

    /// Takes the window mode (single window mode offers no Move to New
    /// Window, and Shift+Enter does nothing).
    pub(crate) fn set_window_mode(&mut self, mode: WindowMode) {
        self.window_mode = mode;
    }

    /// Whether this window offers Move to New Window.
    pub(super) fn opens_windows(&self) -> bool {
        crate::workspaces::opens_windows(self.window_mode)
    }

    /// Takes a new view from the server.
    pub(crate) fn set_view(&mut self, view: OverviewView) {
        self.terminals.clear();
        for w in &view.workspaces {
            let terms = w.tabs.iter().flat_map(|t| &t.terminals);
            for t in terms.chain(&w.scratch_terminal) {
                self.terminals.insert(t.view.id, t.view.clone());
            }
        }
        self.clearable = self.terminals.values().any(|t| {
            matches!(
                t.status,
                StatusView::Done | StatusView::Failed | StatusView::NewOutput
            )
        });
        self.show_labels = list::show_labels(Some(&view));
        self.view = Some(view);
        self.stale = true;
        self.offer_quit_all();
    }

    fn offer_quit_all(&mut self) {
        if self.quit_all
            && let Some(v) = &self.view
        {
            self.quit_all = false;
            self.dialog = Some(OverviewDialog::QuitAll {
                text: quit_all_text(v),
            });
        }
    }

    /// Something the rows depend on outside the view changed (Recently
    /// closed, the window's workspace): rebuild at the next refresh.
    pub(crate) fn invalidate(&mut self) {
        self.stale = true;
    }

    /// Rebuilds the rows if anything they depend on changed: `closed` is
    /// Recently closed, `mine` the workspace this window shows. Keeps the
    /// selection on its row and follows it with the preview. Waits while a
    /// click sequence holds the rows (see [`hold_rows`](Self::hold_rows)).
    /// Returns whether it rebuilt.
    pub(crate) fn refresh(&mut self, closed: &[SessionView], mine: Option<WorkspaceId>) -> bool {
        if !self.stale || self.click_hold.is_some() {
            return false;
        }
        self.stale = false;
        self.rebuilds += 1;
        let Some(view) = &self.view else {
            return true;
        };
        let here = mine
            .and_then(|id| view.workspaces.iter().find(|w| w.id == id))
            .and_then(|w| w.window);
        // A selected terminal whose status changed holds its place (under
        // its heading, or against the filter) until the selection leaves
        // it: the list never moves on by itself because looking at a row
        // cleared it. A changed grouping, filter or query never pins.
        let keep = match self.selected_key {
            Some(RowKey::Terminal(t)) if self.list == self.built => {
                // The pin the rows were last built with holds while the
                // selection stays on its terminal (a row's own status is
                // not the heading it was listed under); else the row's
                // status as shown now.
                self.built_keep.filter(|k| k.term == t).or_else(|| {
                    self.selected.and_then(|i| match self.rows.get(i) {
                        Some(Row::Terminal { status, .. }) => Some(Keep {
                            term: t,
                            status: *status,
                        }),
                        _ => None,
                    })
                })
            }
            _ => None,
        };
        if self.built != self.list {
            self.built.clone_from(&self.list);
        }
        self.built_keep = keep;
        self.rows = rows(view, closed, &self.list, &self.collapsed, here, keep);
        self.texts = list::texts(&self.rows, self.home.as_deref());
        list::row_tops(&self.texts, self.lines, &mut self.tops);

        let old = self.selected;
        let found = self
            .selected_key
            .and_then(|k| self.rows.iter().position(|r| key_of(r) == Some(k)));
        self.selected = match (found, old) {
            (Some(i), _) => Some(i),
            // Its row is gone: the nearest one at or after where it was.
            (None, Some(i)) => select_next(&self.rows, Some(i.min(self.rows.len())), 0),
            (None, None) => self.first_selection(),
        };
        if !self.rows.is_empty() {
            self.initial = None;
        }
        self.selected_key = self.selected.and_then(|i| key_of(&self.rows[i]));
        if let Some(m) = &self.menu
            && self.selected_key != Some(m.key)
        {
            self.menu = None;
        }
        self.follow_selection();
        true
    }

    /// Keeps the rows as they are for the click sequence of a press on a row
    /// at `now` (egui seconds): the list keeps its order between the
    /// presses of one double click.
    pub(super) fn hold_rows(&mut self, now: f64) {
        self.click_hold = Some(now);
    }

    /// Ends a click sequence's hold: the next refresh rebuilds what waited
    /// (a press elsewhere, a fold, a key, the window hidden).
    pub(crate) fn release_rows(&mut self) {
        self.click_hold = None;
    }

    /// Ends the hold once a press at `now` (egui seconds) could no longer
    /// continue its click sequence, and returns how long a rebuild that
    /// waits for it still waits.
    pub(crate) fn rows_held(&mut self, now: f64) -> Option<Duration> {
        let since = now - self.click_hold?;
        if since > MULTI_CLICK_SECS {
            self.click_hold = None;
            return None;
        }
        // Just past the window, so the press it ends could not have counted.
        let left = MULTI_CLICK_SECS - since + 0.001;
        self.stale
            .then(|| Duration::try_from_secs_f64(left).ok())
            .flatten()
    }

    /// The first selection: the window's focused terminal, else the first
    /// terminal, else the first selectable row.
    fn first_selection(&self) -> Option<usize> {
        let is_term = |r: &Row, want: Option<TerminalId>| matches!(r, Row::Terminal { id, .. } if want.is_none_or(|w| *id == w));
        self.initial
            .and_then(|t| self.rows.iter().position(|r| is_term(r, Some(t))))
            .or_else(|| self.rows.iter().position(|r| is_term(r, None)))
            .or_else(|| select_next(&self.rows, None, 1))
    }

    /// The rows as drawn.
    pub(crate) fn rows(&self) -> &[Row] {
        &self.rows
    }

    /// Each row's top in the list, then the list's height (see
    /// `list::row_tops`).
    #[cfg(test)]
    pub(crate) fn row_tops(&self) -> &[f32] {
        &self.tops
    }

    /// How many times the rows were rebuilt.
    #[cfg(test)]
    pub(crate) fn rebuilds(&self) -> u64 {
        self.rebuilds
    }

    /// Selects row `i` if it can be selected (terminals, workspaces, closed
    /// sessions).
    pub(crate) fn select(&mut self, i: usize) {
        let Some(key) = self.rows.get(i).and_then(key_of) else {
            return;
        };
        if self.menu.as_ref().is_some_and(|m| m.key != key) {
            self.menu = None;
        }
        if self.selected_key != Some(key) {
            if self.pinned_selected() {
                // The pinned row goes once the selection leaves it.
                self.stale = true;
            }
            // The pin goes with the selection, even if it comes back
            // before the rows are rebuilt.
            self.built_keep = None;
        }
        self.selected = Some(i);
        self.selected_key = Some(key);
        self.scroll_to_selected = true;
        self.follow_selection();
    }

    /// Whether the selected row is a terminal listed where it is only
    /// because it is selected: one the filter no longer matches, or under a
    /// heading that is no longer its status's.
    fn pinned_selected(&self) -> bool {
        let Some(&Row::Terminal { id, status, .. }) = self.selected.and_then(|i| self.rows.get(i))
        else {
            return false;
        };
        match self.list.group {
            GroupBy::Workspace => !self.list.filter.shows(status),
            GroupBy::Status => self
                .built_keep
                .is_some_and(|k| k.term == id && heading(k.status) != heading(status)),
        }
    }

    pub(super) fn move_selection(&mut self, delta: isize) {
        if let Some(i) = select_next(&self.rows, self.selected, delta) {
            self.select(i);
        }
    }

    /// Points the preview at the selected terminal row and tells the server
    /// which terminal it is, own or not: the server counts only the preview
    /// as looked at while the Overview covers the panes, and streams it
    /// unless one of this window's visible panes shows it. Updates of an own
    /// terminal go to the window's copy, which is the screen the preview
    /// reads for it (so an own terminal in a background tab shows live);
    /// [`streamed`](Self::streamed) tracks only other workspaces' terminals.
    fn follow_selection(&mut self) {
        let (preview, own) = match self.selected.and_then(|i| self.rows.get(i)) {
            Some(Row::Terminal { id, here, .. }) => (Some(*id), *here),
            _ => (None, false),
        };
        let changed = preview != self.preview;
        if changed {
            self.preview = preview;
            self.typed = None;
            // A release owed to the old preview must not reach the new one.
            self.keys.forget();
            self.shown.mark_stale();
        }
        self.title = self
            .selected
            .and_then(|i| self.texts.get(i))
            .filter(|_| preview.is_some())
            .map_or_else(String::new, |t| t.heading.clone());
        let stream = preview.filter(|_| !own);
        let restream = stream != self.streamed;
        if restream {
            if let Some(old) = self.streamed {
                self.effects.push(Effect::StreamStopped(old));
            }
            self.streamed = stream;
            self.preview_view = None;
        }
        if changed || restream {
            self.effects
                .push(Effect::Send(ClientMsg::Preview { term: preview }));
        }
    }

    /// Shows only the terminals `filter` matches.
    pub(crate) fn set_filter(&mut self, filter: StateFilter) {
        if filter != self.list.filter {
            self.list.filter = filter;
            self.show_label = list::show_label(filter);
            self.stale = true;
        }
    }

    /// The grouping, filter and search, for the window to keep while the
    /// overlay is closed.
    pub(crate) fn list_options(&self) -> ListOptions {
        self.list.clone()
    }

    /// The layout every window opens with: the grouping and the Quiet and
    /// Recently closed folds (the Show filter and the search stay with this
    /// window, see [`OverviewLayout`]).
    pub(crate) fn layout(&self) -> OverviewLayout {
        OverviewLayout {
            group: self.list.group.into(),
            quiet_folded: self.collapsed.quiet(),
            closed_folded: self.collapsed.closed(),
        }
    }

    /// Takes the remembered `layout`, as it opens.
    pub(crate) fn set_layout(&mut self, layout: OverviewLayout) {
        self.set_group(layout.group.into());
        self.collapsed = Collapsed::with_folds(layout.quiet_folded, layout.closed_folded);
        self.stale = true;
    }

    /// Groups the list by `g`. The filter is kept for the workspace view;
    /// the status view has no Show, so the keyboard leaves it.
    pub(crate) fn set_group(&mut self, g: GroupBy) {
        if g != self.list.group {
            self.list.group = g;
            self.stale = true;
        }
        if g == GroupBy::Status && self.toolbar == ToolbarItem::Show {
            self.toolbar = ToolbarItem::GroupBy;
        }
    }

    /// Searches for `q` (blank: everything).
    pub(crate) fn set_query(&mut self, q: String) {
        if q != self.list.query {
            self.list.query = q;
            self.stale = true;
        }
    }

    /// Whether Clear all has something to clear: some terminal in any
    /// workspace is Done, Failed or New output.
    pub(crate) fn clearable(&self) -> bool {
        self.clearable
    }

    /// Clear all: every terminal's Done, Failed and New output is marked
    /// seen (the server's `MarkAllSeen`); nothing when there is none.
    pub(crate) fn clear_all(&mut self) {
        if self.clearable {
            self.effects.push(Effect::Send(ClientMsg::MarkAllSeen));
        }
    }

    /// Sets the user's home folder, which rows show as `~`.
    pub(crate) fn set_home(&mut self, home: Option<String>) {
        if home != self.home {
            self.home = home;
            self.stale = true;
        }
    }

    /// Which rows take two lines, as the list's width and the
    /// `[overview] rows` setting say (see `list::lines`): the row tops
    /// follow when it changes.
    pub(super) fn set_lines(&mut self, lines: list::Lines) {
        if lines != self.lines {
            self.lines = lines;
            list::row_tops(&self.texts, lines, &mut self.tops);
        }
    }

    /// Folds or opens a workspace section.
    pub(crate) fn toggle_workspace(&mut self, id: WorkspaceId) {
        self.collapsed.toggle_workspace(id);
        self.stale = true;
    }

    /// Folds or opens Recently closed.
    pub(crate) fn toggle_closed(&mut self) {
        self.collapsed.toggle_closed();
        self.stale = true;
    }

    /// Folds or opens Quiet.
    pub(crate) fn toggle_quiet(&mut self) {
        self.collapsed.toggle_quiet();
        self.stale = true;
    }

    /// The effects waiting for the window.
    pub(crate) fn take_effects(&mut self) -> Vec<Effect> {
        std::mem::take(&mut self.effects)
    }

    /// Whether the server streams `term` to this overlay as its preview.
    #[cfg(test)]
    pub(crate) fn streams(&self, term: TerminalId) -> bool {
        self.streamed == Some(term)
    }

    /// The terminal the server streams as the preview.
    pub(crate) fn streamed(&self) -> Option<TerminalId> {
        self.streamed
    }

    /// Applies a streamed update to the preview's screen.
    pub(crate) fn apply_preview(&mut self, u: &TermUpdate) {
        self.preview_view
            .get_or_insert_with(TermView::default)
            .apply(u);
        self.shown.mark_stale();
    }

    /// `term`'s screen changed in the window: copy it again if previewed.
    pub(crate) fn screen_changed(&mut self, term: TerminalId) {
        if self.preview == Some(term) {
            self.shown.mark_stale();
        }
    }

    /// `MarkSeen` for the previewed terminal (see [`seen_to_send`]) once it
    /// has been on screen for [`SEEN_DWELL`] while the window has focus, or
    /// at once after a key or paste was typed into it. Selecting a row
    /// alone never clears its status, so walking the list (or a filter
    /// that the clearing would drain) marks nothing. `now` is injected.
    pub(crate) fn seen(&mut self, window_focused: bool, now: Instant) -> Vec<ClientMsg> {
        let looked_at = self.preview.filter(|_| window_focused);
        match looked_at {
            None => self.dwell = None,
            Some(t) if self.dwell.is_none_or(|(d, _)| d != t) => self.dwell = Some((t, now)),
            Some(_) => {}
        }
        let ready = looked_at.filter(|t| {
            self.typed == Some(*t)
                || self
                    .dwell
                    .is_some_and(|(_, since)| now.saturating_duration_since(since) >= SEEN_DWELL)
        });
        seen_to_send(
            window_focused,
            ready.as_slice(),
            &self.terminals,
            &mut self.seen_sent,
        )
    }

    /// How long until the preview's dwell is over, while one runs (the
    /// window repaints then, so [`seen`](Self::seen) runs without input).
    pub(crate) fn dwell_left(&self, now: Instant) -> Option<Duration> {
        let (_, since) = self.dwell?;
        SEEN_DWELL
            .checked_sub(now.saturating_duration_since(since))
            .filter(|d| !d.is_zero())
    }

    /// The open row menu's entries.
    #[cfg(test)]
    pub(crate) fn menu_actions(&self) -> Option<&[RowAction]> {
        self.menu.as_ref().map(|m| m.actions.as_slice())
    }

    /// Opens the selected row's menu (at `at` when asked with the mouse).
    pub(super) fn open_menu(&mut self, at: Option<Pos2>) {
        let (Some(row), Some(view)) = (self.selected.and_then(|i| self.rows.get(i)), &self.view)
        else {
            return;
        };
        let Some(key) = key_of(row) else { return };
        let actions = row_actions(row, view, &self.homes, self.window_mode);
        if actions.is_empty() {
            return;
        }
        let labels = actions
            .iter()
            .map(|a| list::action_label(*a, view))
            .collect();
        self.menu = Some(RowMenu {
            key,
            actions,
            labels,
            highlight: 0,
            at,
            fresh: true,
        });
    }

    /// Runs entry `i` of the open row menu, closing it.
    pub(super) fn run_menu_entry(&mut self, i: usize, has_workspace: bool) {
        if let Some(a) = self.menu.take().and_then(|m| m.actions.get(i).copied()) {
            self.choose(a, has_workspace);
        }
    }

    /// Carries out `action` on the selected row. `has_workspace` is false in
    /// a window that shows only the Overview.
    pub(crate) fn choose(&mut self, action: RowAction, has_workspace: bool) {
        let (Some(row), Some(view)) = (self.selected.and_then(|i| self.rows.get(i)), &self.view)
        else {
            return;
        };
        if let (RowAction::Restore | RowAction::Open, Row::Closed { session, .. }) = (action, row) {
            // The window's own reopen: it resolves the session's profile and
            // asks before running its last command again.
            self.dialog = Some(OverviewDialog::Reopen(*session));
            return;
        }
        for o in outcome(action, row, view, has_workspace, self.window_mode) {
            let effect = match o {
                Outcome::Send(m) => Effect::Send(m),
                Outcome::RevealWithToken(t) => Effect::Reveal(t),
                Outcome::RaiseWithToken(ws) => Effect::RaiseWorkspace(ws),
                Outcome::AttachHere(to) => Effect::AttachHere(to),
                Outcome::Launch(target) => Effect::Launch(target),
                Outcome::CloseOverlay => Effect::Close,
                Outcome::CloseWindow => Effect::CloseWindow,
                Outcome::Confirm { text, then } => {
                    self.dialog = Some(OverviewDialog::ConfirmEnd { text, then });
                    continue;
                }
                Outcome::RenameDialog(tab) => {
                    let title = view
                        .workspaces
                        .iter()
                        .flat_map(|w| &w.tabs)
                        .find(|t| t.id == tab)
                        .map_or_else(String::new, |t| t.title.clone());
                    self.dialog = Some(OverviewDialog::Rename { tab, title });
                    continue;
                }
                Outcome::RerunDialog(session) => {
                    self.dialog = Some(OverviewDialog::Reopen(session));
                    continue;
                }
            };
            self.effects.push(effect);
        }
    }
}
