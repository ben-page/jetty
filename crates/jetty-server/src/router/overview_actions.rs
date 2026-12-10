//! What the Overview (in a window, an empty window or the tray) asks of the
//! router: revealing a terminal and raising the window that shows it,
//! raising a workspace's window without changing it, opening the Overview in
//! a window, attention, row actions resolved by id rather than by the
//! requester's workspace, reopening a closed session, and what the tray
//! helper found on the desktop.

use jetty_core::{Attention, Launch, SessionId, TerminalId, WindowId, WorkspaceId};
use jetty_protocol::{AttentionView, ClientMsg, DesktopServicesView, OverviewRequest, ServerMsg};

use super::{Router, now_unix};

/// Whether `msg` is a row action: it names its tab or terminal by id, so it
/// applies wherever that tab or terminal is ([`Router::row_action`]).
pub(super) fn is_row_action(msg: &ClientMsg) -> bool {
    matches!(
        msg,
        ClientMsg::RenameTab { .. }
            | ClientMsg::CloseTab { .. }
            | ClientMsg::CloseTerminal { .. }
            | ClientMsg::MoveTabToNewWindow { .. }
            | ClientMsg::MoveTabToWorkspace { .. }
            | ClientMsg::MoveTerminalToWorkspace { .. }
            | ClientMsg::MoveTerminalToNewWindow { .. }
    )
}

impl Router {
    /// Brings terminal `t` to the front for connection `w`: its tab is
    /// selected and focused (or its scratch shown). Shown in `w`: nothing
    /// more. Shown in another window: that window gets its view, then
    /// `Raise` with `activation_token`. Detached: delivered to `w` as if it
    /// followed it: a window in window mode is told to open one, one
    /// in switcher or single window mode switches to it, an empty window
    /// shows it in place, the tray is told to open a window (while a window
    /// is in single window mode, the window used most recently shows it and
    /// is raised with `activation_token`; see [`deliver`](Self::deliver)).
    pub(super) fn reveal(&mut self, w: WindowId, t: TerminalId, activation_token: Option<String>) {
        let Some((ws, fx)) = self.model.reveal(t) else {
            return;
        };
        // The view goes out (coalesced) before the `Raise` queued below.
        self.apply(fx);
        match self.model.workspace(ws).and_then(|wk| wk.shown_in) {
            Some(shown) if shown == w => {}
            Some(shown) => self.send(shown, ServerMsg::Raise { activation_token }),
            None => self.deliver(w, ws, true, activation_token),
        }
    }

    /// Brings workspace `ws`'s window to the front for connection `w`,
    /// changing nothing in the workspace (its tab, focused pane and scratch
    /// terminal stay). Shown in `w`: nothing. Shown in another window: that
    /// window gets `Raise` with `activation_token`. Detached: delivered to
    /// `w` as [`reveal`](Self::reveal) delivers one. Unknown: nothing.
    pub(super) fn raise_workspace(
        &mut self,
        w: WindowId,
        ws: WorkspaceId,
        activation_token: Option<String>,
    ) {
        let Some(wk) = self.model.workspace(ws) else {
            return;
        };
        match wk.shown_in {
            Some(shown) if shown == w => {}
            Some(shown) => self.send(shown, ServerMsg::Raise { activation_token }),
            None => self.deliver(w, ws, true, activation_token),
        }
    }

    /// Opens the Overview for `request`: in the most recently focused
    /// window, raised first with `activation_token`; with no window open,
    /// requester `w` is told to open one for it.
    pub(super) fn show_overview(
        &mut self,
        w: WindowId,
        activation_token: Option<String>,
        request: OverviewRequest,
    ) {
        match self.last_focused_window() {
            Some(target) => {
                self.send(target, ServerMsg::Raise { activation_token });
                self.send(target, ServerMsg::OverviewRequest(request));
            }
            None => self.send(w, ServerMsg::OpenOverview { request }),
        }
    }

    /// Sets how much terminal `t` may interrupt the user. A value from a
    /// newer protocol is ignored.
    pub(super) fn set_attention(&mut self, t: TerminalId, attention: AttentionView) {
        let a = match attention {
            AttentionView::Normal => Attention::Normal,
            AttentionView::Muted => Attention::Muted,
            AttentionView::Watched => Attention::Watched,
            _ => return,
        };
        let fx = self.model.set_attention(t, a);
        self.apply(fx);
    }

    /// A row action ([`is_row_action`]) from connection `w`: the tab or
    /// terminal is looked up by id in whichever workspace holds it. A move
    /// is then delivered to `w` ([`deliver`](Self::deliver)); "Move Tab to
    /// New Window" tells `w` to open the window. An unknown id changes
    /// nothing.
    pub(super) fn row_action(&mut self, w: WindowId, msg: ClientMsg) {
        let now = now_unix();
        let fx = match msg {
            ClientMsg::RenameTab { tab, title } => {
                let tab = tab.into();
                let Some(ws) = self.model.workspace_of_tab(tab) else {
                    return;
                };
                self.model.rename_tab(ws, tab, title)
            }
            ClientMsg::CloseTab { tab } => {
                let tab = tab.into();
                let Some(ws) = self.model.workspace_of_tab(tab) else {
                    return;
                };
                let ts = self
                    .model
                    .workspace(ws)
                    .and_then(|wk| wk.tabs.iter().find(|t| t.id == tab))
                    .map_or_default(|t| t.layout.terminals());
                self.observe_cwds(&ts);
                self.record_scratch_cwd_if_emptied(ws, |t| t.id == tab);
                self.model.close_tab(ws, tab, now)
            }
            ClientMsg::CloseTerminal { term } => {
                let t = term.into();
                let ws = self.model.workspace_of(t);
                let Some(ws) = ws.filter(|_| self.terms.contains_key(&t)) else {
                    return;
                };
                self.observe_cwds(&[t]);
                self.record_scratch_cwd_if_emptied(ws, |tab| tab.layout.terminals() == [t]);
                self.model.close_terminal(t, now)
            }
            ClientMsg::MoveTabToNewWindow { tab } => {
                self.move_tab_to_new_window(w, tab.into());
                return;
            }
            ClientMsg::MoveTabToWorkspace { tab, to } => {
                self.move_tab(w, tab.into(), &to);
                return;
            }
            ClientMsg::MoveTerminalToWorkspace { term, to } => {
                self.move_terminal(w, term.into(), &to);
                return;
            }
            ClientMsg::MoveTerminalToNewWindow { term } => {
                self.move_terminal_to_new_window(w, term.into());
                return;
            }
            _ => return,
        };
        self.apply(fx);
    }

    /// Reopens closed `session` as the only tab of a new detached workspace
    /// (from the Overview of an empty window or the tray), then delivers it
    /// to `w` as if it followed it: an empty window shows it in place, the
    /// tray is told to open a window (or, while a window is in single window
    /// mode, the window used most recently shows it).
    pub(super) fn reopen_detached(
        &mut self,
        w: WindowId,
        session: SessionId,
        rerun: bool,
        launch: Option<Launch>,
    ) {
        let Some((ws, fx)) = self
            .model
            .reopen_closed_detached(session, rerun, launch, now_unix())
        else {
            return;
        };
        self.apply(fx);
        self.deliver(w, ws, true, None);
    }

    /// The tray helper's report: stored for the Overview. A `hint` (already
    /// de-duplicated by the helper) goes as one notice to the most recently
    /// focused window, or is held for the next window that attaches.
    pub(super) fn desktop_services(
        &mut self,
        tray_host: bool,
        notification_service: bool,
        hint: Option<String>,
    ) {
        let mut d = DesktopServicesView::default();
        d.checked = true;
        d.tray_host = tray_host;
        d.notification_service = notification_service;
        self.desktop = d;
        self.overview_dirty = true;
        let Some(text) = hint else {
            return;
        };
        match self.last_focused_window() {
            Some(w) => self.send(w, ServerMsg::Notice { text }),
            None => self.held_hint = Some(text),
        }
    }

    /// Window `w` (with a workspace or empty) attached: it gets the held
    /// desktop hint, if any, which is then dropped. A window already dropped
    /// (its queue refused what it was sent on attach) leaves it held.
    pub(super) fn give_held_hint(&mut self, w: WindowId) {
        if self.outbox(w).is_none() {
            return;
        }
        if let Some(text) = self.held_hint.take() {
            self.send(w, ServerMsg::Notice { text });
        }
    }
}
