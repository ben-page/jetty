//! Workspaces in the router: each window's workspace preferences, the list of
//! every workspace sent to every client, switching a window's workspace,
//! renaming, moving tabs and terminals between workspaces, and auto workspace
//! per repo (a window's workspace adopting its repo, new and reopened tabs
//! placed in their repo's workspace).
//!
//! Where a moved tab or terminal ends up for the user follows ADR-0028
//! ([`Router::deliver`]): it stays in view when its destination is this
//! window's, the window is told when another window shows it, and a detached
//! destination opens in a new window (window mode) or, when asked to follow,
//! replaces this window's workspace (switcher mode).
//!
//! Auto placement waits for the new tab's repo (ADR-0028): the tab is
//! created when the context service answers a probe for its folder, or after
//! [`PLACEMENT_WAIT`] in the window's workspace.

use std::time::{Duration, Instant};

use jetty_core::{
    ContextKey, Effect, Launch, SessionId, TabId, TerminalContext, TerminalId, WindowId,
    WorkspaceDest, WorkspaceId,
};
use jetty_protocol::{
    AttachTo, ClientPrefs, LaunchSpec, ServerMsg, WindowModeView, WorkspaceSummary, WorkspaceTarget,
};

use super::launch::launch_of;
use super::{Router, now_unix};
use crate::view::wire_path;

/// How long a new tab waits for its folder's repo before it is placed in its
/// window's workspace (ADR-0028).
const PLACEMENT_WAIT: Duration = Duration::from_millis(250);

/// A tab that waits for its folder's repo to choose its workspace.
pub(super) struct PendingTab {
    /// The window that asked for it.
    window: WindowId,
    /// The workspace that window showed: the fallback destination.
    workspace: WorkspaceId,
    /// The folder it starts in.
    cwd: Option<String>,
    /// What it runs.
    what: PendingWhat,
    /// When it is placed without a repo.
    deadline: Instant,
}

/// What a pending tab runs once placed.
pub(super) enum PendingWhat {
    /// A launch (`ClientMsg::Launch` with `NewTab`).
    Launch(Launch),
    /// A reopened session from Recently closed.
    Reopen {
        /// The session.
        session: SessionId,
        /// Whether its last command runs again.
        rerun: bool,
        /// The profile to start instead of a shell, if any.
        launch: Option<Launch>,
    },
}

/// The first terminal `fx` starts.
fn spawned(fx: &[Effect]) -> Option<TerminalId> {
    fx.iter().find_map(|e| match e {
        Effect::SpawnTerminal { id, .. } => Some(*id),
        _ => None,
    })
}

/// The model's destination for a wire target; `None` for a target from a
/// newer protocol.
fn dest_of(t: &WorkspaceTarget) -> Option<WorkspaceDest> {
    match t {
        WorkspaceTarget::Existing(id) => Some(WorkspaceDest::Existing((*id).into())),
        WorkspaceTarget::New => Some(WorkspaceDest::New),
        WorkspaceTarget::Repo => Some(WorkspaceDest::Repo),
        _ => None,
    }
}

/// Whether a move to `dest` follows it in switcher mode: "Move to
/// *repo* workspace" does; a move picked from a menu does not.
fn follows(dest: WorkspaceDest) -> bool {
    matches!(dest, WorkspaceDest::Repo)
}

/// What a launch that reattached workspace `name` says while `more` other
/// workspaces are still detached: closing a window detaches its workspace,
/// so they would otherwise pile up unseen.
fn reattach_notice(name: &str, more: usize) -> String {
    format!("Reattached {name} ({more} more detached)")
}

impl Router {
    /// Shows a workspace in window `w` as `AttachTo::Default` does: the most
    /// recently detached one, else a new one with `cwd` and `launch`. Returns
    /// the model's answer (`None` when `w` already shows one) and, when it
    /// reattached one while others are still detached, the notice to send `w`
    /// once it is registered.
    pub(super) fn attach_default(
        &mut self,
        w: WindowId,
        cwd: Option<String>,
        launch: Launch,
    ) -> Option<(WorkspaceId, Vec<Effect>, Option<String>)> {
        let before = self.model.detached_count();
        let (ws, fx) = self.model.attach_window_with(w, cwd, launch)?;
        let more = self.model.detached_count();
        let notice = (more < before && more > 0)
            .then(|| {
                self.model
                    .workspace(ws)
                    .map(|wk| reattach_notice(&wk.name, more))
            })
            .flatten();
        Some((ws, fx, notice))
    }

    /// Window `w`'s workspace preferences, as its client resolved them. When
    /// auto workspace per repo turns on, its workspace may adopt its repo now
    /// (the prefs may arrive after the context). With it on, adoption also
    /// follows every first context and change of repo
    /// ([`on_context`](Self::on_context)); prefs sent again with it still on
    /// adopt nothing.
    pub(super) fn set_prefs(&mut self, w: WindowId, p: ClientPrefs) {
        let Some(c) = self.clients.get_mut(&w) else {
            return;
        };
        let was_on = c.prefs.auto_workspace_per_repo;
        c.prefs = p;
        if !was_on && c.prefs.auto_workspace_per_repo {
            let ws = c.workspace;
            self.maybe_adopt(ws);
        }
    }

    /// Whether window `w` has auto workspace per repo on.
    pub(super) fn auto_on(&self, w: WindowId) -> bool {
        self.clients
            .get(&w)
            .is_some_and(|c| c.prefs.auto_workspace_per_repo)
    }

    /// Makes `ws` its only terminal's repo's workspace, when the window
    /// showing it has auto workspace per repo on (the model decides whether
    /// it can: one terminal, in a repo no workspace has yet; a workspace
    /// that has a repo follows its lone terminal into another).
    /// Called when auto turns on and whenever a terminal's repo changes,
    /// including a repo it entered after its first context.
    pub(super) fn maybe_adopt(&mut self, ws: WorkspaceId) {
        let shown = self.model.workspace(ws).and_then(|wk| wk.shown_in);
        if !shown.is_some_and(|w| self.auto_on(w)) {
            return;
        }
        let fx = self.model.adopt_repo(ws);
        self.apply(fx);
    }

    /// Reopens closed `session` for window `w` (showing `ws`): with auto
    /// workspace per repo on, placed by its folder's repo, else in `ws`.
    /// Returns the effects to apply now.
    pub(super) fn reopen_in(
        &mut self,
        w: WindowId,
        ws: WorkspaceId,
        session: SessionId,
        rerun: bool,
        launch: Option<Launch>,
    ) -> Vec<Effect> {
        if !self.auto_on(w) {
            return self.model.reopen_closed(ws, session, rerun, launch);
        }
        let Some(cwd) = self
            .model
            .recently_closed()
            .iter()
            .find(|r| r.id == session)
            .map(|r| r.cwd.clone())
        else {
            return Vec::new();
        };
        let what = PendingWhat::Reopen {
            session,
            rerun,
            launch,
        };
        self.request_tab(w, ws, cwd, what, None);
        Vec::new()
    }

    /// A new tab for window `w` (showing `ws`) in folder `cwd`, placed by its
    /// repo. With `known` (the context of the terminal `cwd` was taken
    /// from) or no folder it is placed at once; otherwise the context
    /// service is asked, and the tab waits for the answer
    /// ([`place_tab`](Self::place_tab)) or [`PLACEMENT_WAIT`]
    /// ([`expire_placements`](Self::expire_placements)).
    pub(super) fn request_tab(
        &mut self,
        w: WindowId,
        ws: WorkspaceId,
        cwd: Option<String>,
        what: PendingWhat,
        known: Option<TerminalContext>,
    ) {
        let p = PendingTab {
            window: w,
            workspace: ws,
            cwd,
            what,
            deadline: Instant::now() + PLACEMENT_WAIT,
        };
        let Some(cwd) = p.cwd.clone().filter(|_| known.is_none()) else {
            self.place_tab(p, known);
            return;
        };
        let id = self.next_probe;
        self.next_probe += 1;
        self.pending_tabs.insert(id, p);
        self.context.locate(ContextKey::Probe(id), cwd);
    }

    /// Creates pending tab `p` in the workspace of `ctx`'s repo (created
    /// when missing), else in the workspace its window showed (if that
    /// workspace is gone, the tab is dropped). The new terminal starts with
    /// `ctx`. A tab placed by its repo is then delivered to its window, if
    /// still attached (following in switcher mode).
    pub(super) fn place_tab(&mut self, p: PendingTab, ctx: Option<TerminalContext>) {
        if let PendingWhat::Reopen { session, .. } = &p.what
            && !self
                .model
                .recently_closed()
                .iter()
                .any(|r| r.id == *session)
        {
            // Reopened meanwhile (a second request for the same session).
            return;
        }
        let git = ctx.as_ref().and_then(|c| c.git.as_ref());
        let by_repo = git.is_some();
        let placed = match (git, p.what) {
            (Some(g), PendingWhat::Launch(launch)) => {
                Some(self.model.new_tab_in_repo(g, p.cwd, launch, now_unix()))
            }
            // `None` only for a session no longer in Recently closed, which the guard above returned for.
            (
                Some(g),
                PendingWhat::Reopen {
                    session,
                    rerun,
                    launch,
                },
            ) => self
                .model
                .reopen_closed_in_repo(g, session, rerun, launch, now_unix()),
            (None, what) if self.model.workspace(p.workspace).is_some() => {
                let fx = match what {
                    PendingWhat::Launch(launch) => {
                        self.model.new_tab_with(p.workspace, p.cwd, launch)
                    }
                    PendingWhat::Reopen {
                        session,
                        rerun,
                        launch,
                    } => self
                        .model
                        .reopen_closed(p.workspace, session, rerun, launch),
                };
                Some((p.workspace, fx))
            }
            (None, _) => {
                tracing::warn!(
                    window = p.window.get(),
                    workspace = p.workspace.get(),
                    "the workspace of a pending tab closed; tab not created"
                );
                return;
            }
        };
        let Some((dest, fx)) = placed else {
            return;
        };
        if let (Some(t), Some(ctx)) = (spawned(&fx), ctx) {
            self.model.set_context(t, ctx);
        }
        self.apply(fx);
        // Only a tab placed by its repo is followed. One that fell back to
        // the workspace it was asked from stays there: if the window left
        // that workspace meanwhile, it is not pulled back (no jumps).
        if by_repo && self.clients.contains_key(&p.window) {
            self.deliver(p.window, dest, true, None);
        }
    }

    /// Places every pending tab whose wait is over, without a repo.
    pub(super) fn expire_placements(&mut self) {
        let now = Instant::now();
        let mut due: Vec<u64> = self
            .pending_tabs
            .iter()
            .filter(|(_, p)| p.deadline <= now)
            .map(|(id, _)| *id)
            .collect();
        due.sort_unstable();
        for id in due {
            if let Some(p) = self.pending_tabs.remove(&id) {
                self.place_tab(p, None);
            }
        }
    }

    /// The earliest deadline of a pending tab.
    pub(super) fn next_placement(&self) -> Option<Instant> {
        self.pending_tabs.values().map(|p| p.deadline).min()
    }

    /// Every workspace, in id order, as the list clients show.
    fn summaries(&self) -> Vec<WorkspaceSummary> {
        self.model
            .workspaces()
            .map(|wk| {
                let mut s = WorkspaceSummary::default();
                s.id = wk.id.into();
                s.name.clone_from(&wk.name);
                s.shown = wk.shown_in.is_some();
                s.repo = wk.repo.as_ref().and_then(|r| wire_path(r.as_str()));
                s.tabs = u32::try_from(wk.tabs.len()).unwrap_or(u32::MAX);
                s
            })
            .collect()
    }

    /// Gives every client the workspace list when it differs from the one
    /// last sent.
    pub(super) fn publish_workspaces(&mut self) {
        let list = self.summaries();
        if list == self.sent_workspaces {
            return;
        }
        for c in self.clients.values() {
            c.link.out.workspaces(list.clone());
        }
        self.sent_workspaces = list;
    }

    /// Gives client `w` the current workspace list (a client that just
    /// attached gets it even when the list did not change).
    pub(super) fn give_workspaces(&mut self, w: WindowId) {
        self.publish_workspaces();
        if let Some(c) = self.clients.get(&w) {
            c.link.out.workspaces(self.sent_workspaces.clone());
        }
    }

    /// Shows workspace `to` in window `w`: a detached one replaces `w`'s
    /// workspace (which is detached), one shown in another window is swapped
    /// with `w`'s (ADR-0028), and `NewWorkspace` starts a new one with
    /// one tab running `launch` (its folder as for `Attach`), named as asked. `Default`, an
    /// unknown or closed workspace, and `w`'s own change nothing.
    pub(super) fn switch_workspace(
        &mut self,
        w: WindowId,
        to: &AttachTo,
        launch: Option<&LaunchSpec>,
    ) {
        let Some(cur) = self.clients.get(&w).map(|c| c.workspace) else {
            return;
        };
        let now = now_unix();
        let (other, fx) = match to {
            AttachTo::Workspace(id) => {
                let to = WorkspaceId::from(*id);
                let Some((swapped, fx)) = self.model.switch_window(w, to, now) else {
                    return;
                };
                self.set_client_workspace(w, to);
                if let Some(w2) = swapped {
                    self.set_client_workspace(w2, cur);
                }
                (swapped, fx)
            }
            AttachTo::NewWorkspace { cwd_from, name } => {
                let cwd = self.new_workspace_cwd(launch, *cwd_from);
                let launch = launch.map_or_default(launch_of);
                let Some((ws, fx)) = self.new_named_workspace(name.as_deref(), |m| {
                    m.switch_window_to_new(w, cwd, launch, now)
                }) else {
                    return;
                };
                self.set_client_workspace(w, ws);
                (None, fx)
            }
            _ => return,
        };
        // A drop from either window named a tab of the workspace it showed.
        self.cancel_drop_from(w);
        if let Some(w2) = other {
            self.cancel_drop_from(w2);
        }
        // Without a swap `w`'s former terminals go unobserved: note their
        // folders now, as `detach` does.
        if other.is_none() {
            let terms = self.clients.get(&w).map_or_default(|c| c.terms.clone());
            self.observe_cwds(&terms);
        }
        self.apply(fx);
    }

    /// Records that client `w` now shows workspace `ws`.
    fn set_client_workspace(&mut self, w: WindowId, ws: WorkspaceId) {
        if let Some(c) = self.clients.get_mut(&w) {
            c.workspace = ws;
        }
    }

    /// Names workspace `ws` (any workspace, shown or not, as the switcher
    /// list offers them). An empty name changes nothing.
    pub(super) fn rename_workspace(&mut self, ws: WorkspaceId, name: String) {
        let fx = self.model.rename_workspace(ws, name);
        self.apply(fx);
    }

    /// Moves `tab`, in whichever workspace holds it (a window's own, or any
    /// from the Overview), to `to`, then delivers it to requester `w`. An
    /// unknown tab, its workspace's only tab, or a destination that
    /// is its own workspace changes nothing.
    pub(super) fn move_tab(&mut self, w: WindowId, tab: TabId, to: &WorkspaceTarget) {
        let (Some(ws), Some(dest)) = (self.model.workspace_of_tab(tab), dest_of(to)) else {
            return;
        };
        let terms = self
            .model
            .workspace(ws)
            .and_then(|wk| wk.tabs.iter().find(|t| t.id == tab))
            .map_or_default(|t| t.layout.terminals());
        if terms.is_empty() {
            return;
        }
        let Some((to, fx)) = self.model.move_tab_to(ws, tab, dest, now_unix()) else {
            return;
        };
        // They may go out of view: note their folders now.
        self.observe_cwds(&terms);
        self.apply(fx);
        self.deliver(w, to, follows(dest), None);
    }

    /// Moves live terminal `t`, in whichever workspace holds it, to
    /// `to` (alone in its tab, the tab goes; from a split, it becomes a new
    /// tab), then delivers it to requester `w`. The scratch terminal,
    /// its workspace's only terminal, or a destination that is its own
    /// workspace changes nothing.
    pub(super) fn move_terminal(&mut self, w: WindowId, t: TerminalId, to: &WorkspaceTarget) {
        let Some(dest) = dest_of(to) else {
            return;
        };
        if !self.terms.contains_key(&t) {
            return;
        }
        let Some((to, fx)) = self.model.move_terminal_to_workspace(t, dest, now_unix()) else {
            return;
        };
        // It may go out of view: note its folder now.
        self.observe_cwds(&[t]);
        self.apply(fx);
        self.deliver(w, to, follows(dest), None);
    }

    /// Where something connection `w` moved, placed or revealed into
    /// workspace `dest` is seen (ADR-0028). Shown in `w`: nothing
    /// more. Shown in another window: `w` gets a notice. Detached: in window
    /// mode `w` is told to open a window for it ([`open_window`](Self::open_window),
    /// raised with `activation_token`); in switcher and single window mode `w`
    /// switches to it when `follow` (auto placement, "Move to *repo*
    /// workspace", a reveal), else it stays detached in the switcher list (a
    /// move picked from a menu). An empty window counts as in switcher
    /// mode (it shows the workspace in place) or single, the tray as in window
    /// mode ([`delivery_mode`](Self::delivery_mode)).
    pub(super) fn deliver(
        &mut self,
        w: WindowId,
        dest: WorkspaceId,
        follow: bool,
        activation_token: Option<String>,
    ) {
        let Some(wk) = self.model.workspace(dest) else {
            return;
        };
        match wk.shown_in {
            Some(shown) if shown == w => {}
            Some(_) => {
                let text = format!("Moved to {}, open in another window.", wk.name);
                self.send(w, ServerMsg::Notice { text });
            }
            None => match self.delivery_mode(w) {
                Some(WindowModeView::Window) => self.open_window(w, dest, activation_token),
                Some(mode) if mode.switches() && follow => self.show_in_place(w, dest),
                _ => {}
            },
        }
    }

    /// Tells connection `w` to open a window on detached workspace `dest`:
    /// the only place the server sends `OpenWindow`, so single window mode
    /// (ADR-0031) holds for every path. From the tray while any window is in
    /// single window mode, the window used most recently
    /// ([`last_focused_window`](Self::last_focused_window)) shows it in place
    /// instead and is then raised with `activation_token`; with no window
    /// open, the tray still opens one. A window (or empty window) in single
    /// window mode is told nothing: `dest` stays detached.
    pub(super) fn open_window(
        &mut self,
        w: WindowId,
        dest: WorkspaceId,
        activation_token: Option<String>,
    ) {
        if self.is_tray(w)
            && self.any_single_window()
            && let Some(target) = self.last_focused_window()
        {
            // The view goes out (coalesced) before the `Raise` queued below.
            self.show_in_place(target, dest);
            self.send(target, ServerMsg::Raise { activation_token });
            return;
        }
        if self.delivery_mode(w) == Some(WindowModeView::Single) {
            return;
        }
        self.send(
            w,
            ServerMsg::OpenWindow {
                workspace: dest.into(),
            },
        );
    }

    /// Window `w` shows detached workspace `dest` in place: a window
    /// switches to it, an empty window attaches it.
    fn show_in_place(&mut self, w: WindowId, dest: WorkspaceId) {
        self.show_here(w, &AttachTo::Workspace(dest.into()), None);
    }

    /// Window `w` shows `to` (a workspace, or a new one whose tab runs
    /// `launch`) in place: a window switches to it, an empty window attaches
    /// it.
    pub(super) fn show_here(&mut self, w: WindowId, to: &AttachTo, launch: Option<&LaunchSpec>) {
        if self.clients.contains_key(&w) {
            self.switch_workspace(w, to, launch);
        } else {
            self.attach_empty_window(w, to, launch);
        }
    }
}
