//! Workspaces in the router: each window's workspace preferences, the list of
//! every workspace sent to every client, switching a window's workspace,
//! renaming, and moving tabs and terminals between workspaces.
//!
//! Where a moved tab or terminal ends up for the user follows plan decision
//! D6 ([`Router::deliver`]): it stays in view when its destination is this
//! window's, the window is told when another window shows it, and a detached
//! destination opens in a new window (window mode) or, when asked to follow,
//! replaces this window's workspace (switcher mode).

use jetty_core::{TabId, TerminalId, WindowId, WorkspaceDest, WorkspaceId};
use jetty_protocol::{
    AttachTo, ClientPrefs, LaunchSpec, ServerMsg, WindowModeView, WorkspaceSummary, WorkspaceTarget,
};

use super::launch::launch_of;
use super::{Router, now_unix};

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

impl Router {
    /// Window `w`'s workspace preferences, as its client resolved them.
    pub(super) fn set_prefs(&mut self, w: WindowId, p: ClientPrefs) {
        if let Some(c) = self.clients.get_mut(&w) {
            c.prefs = p;
        }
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
                s.repo = wk.repo.as_ref().map(|r| r.as_str().to_owned());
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
    /// with `w`'s (plan decision D5), and `NewWorkspace` starts a new one with
    /// one tab running `launch` (its folder as for `Attach`). `Default`, an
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
            AttachTo::NewWorkspace { cwd_from } => {
                let cwd = self.new_workspace_cwd(launch, *cwd_from);
                let launch = launch.map_or_default(launch_of);
                let Some((ws, fx)) = self.model.switch_window_to_new(w, cwd, launch, now) else {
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

    /// Moves `tab` of window `w`'s workspace to `to`, then delivers it (D6).
    /// A tab of another workspace, the only tab, or a destination that is
    /// `w`'s workspace changes nothing.
    pub(super) fn move_tab(&mut self, w: WindowId, tab: TabId, to: &WorkspaceTarget) {
        let (Some(ws), Some(dest)) = (self.clients.get(&w).map(|c| c.workspace), dest_of(to))
        else {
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
        self.deliver(w, to, false);
    }

    /// Moves terminal `t`, which window `w`'s workspace contains, to `to`
    /// (alone in its tab, the tab goes; from a split, it becomes a new tab),
    /// then delivers it (D6). Another window's terminal, the scratch
    /// terminal, the workspace's only terminal, or a destination that is
    /// `w`'s workspace changes nothing.
    pub(super) fn move_terminal(&mut self, w: WindowId, t: TerminalId, to: &WorkspaceTarget) {
        let Some(dest) = dest_of(to) else {
            return;
        };
        if self.owned(w, t).is_none() {
            return;
        }
        let Some((to, fx)) = self.model.move_terminal_to_workspace(t, dest, now_unix()) else {
            return;
        };
        // It may go out of view: note its folder now.
        self.observe_cwds(&[t]);
        self.apply(fx);
        self.deliver(w, to, false);
    }

    /// Where something window `w` moved or placed into workspace `dest` is
    /// seen (plan decision D6). Shown in `w`: nothing more. Shown in another
    /// window: `w` gets a notice. Detached: in window mode `w` is told to
    /// open a window for it; in switcher mode `w` switches to it when
    /// `follow` (auto placement, "Move to *repo* workspace"), else it stays
    /// detached in the switcher list.
    pub(super) fn deliver(&mut self, w: WindowId, dest: WorkspaceId, follow: bool) {
        let Some(wk) = self.model.workspace(dest) else {
            return;
        };
        match wk.shown_in {
            Some(shown) if shown == w => {}
            Some(_) => {
                let text = format!("Moved to {}, open in another window.", wk.name);
                self.send(w, ServerMsg::Notice { text });
            }
            None => {
                let mode = self.clients.get(&w).map(|c| c.prefs.window_mode);
                match mode {
                    Some(WindowModeView::Window) => self.send(
                        w,
                        ServerMsg::OpenWindow {
                            workspace: dest.into(),
                        },
                    ),
                    Some(WindowModeView::Switcher) if follow => {
                        self.switch_workspace(w, &AttachTo::Workspace(dest.into()), None);
                    }
                    _ => {}
                }
            }
        }
    }
}
