//! Layout commands that read a folder before the model changes the layout: a
//! new tab, a split and the Scratch Terminal. The model changes that need
//! nothing from the OS (focus, tab order, ratios, promotion) go straight to it
//! from [`Router::command`].

use jetty_core::{Effect, SplitDir, TerminalId, WorkspaceId};

use super::Router;

impl Router {
    /// A new tab in `ws`, in the folder of `cwd_from` when it has one.
    pub(super) fn new_tab(
        &mut self,
        ws: WorkspaceId,
        cwd_from: Option<jetty_protocol::TerminalId>,
    ) -> Vec<Effect> {
        let cwd = cwd_from.and_then(|t| self.known_cwd(t.into()));
        self.model.new_tab(ws, cwd)
    }

    /// Splits terminal `t` of `ws`.
    pub(super) fn split(&mut self, ws: WorkspaceId, t: TerminalId, dir: SplitDir) -> Vec<Effect> {
        // Only asked of the OS when the shell reported no folder.
        let live = self
            .model
            .terminal(t)
            .is_some_and(|i| !i.cwd.is_reported())
            .then(|| self.io_cwd(t))
            .flatten();
        self.model.split(ws, t, dir, live)
    }

    /// Shows or hides `ws`'s Scratch Terminal, started in the active tab's
    /// focused terminal's folder.
    pub(super) fn toggle_scratch(&mut self, ws: WorkspaceId) -> Vec<Effect> {
        // Only asked of the OS when the shell reported no folder.
        let live = self
            .model
            .workspace(ws)
            .and_then(|wk| wk.tabs.get(wk.active_tab))
            .map(|tab| tab.focused)
            .filter(|t| {
                self.model
                    .terminal(*t)
                    .is_some_and(|i| !i.cwd.is_reported())
            })
            .and_then(|t| self.io_cwd(t));
        self.model.toggle_scratch(ws, live)
    }
}
