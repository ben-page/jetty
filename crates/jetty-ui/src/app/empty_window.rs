//! A window with no workspace (`jetty --overview`, the tray's Open Overview
//! with no window open): it attaches with `AttachTo::Overview` and shows
//! only the Overview, with no tab bar or panes. Closing the overlay closes
//! the window. Choosing a workspace here (`AttachHere`) sends
//! `SwitchWorkspace` (R5); the `Workspace` view that follows makes it a
//! normal window, with the overlay closed.

use jetty_protocol::{AttachTo, ClientMsg, OverviewRequest};

use super::ClientApp;

/// Whether this window still has no workspace.
#[derive(Default)]
pub(super) struct EmptyWindow {
    /// Attached with `AttachTo::Overview`, and no workspace view yet.
    empty: bool,
    /// A workspace was chosen here: the overlay closes when its view
    /// arrives.
    close_on_workspace: bool,
}

/// What closing the overlay does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CloseStep {
    /// Close the overlay.
    Overlay,
    /// Close the window: the overlay is all it shows.
    Window,
    /// Keep the overlay until the chosen workspace's view arrives (a refused
    /// choice leaves the overlay open with the server's notice).
    WhenAttached,
}

/// What the Overview's command (Window menu, palette, shortcut) does here:
/// it toggles the overlay in this window, with no message to the server.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Toggle {
    /// Open the overlay.
    Open(OverviewRequest),
    /// Close it.
    Close(CloseStep),
}

impl EmptyWindow {
    /// The state of a window attaching `attach`.
    pub(super) fn new(attach: &AttachTo) -> Self {
        Self {
            empty: matches!(attach, AttachTo::Overview),
            close_on_workspace: false,
        }
    }

    /// Whether the window has no workspace (it shows only the Overview).
    pub(super) fn is_empty(&self) -> bool {
        self.empty
    }

    /// `AttachHere(to)`: the message that shows `to` in this window (R5:
    /// `SwitchWorkspace` from a window with no workspace attaches it here).
    pub(super) fn attach(to: AttachTo) -> ClientMsg {
        ClientMsg::SwitchWorkspace { to, launch: None }
    }

    /// Closing the overlay: `after_attach` when a workspace was chosen in
    /// the same step (the Overview closes after `AttachHere`).
    pub(super) fn close_step(&mut self, after_attach: bool) -> CloseStep {
        if !self.empty {
            CloseStep::Overlay
        } else if after_attach {
            self.close_on_workspace = true;
            CloseStep::WhenAttached
        } else {
            CloseStep::Window
        }
    }

    /// The Overview's command with the overlay `open` or not.
    pub(super) fn toggle(&mut self, open: bool) -> Toggle {
        if open {
            Toggle::Close(self.close_step(false))
        } else {
            Toggle::Open(OverviewRequest::Show)
        }
    }

    /// A workspace view arrived: the window has a workspace now. Returns
    /// whether the overlay closes (a workspace was chosen here).
    pub(super) fn workspace_arrived(&mut self) -> bool {
        self.empty = false;
        std::mem::take(&mut self.close_on_workspace)
    }
}

impl ClientApp {
    /// Whether this window has a workspace, for the Overview's choices (a
    /// normal window counts as having one before its first view arrives).
    pub(super) fn has_workspace(&self) -> bool {
        !self.empty.is_empty()
    }

    /// A window with no workspace attaches `to` (`AttachHere`).
    pub(super) fn attach_here(&mut self, to: AttachTo) {
        self.send(EmptyWindow::attach(to));
    }

    /// Closes a window with no workspace: there is nothing to detach (the
    /// server forgets it when the connection ends).
    pub(super) fn close_empty_window(&mut self) {
        self.detached = true;
        self.ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }

    /// From `set_workspace`, after the Overview took the view: a window
    /// that had no workspace has one now; the overlay closes if a workspace
    /// was chosen here.
    pub(super) fn empty_window_attached(&mut self) {
        if self.empty.workspace_arrived() {
            self.close_overview();
        }
    }
}

#[cfg(test)]
mod tests {
    use jetty_protocol::WorkspaceId;

    use super::*;

    #[test]
    fn overview_window_has_no_workspace_until_it_attaches() {
        assert!(EmptyWindow::new(&AttachTo::Overview).is_empty());
        for normal in [
            AttachTo::Default,
            AttachTo::Workspace(WorkspaceId::from(2)),
            AttachTo::NewWorkspace { cwd_from: None },
        ] {
            assert!(!EmptyWindow::new(&normal).is_empty(), "{normal:?}");
        }
        let mut w = EmptyWindow::new(&AttachTo::Overview);
        // Choosing a workspace: the overlay stays until the view arrives.
        assert_eq!(w.close_step(true), CloseStep::WhenAttached);
        assert!(w.is_empty(), "no workspace until its view arrives");
        assert!(w.workspace_arrived(), "the overlay closes with the view");
        assert!(!w.is_empty());
        // A normal window now: closing the overlay keeps the window.
        assert_eq!(w.close_step(false), CloseStep::Overlay);
        assert!(!w.workspace_arrived(), "later views close nothing");

        // `jetty --overview` that started the server attached by default
        // (R25): its view makes it normal and the overlay stays open.
        let mut w = EmptyWindow::new(&AttachTo::Overview);
        assert!(!w.workspace_arrived());
        assert!(!w.is_empty());
    }

    #[test]
    fn closing_an_empty_overview_window_exits() {
        let mut w = EmptyWindow::new(&AttachTo::Overview);
        assert_eq!(w.close_step(false), CloseStep::Window);
        let mut normal = EmptyWindow::new(&AttachTo::Default);
        assert_eq!(normal.close_step(false), CloseStep::Overlay);
        assert_eq!(normal.close_step(true), CloseStep::Overlay);
        // A refused choice leaves the overlay open; closing it then exits.
        assert_eq!(w.close_step(true), CloseStep::WhenAttached);
        assert_eq!(w.close_step(false), CloseStep::Window);
    }

    #[test]
    fn attach_here_sends_switch_workspace() {
        let to = AttachTo::Workspace(WorkspaceId::from(4));
        assert_eq!(
            EmptyWindow::attach(to.clone()),
            ClientMsg::SwitchWorkspace { to, launch: None }
        );
    }

    #[test]
    fn open_overview_toggles_locally() {
        let mut normal = EmptyWindow::new(&AttachTo::Default);
        assert_eq!(normal.toggle(false), Toggle::Open(OverviewRequest::Show));
        assert_eq!(normal.toggle(true), Toggle::Close(CloseStep::Overlay));
        let mut empty = EmptyWindow::new(&AttachTo::Overview);
        assert_eq!(empty.toggle(true), Toggle::Close(CloseStep::Window));
    }
}
