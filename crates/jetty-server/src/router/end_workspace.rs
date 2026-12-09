//! Ending a whole workspace from any window (`EndWorkspace`, spec §5.2).

use jetty_core::{WindowId, WorkspaceId};
use jetty_protocol::{AttachTo, WindowModeView};

use super::{Router, now_unix};

impl Router {
    /// `EndWorkspace` from connection `w` (D1, D2): notes the terminals' folders ([`observe_cwds`]), switches a
    /// switcher-mode window showing it to the most recently detached other workspace (with none, the window
    /// closes), then applies `Model::end_workspace`. A window-mode window showing it closes. Unknown ids do
    /// nothing.
    ///
    /// [`observe_cwds`]: Router::observe_cwds
    pub(super) fn end_workspace(&mut self, w: WindowId, ws: WorkspaceId) {
        let Some(wk) = self.model.workspace(ws) else {
            return;
        };
        let terms = wk.terminals();
        let shown_in = wk.shown_in;
        tracing::info!(
            window = w.get(),
            workspace = ws.get(),
            "end workspace requested"
        );
        self.observe_cwds(&terms);
        let switcher = shown_in.is_some_and(|sw| {
            self.clients
                .get(&sw)
                .is_some_and(|c| c.prefs.window_mode == WindowModeView::Switcher)
        });
        if let (Some(sw), true) = (shown_in, switcher)
            && let Some(to) = self
                .model
                .detached()
                .iter()
                .rev()
                .find(|d| **d != ws)
                .copied()
        {
            // The window leaves `ws` (now detached) and shows `to`.
            self.switch_workspace(sw, &AttachTo::Workspace(to.into()), None);
        }
        let fx = self.model.end_workspace(ws, now_unix());
        self.apply(fx);
    }
}
