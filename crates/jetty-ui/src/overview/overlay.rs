//! The overlay's state: the cached rows, selection, filter, keyboard focus,
//! the previewed terminal, the row menu, and what the window must do
//! ([`Effect`]s and an [`OverviewDialog`]).
//!
//! Logic only, tested without a window: the window feeds it views, events
//! and screen updates, draws it (`draw`) and carries out its effects. Rows
//! are rebuilt when the view, the filter, the folds or the window's inputs
//! (Recently closed, its workspace) change, never per frame.

use std::collections::HashMap;

use egui::Pos2;
use jetty_config::{Action, Chord};
use jetty_protocol::{
    AttachTo, ClientMsg, OverviewRequest, OverviewView, SessionId, SessionView, StatusView,
    TermUpdate, TerminalId, TerminalView, WorkspaceId,
};

use super::actions::{Outcome, RowAction, outcome, quit_all_text, row_actions};
use super::dialogs::OverviewDialog;
use super::list::{self, RowText};
use super::model::{Collapsed, Row, StateFilter, rows, select_next};
use super::preview::PreviewGrid;
use crate::app::WindowTarget;
use crate::input_router::KeyRouter;
use crate::status::seen_to_send;
use crate::term_view::TermView;

/// Where the overlay's keys go.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Focus {
    /// The rows: arrows select, Enter opens.
    #[default]
    List,
    /// The filter chips: Left and Right pick one.
    Filter,
    /// The preview: keys are typed into the previewed terminal.
    Preview,
}

impl Focus {
    /// The next one in Ctrl+Tab order: List, Filter, Preview, List.
    #[must_use]
    pub fn next(self) -> Self {
        match self {
            Self::List => Self::Filter,
            Self::Filter => Self::Preview,
            Self::Preview => Self::List,
        }
    }

    /// The previous one (Ctrl+Shift+Tab).
    #[must_use]
    pub fn prev(self) -> Self {
        match self {
            Self::List => Self::Preview,
            Self::Filter => Self::List,
            Self::Preview => Self::Filter,
        }
    }
}

/// The filter chips, in order.
pub(super) const CHIPS: [StateFilter; 7] = [
    StateFilter::All,
    StateFilter::Only(StatusView::NeedsYou),
    StateFilter::Only(StatusView::Failed),
    StateFilter::Only(StatusView::Done),
    StateFilter::Only(StatusView::Working),
    StateFilter::Only(StatusView::GoneQuiet),
    StateFilter::Only(StatusView::NewOutput),
];

/// Rows a page key moves before the list has been drawn.
const DEFAULT_PAGE: usize = 10;

/// Something the window does for the overlay.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Effect {
    /// Send this message.
    Send(ClientMsg),
    /// Close the overlay.
    Close,
    /// Run this shortcut action (the Overview's own binding: one owner, R15).
    RunAction(Action),
    /// Ask for the clipboard; its text arrives as a paste for the preview.
    RequestPaste,
    /// Show this notice.
    Notice(String),
    /// Raise the window showing this terminal (Task 15: with an activation token).
    Reveal(TerminalId),
    /// Attach this window, which has no workspace, to this one (Task 15).
    AttachHere(AttachTo),
    /// Open a window for this target.
    Launch(WindowTarget),
    /// Close this window, which has no workspace (Task 15).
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
    /// The Overview's preview screen (R16).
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

/// What identifies a selectable row across rebuilds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RowKey {
    Terminal(TerminalId),
    Workspace(WorkspaceId),
    Closed(SessionId),
    ClosedHeader,
}

fn key_of(r: &Row) -> Option<RowKey> {
    match r {
        Row::Terminal { id, .. } => Some(RowKey::Terminal(*id)),
        Row::Workspace { id, .. } => Some(RowKey::Workspace(*id)),
        Row::Closed { session, .. } => Some(RowKey::Closed(*session)),
        Row::ClosedHeader { .. } => Some(RowKey::ClosedHeader),
        Row::Notice { .. } | Row::Group { .. } => None,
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
// The public fields are the brief's interface; the rest is cached derived state.
#[allow(clippy::struct_excessive_bools)]
pub(crate) struct OverviewState {
    /// Which terminals the list shows.
    pub(crate) filter: StateFilter,
    /// What the user folded.
    pub(crate) collapsed: Collapsed,
    /// The selected row's index in the rows.
    pub(crate) selected: Option<usize>,
    /// Where the keys go.
    pub(crate) focus: Focus,
    /// The terminal the preview shows (the selected terminal row's).
    pub(crate) preview: Option<TerminalId>,
    /// The previewed terminal's screen as the server streams it, for a
    /// terminal outside this window's workspace (R16).
    pub(crate) preview_view: Option<TermView>,
    /// A dialog for the window to show.
    pub(crate) dialog: Option<OverviewDialog>,
    /// The part of the previewed grid the window draws.
    pub(crate) shown: PreviewGrid,

    view: Option<OverviewView>,
    rows: Vec<Row>,
    pub(super) texts: Vec<RowText>,
    /// The chips' labels with their counts, rebuilt with the view.
    pub(super) chip_labels: Vec<String>,
    /// The preview's heading, rebuilt when the preview or rows change.
    pub(super) title: String,
    stale: bool,
    rebuilds: u64,
    selected_key: Option<RowKey>,
    /// The terminal to select first (the window's focused one).
    initial: Option<TerminalId>,
    /// The terminal the server was last asked to stream (`Preview`).
    streamed: Option<TerminalId>,
    /// A Quit and End Everything list waits for the view.
    quit_all: bool,
    /// The terminal a requested paste is for (the preview when asked).
    pub(super) paste_for: Option<TerminalId>,
    /// The configured chords the preview does not type: the Overview's and
    /// Paste's (R15), kept from the bindings.
    pub(super) exempt: Vec<(Chord, Action)>,
    pub(super) menu: Option<RowMenu>,
    pub(super) keys: KeyRouter,
    /// Every terminal's status from the view, for marking the preview seen.
    terminals: HashMap<TerminalId, TerminalView>,
    seen_sent: HashMap<TerminalId, StatusView>,
    pub(super) effects: Vec<Effect>,
    /// Rows a page key moves (the list's visible rows, set when drawn).
    pub(super) page: usize,
    /// The selection moved: the list scrolls it into view when drawn.
    pub(super) scroll_to_selected: bool,
    /// Where the selected row was drawn (the row menu opens beside it).
    pub(super) selected_rect: Option<egui::Rect>,
    /// The list's scroll offset when last drawn.
    pub(super) list_offset: f32,
}

impl OverviewState {
    /// The overlay as it opens for `request`, with `focus` (the window's
    /// focused terminal) to select once the rows arrive and the configured
    /// `bindings`. Its first effect subscribes to the Overview.
    pub(crate) fn new(
        request: OverviewRequest,
        focus: Option<TerminalId>,
        bindings: &[(Chord, Action)],
    ) -> Self {
        let mut s = Self {
            filter: StateFilter::All,
            collapsed: Collapsed::default(),
            selected: None,
            focus: Focus::List,
            preview: None,
            preview_view: None,
            dialog: None,
            shown: PreviewGrid::default(),
            view: None,
            rows: Vec::new(),
            texts: Vec::new(),
            chip_labels: list::chip_labels(None),
            title: String::new(),
            stale: true,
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
            effects: vec![Effect::Send(ClientMsg::SubscribeOverview { on: true })],
            page: DEFAULT_PAGE,
            scroll_to_selected: false,
            selected_rect: None,
            list_offset: 0.0,
        };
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

    /// Takes a new view from the server.
    pub(crate) fn set_view(&mut self, view: OverviewView) {
        self.terminals.clear();
        for w in &view.workspaces {
            let terms = w.tabs.iter().flat_map(|t| &t.terminals);
            for t in terms.chain(&w.scratch_terminal) {
                self.terminals.insert(t.view.id, t.view.clone());
            }
        }
        self.chip_labels = list::chip_labels(Some(&view));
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
    /// selection on its row and follows it with the preview. Returns whether
    /// it rebuilt.
    pub(crate) fn refresh(&mut self, closed: &[SessionView], mine: Option<WorkspaceId>) -> bool {
        if !self.stale {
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
        self.rows = rows(view, closed, self.filter, &self.collapsed, here);
        self.texts = list::texts(&self.rows);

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
        self.selected = Some(i);
        self.selected_key = Some(key);
        self.scroll_to_selected = true;
        self.follow_selection();
    }

    pub(super) fn move_selection(&mut self, delta: isize) {
        if let Some(i) = select_next(&self.rows, self.selected, delta) {
            self.select(i);
        }
    }

    /// Points the preview at the selected terminal row and tells the server
    /// what to stream: nothing for this window's own terminals, whose
    /// screens it has.
    fn follow_selection(&mut self) {
        let (preview, own) = match self.selected.and_then(|i| self.rows.get(i)) {
            Some(Row::Terminal { id, here, .. }) => (Some(*id), *here),
            _ => (None, false),
        };
        if preview != self.preview {
            self.preview = preview;
            self.shown.mark_stale();
        }
        self.title = self
            .selected
            .and_then(|i| self.texts.get(i))
            .filter(|_| preview.is_some())
            .map_or_else(String::new, |t| t.heading.clone());
        let stream = preview.filter(|_| !own);
        if stream != self.streamed {
            if let Some(old) = self.streamed {
                self.effects.push(Effect::StreamStopped(old));
            }
            self.streamed = stream;
            self.preview_view = None;
            self.effects
                .push(Effect::Send(ClientMsg::Preview { term: stream }));
        }
    }

    /// Shows only the terminals `filter` matches.
    pub(crate) fn set_filter(&mut self, filter: StateFilter) {
        if filter != self.filter {
            self.filter = filter;
            self.stale = true;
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

    /// `MarkSeen` for the previewed terminal while the window has focus
    /// (see [`seen_to_send`]).
    pub(crate) fn seen(&mut self, window_focused: bool) -> Vec<ClientMsg> {
        seen_to_send(
            window_focused,
            self.preview.as_slice(),
            &self.terminals,
            &mut self.seen_sent,
        )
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
        let actions = row_actions(row, view);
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
        for o in outcome(action, row, view, has_workspace) {
            let effect = match o {
                Outcome::Send(m) => Effect::Send(m),
                Outcome::RevealWithToken(t) => Effect::Reveal(t),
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
