//! A window with no workspace (`jetty --overview`, the tray's Open Overview
//! with no window open): it attaches with `AttachTo::Overview` and shows
//! only the Overview, with no tab bar or panes. Closing the overlay closes
//! the window. Choosing a workspace here (`AttachHere`) sends
//! `SwitchWorkspace`; the `Workspace` view that follows makes it a
//! normal window, with the overlay closed. New Window, New Tab and New
//! Workspace attach a new workspace in place the same way. A
//! workspace the server attaches unasked (a launch's handoff, the tray's
//! open in single window mode) closes the overlay too.

use jetty_protocol::{AttachTo, ClientMsg, LaunchSpec, OverviewRequest};

use super::ClientApp;
use crate::menus::Command;
use crate::profiles::launch_spec;

/// Whether this window still has no workspace.
#[derive(Default)]
pub(super) struct EmptyWindow {
    /// Attached with `AttachTo::Overview`, and no workspace view yet.
    empty: bool,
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

/// What the Overview's command (Workspace menu, palette, shortcut) does here:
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
        }
    }

    /// The connection attached as `attach`. A window opened with no
    /// workspace attaches as asked, even when it had to start the server
    /// (the empty window keeps it, ADR-0035); were it to attach any other
    /// way, it would get a workspace and keep the overlay open over it.
    pub(super) fn connected(&mut self, attach: &AttachTo) {
        self.empty &= matches!(attach, AttachTo::Overview);
    }

    /// Whether the window has no workspace (it shows only the Overview).
    pub(super) fn is_empty(&self) -> bool {
        self.empty
    }

    /// `AttachHere(to)`: the message that shows `to` in this window
    /// (`SwitchWorkspace` from a window with no workspace attaches it here).
    pub(super) fn attach(to: AttachTo) -> ClientMsg {
        ClientMsg::SwitchWorkspace { to, launch: None }
    }

    /// The message that attaches a new workspace named `name` here (`None`:
    /// a generated name), its one tab running `launch` (`SwitchWorkspace`
    /// from a window with no workspace).
    pub(super) fn attach_new(launch: LaunchSpec, name: Option<String>) -> ClientMsg {
        ClientMsg::SwitchWorkspace {
            to: AttachTo::NewWorkspace {
                cwd_from: None,
                name,
            },
            launch: Some(launch),
        }
    }

    /// Closing the overlay: `after_attach` when a workspace was chosen in
    /// the same step (the Overview closes after `AttachHere`).
    pub(super) fn close_step(&self, after_attach: bool) -> CloseStep {
        if !self.empty {
            CloseStep::Overlay
        } else if after_attach {
            CloseStep::WhenAttached
        } else {
            CloseStep::Window
        }
    }

    /// The Overview's command with the overlay `open` or not.
    pub(super) fn toggle(&self, open: bool) -> Toggle {
        if open {
            Toggle::Close(self.close_step(false))
        } else {
            Toggle::Open(OverviewRequest::Show)
        }
    }

    /// A workspace view arrived: the window has a workspace now. Returns
    /// whether the overlay closes: it does for the first one, whether it
    /// was chosen here or the server attached it unasked.
    pub(super) fn workspace_arrived(&mut self) -> bool {
        std::mem::take(&mut self.empty)
    }
}

/// The profile a launch command starts in a window with no workspace,
/// where it attaches a new workspace in place running that profile (never
/// a stray window or shell): New Window and New Tab the `default` profile,
/// New Tab with Profile its own. `None` for every other command (New
/// Workspace asks for a name first, then attaches the same way).
pub(super) fn attach_new_profile(cmd: &Command, default: usize) -> Option<usize> {
    match cmd {
        Command::NewWindow | Command::NewTab => Some(default),
        Command::NewTabWith(i) => Some(*i),
        _ => None,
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

    /// A window with no workspace attaches a new one here running the
    /// profile at `index` (as New Tab builds its launch, in the profile's
    /// own folder), named `name` (`None`: a generated name); the overlay
    /// closes when its view arrives. An index the settings no longer have
    /// does nothing.
    pub(super) fn attach_new_here(&mut self, index: usize, name: Option<String>) {
        let Some(profile) = self.settings.profiles.get(index) else {
            return;
        };
        let spec = launch_spec(
            profile,
            None,
            self.profiles.home.as_deref(),
            self.settings.shell_integration.enabled,
        );
        self.send(EmptyWindow::attach_new(spec, name));
        self.close_overlay(true);
    }

    /// Closes a window with no workspace: there is nothing to detach (the
    /// server forgets it when the connection ends).
    pub(super) fn close_empty_window(&mut self) {
        self.detached = true;
        self.ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }

    /// From `set_workspace`, after the Overview took the view: a window
    /// that had no workspace has one now, and its overlay closes.
    pub(super) fn empty_window_attached(&mut self) {
        if self.empty.workspace_arrived() {
            self.close_overview();
        }
    }
}

#[cfg(test)]
mod tests {
    use jetty_protocol::{LaunchSpec, ServerMsg, SplitDir, TerminalId, WorkspaceId};

    use super::super::test_support::{split, term};
    use super::*;

    #[test]
    fn a_workspace_the_server_attaches_closes_the_overlay() {
        let mut app = ClientApp::for_test();
        app.empty = EmptyWindow::new(&AttachTo::Overview);
        app.open_overview(OverviewRequest::Show);
        assert!(app.overview.is_some());
        // Nothing chosen here: the server attaches a workspace (a launch's
        // handoff, the tray's open in single window mode).
        app.inbox.push(ServerMsg::Workspace(split(
            SplitDir::Right,
            term(1),
            term(2),
        )));
        app.drain();
        assert!(app.has_workspace());
        assert!(
            app.overview.is_none(),
            "the workspace shows, not the overlay"
        );
    }

    #[test]
    fn overview_window_has_no_workspace_until_it_attaches() {
        assert!(EmptyWindow::new(&AttachTo::Overview).is_empty());
        for normal in [
            AttachTo::Default,
            AttachTo::Workspace(WorkspaceId::from(2)),
            AttachTo::NewWorkspace {
                cwd_from: None,
                name: None,
            },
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

        // A window with no workspace that attached any other way: a normal
        // window, and its view leaves the overlay open.
        let mut w = EmptyWindow::new(&AttachTo::Overview);
        w.connected(&AttachTo::Default);
        assert!(!w.is_empty());
        assert!(!w.workspace_arrived());
        // Attached as asked: still empty until a view arrives.
        let mut w = EmptyWindow::new(&AttachTo::Overview);
        w.connected(&AttachTo::Overview);
        assert!(w.is_empty());
    }

    #[test]
    fn closing_an_empty_overview_window_exits() {
        let w = EmptyWindow::new(&AttachTo::Overview);
        assert_eq!(w.close_step(false), CloseStep::Window);
        let normal = EmptyWindow::new(&AttachTo::Default);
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
    fn new_window_tab_and_workspace_attach_a_new_workspace_in_place() {
        let default = 2;
        for cmd in [Command::NewWindow, Command::NewTab] {
            assert_eq!(attach_new_profile(&cmd, default), Some(2), "{cmd:?}");
        }
        assert_eq!(
            attach_new_profile(&Command::NewTabWith(4), default),
            Some(4)
        );
        for other in [
            Command::NewWorkspace,
            Command::Split(TerminalId::from(1), SplitDir::Right),
            Command::ToggleScratch,
            Command::OpenOverview,
            Command::RenameWorkspace,
            Command::EndWorkspace(WorkspaceId::from(1)),
        ] {
            assert_eq!(attach_new_profile(&other, default), None, "{other:?}");
        }
        let mut spec = LaunchSpec::default();
        spec.profile = "Claude".into();
        assert_eq!(
            EmptyWindow::attach_new(spec.clone(), Some("docs".into())),
            ClientMsg::SwitchWorkspace {
                to: AttachTo::NewWorkspace {
                    cwd_from: None,
                    name: Some("docs".into())
                },
                launch: Some(spec),
            }
        );
    }

    #[test]
    fn open_overview_toggles_locally() {
        let normal = EmptyWindow::new(&AttachTo::Default);
        assert_eq!(normal.toggle(false), Toggle::Open(OverviewRequest::Show));
        assert_eq!(normal.toggle(true), Toggle::Close(CloseStep::Overlay));
        let empty = EmptyWindow::new(&AttachTo::Overview);
        assert_eq!(empty.toggle(true), Toggle::Close(CloseStep::Window));
    }
}
