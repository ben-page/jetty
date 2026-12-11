//! The window's side of workspaces: the server's workspace list and the
//! switcher entries made from it, the preferences the server needs (sent once
//! the connection is ready and again whenever the settings change them),
//! carrying out workspace commands (new, rename, open, moving tabs and panes
//! between workspaces; the Rename Workspace dialog is in `dialogs`).

use jetty_protocol::{
    ClientMsg, ClientPrefs, TerminalId, WorkspaceId, WorkspaceSummary, WorkspaceTarget,
    WorkspaceView,
};

use std::time::Instant;

use jetty_config::{NewTerminal, Settings};

use crate::WindowTarget;

use super::commands::{MoveTabOutcome, ONLY_ONE_TAB, move_tab_outcome, tab_terms};
use super::{ClientApp, Confirmed, Dialog};
use crate::conn::ConnState;
use crate::menus::{Command, WorkspaceChoice};
use crate::workspaces::{
    SwitcherEntry, WorkspaceOutcome, new_workspace, open_workspace, prefs_of, switcher_entries,
};

/// The window a New Tab command opens under `new_terminal = "window"`: the
/// profile it names (New Tab: the default) in the keyboard's terminal's
/// folder, `keys` (as New Tab). `None` if
/// the setting is `Tab`, the command is no New Tab, or the profile index is
/// out of range.
fn new_terminal_target(
    settings: &Settings,
    cmd: &Command,
    keys: Option<TerminalId>,
) -> Option<WindowTarget> {
    if settings.new_terminal != NewTerminal::Window {
        return None;
    }
    let index = match cmd {
        Command::NewTab => settings.default_profile_index(),
        Command::NewTabWith(i) => *i,
        _ => return None,
    };
    let profile = settings.profiles.get(index)?;
    Some(WindowTarget::NewWorkspace {
        cwd_from: keys,
        profile: Some(profile.name.clone()),
        name: None,
    })
}

/// The window's workspace state.
#[derive(Default)]
pub(super) struct WorkspacesUi {
    /// Every workspace, as the server last listed them.
    list: Vec<WorkspaceSummary>,
    /// `list` as the switcher, menus and palette show it; recomputed when
    /// the list or this window's workspace changes.
    pub(super) switcher: Vec<SwitcherEntry>,
    /// The preferences last sent to the server (`None`: not sent on this
    /// connection yet).
    sent_prefs: Option<ClientPrefs>,
}

impl WorkspacesUi {
    /// Forgets the old connection's list and preferences (a reconnect gets
    /// the list again and sends the preferences again).
    pub(super) fn reset(&mut self) {
        *self = Self::default();
    }
}

impl ClientApp {
    /// Moves tab `i` into a new window, or says why it cannot be.
    pub(super) fn move_tab_to_new_window(&mut self, i: usize) {
        match self.ws.as_ref().map(|ws| move_tab_outcome(ws, i)) {
            Some(MoveTabOutcome::Move(tab)) => {
                self.send(ClientMsg::MoveTabToNewWindow { tab });
            }
            Some(MoveTabOutcome::OnlyTab) => self.show_notice(ONLY_ONE_TAB),
            Some(MoveTabOutcome::Nothing) | None => {}
        }
    }

    /// Sends the window's preferences once the connection is ready, and again
    /// whenever they differ from what was sent (a settings reload; a
    /// reconnect clears what was sent, so it sends them again).
    pub(super) fn sync_prefs(&mut self) {
        if self.conn_state() != Some(ConnState::Ready) {
            return;
        }
        let prefs = prefs_of(&self.settings);
        if self.workspaces.sent_prefs.as_ref() != Some(&prefs) {
            self.send(ClientMsg::SetPrefs(prefs.clone()));
            self.workspaces.sent_prefs = Some(prefs);
        }
    }

    /// Takes the server's workspace list.
    pub(super) fn set_workspaces(&mut self, list: Vec<WorkspaceSummary>) {
        self.workspaces.list = list;
        if let Some(ov) = &mut self.overview {
            ov.set_homes(&self.workspaces.list);
        }
        self.refresh_switcher();
    }

    /// The server's workspace list.
    pub(super) fn workspace_list(&self) -> &[WorkspaceSummary] {
        &self.workspaces.list
    }

    /// Recomputes the switcher entries from the list and this window's
    /// workspace (when either changes, never per frame).
    pub(super) fn refresh_switcher(&mut self) {
        let current = self.ws.as_ref().map(|w| w.id);
        self.workspaces.switcher = switcher_entries(&self.workspaces.list, current);
    }

    /// Shows the offer to move `term` to its new repo's workspace (ignored
    /// when auto workspace per repo is off here).
    pub(super) fn offer_repo_move(&mut self, term: TerminalId, repo_name: String) {
        let auto_on = self.settings.workspaces.auto_per_repo;
        self.toasts.offer(term, repo_name, Instant::now(), auto_on);
    }

    /// Draws the toast over the bottom right corner (it never reflows the
    /// panes) from the copy cached when the offer arrived (nothing is
    /// allocated here per frame), and asks for a repaint when it runs out
    /// or is dismissed. While a dialog is open its widgets are disabled (no
    /// focus, no clicks); tested in `app::dialogs`.
    pub(super) fn draw_toast(&mut self) {
        let now = Instant::now();
        let Some(toast) = self.toasts.visible(now) else {
            return;
        };
        let term = toast.term;
        let mut move_it = false;
        let mut close = false;
        // A modal dialog blocks the rest of the window: the toast, drawn
        // above it, takes no focus and no click while one is open.
        let enabled = !self.dialog.is_open();
        egui::Area::new(egui::Id::unique("jetty-repo-toast"))
            .anchor(egui::Align2::RIGHT_BOTTOM, egui::vec2(-12.0, -12.0))
            .order(egui::Order::Foreground)
            .show(&self.ctx, |ui| {
                ui.add_enabled_ui(enabled, |ui| {
                    egui::Frame::popup(ui.style()).show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(toast.text.as_str());
                            move_it = ui.button(toast.button.as_str()).clicked();
                            close = ui.small_button("\u{d7}").clicked();
                        });
                    });
                });
            });
        if move_it {
            self.send(ClientMsg::MoveTerminalToWorkspace {
                term,
                to: WorkspaceTarget::Repo,
            });
        }
        if move_it || close {
            self.toasts.dismiss();
            // Without a repaint the dismissed toast stays drawn until the
            // next event.
            self.ctx.request_repaint();
        } else if let Some(left) = self.toasts.remaining(now) {
            self.ctx.request_repaint_after(left);
        }
    }

    /// New Tab or New Tab with Profile under `new_terminal = "window"`: opens
    /// a window and returns `true`. Returns `false` under `"tab"`, and in
    /// single window mode, which treats `"window"` as `"tab"` (ADR-0031),
    /// leaving the command to the tab path.
    pub(super) fn new_terminal(&mut self, cmd: &Command) -> bool {
        if self.settings.new_terminal != NewTerminal::Window || self.single_window() {
            return false;
        }
        if let Some(target) = new_terminal_target(&self.settings, cmd, self.key_target()) {
            self.queue_launch(target);
        } else {
            tracing::debug!(?cmd, "new terminal: no such profile");
        }
        true
    }

    /// Asks before ending this window's workspace (`id` must be it).
    fn ask_end_workspace(&mut self, id: WorkspaceId) {
        let Some(ws) = self.ws.as_ref().filter(|w| w.id == id) else {
            return;
        };
        let d = Dialog::Confirm {
            text: crate::end_workspace::window_question(ws, |t| self.is_busy(t)),
            ok: crate::end_workspace::OK,
            then: Confirmed::Send(vec![ClientMsg::EndWorkspace { workspace: id }]),
        };
        self.open_dialog(d);
    }

    /// Carries out a workspace command; other commands do nothing here.
    pub(super) fn run_workspace_command(&mut self, cmd: Command) {
        let mode = self.settings.workspaces.window_mode;
        match cmd {
            // Asks for a name first: the dialog's Create runs
            // `start_new_workspace`.
            Command::NewWorkspace => {
                self.open_dialog(Dialog::NewWorkspace {
                    text: String::new(),
                });
            }
            Command::RenameWorkspace => {
                if let Some(ws) = &self.ws {
                    let d = Dialog::RenameWorkspace {
                        workspace: ws.id,
                        current: ws.name.clone(),
                        text: ws.name.clone(),
                    };
                    self.open_dialog(d);
                }
            }
            Command::EndWorkspace(id) => self.ask_end_workspace(id),
            Command::OpenWorkspace(id) => {
                let outcome = open_workspace(mode, id, &self.workspaces.switcher);
                self.carry_out(outcome);
            }
            Command::MoveTabToWorkspace(i, choice) => {
                match self.ws.as_ref().map(|ws| move_tab_outcome(ws, i)) {
                    Some(MoveTabOutcome::Move(tab)) => self.send(ClientMsg::MoveTabToWorkspace {
                        tab,
                        to: target(choice),
                    }),
                    Some(MoveTabOutcome::OnlyTab) => self.show_notice(ONLY_ONE_TAB),
                    Some(MoveTabOutcome::Nothing) | None => {}
                }
            }
            Command::MovePaneToWorkspace(term, choice) => match &self.ws {
                Some(ws) if only_terminal(ws, term) => self.show_notice(ONLY_ONE_TAB),
                Some(_) => self.send(ClientMsg::MoveTerminalToWorkspace {
                    term,
                    to: target(choice),
                }),
                None => {}
            },
            _ => {}
        }
    }

    /// Starts a new workspace named `name` (`None`: a generated name), its
    /// tab running the default profile: in switcher and single window mode
    /// this window shows it, in window mode a new window opens on it, and a
    /// window with no workspace attaches it in place. New Workspace, once
    /// named; New Window's shortcut in single window mode, unnamed.
    pub(super) fn start_new_workspace(&mut self, name: Option<String>) {
        if !self.has_workspace() {
            self.attach_new_here(self.settings.default_profile_index(), name);
            return;
        }
        let mode = self.settings.workspaces.window_mode;
        let launch = self.profiles.default_launch(&self.settings);
        self.carry_out(new_workspace(mode, self.focused, launch, name));
    }

    fn carry_out(&mut self, outcome: WorkspaceOutcome) {
        match outcome {
            WorkspaceOutcome::Send(msg) => self.send(msg),
            WorkspaceOutcome::OpenWindow(id) => self.queue_window(id),
            // As New Window: its tab in the keyboard's terminal's folder.
            WorkspaceOutcome::NewWindow(name) => self.queue_launch(WindowTarget::NewWorkspace {
                cwd_from: self.key_target(),
                profile: None,
                name,
            }),
            WorkspaceOutcome::Notice(text) => self.show_notice(text),
            WorkspaceOutcome::Nothing => {}
        }
    }
}

/// The wire form of a menu's workspace choice.
fn target(choice: WorkspaceChoice) -> WorkspaceTarget {
    match choice {
        WorkspaceChoice::Existing(id) => WorkspaceTarget::Existing(id),
        WorkspaceChoice::New => WorkspaceTarget::New,
    }
}

/// Whether `term` is the workspace's only terminal (its only tab holds only
/// it): it cannot be moved out (the scratch terminal does not count).
pub(super) fn only_terminal(ws: &WorkspaceView, term: TerminalId) -> bool {
    match ws.tabs.as_slice() {
        [only] => tab_terms(only).eq([term]),
        _ => false,
    }
}

/// Whether `term` is its tab's only terminal (false for the scratch terminal
/// and unknown terminals, which are in no tab): it cannot be promoted to a tab.
pub(super) fn alone_in_tab(ws: &WorkspaceView, term: TerminalId) -> bool {
    ws.tabs
        .iter()
        .find(|tab| tab_terms(tab).any(|t| t == term))
        .is_some_and(|tab| tab_terms(tab).count() == 1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use jetty_protocol::{LayoutNode, SplitDir, TabView, WorkspaceId};

    fn t(n: u64) -> TerminalId {
        TerminalId::from(n)
    }

    #[test]
    fn new_terminal_target_follows_the_setting_and_the_profile() {
        let mut s = Settings::default();
        let name = |i: usize| s.profiles[i].name.clone();
        let focused = Some(t(5));
        let at = |s: &Settings, cmd| new_terminal_target(s, &cmd, focused);
        assert_eq!(at(&s, Command::NewTab), None, "tab setting: the tab path");
        assert_eq!(at(&s, Command::NewTabWith(1)), None);
        let want = |p: String| {
            Some(WindowTarget::NewWorkspace {
                cwd_from: focused,
                profile: Some(p),
                name: None,
            })
        };
        let (default, second) = (name(s.default_profile_index()), name(1));
        s.new_terminal = NewTerminal::Window;
        assert_eq!(at(&s, Command::NewTab), want(default));
        assert_eq!(at(&s, Command::NewTabWith(1)), want(second));
        assert_eq!(at(&s, Command::NewTabWith(s.profiles.len())), None);
        assert_eq!(at(&s, Command::NewWindow), None);
    }

    fn tab(terms: &[u64]) -> TabView {
        let mut tab = TabView::default();
        if terms.len() > 1 {
            tab.layout.nodes.push(LayoutNode::Split {
                dir: SplitDir::Right,
                ratio: 0.5,
            });
        }
        for &n in terms {
            tab.layout.nodes.push(LayoutNode::Leaf(t(n)));
        }
        tab
    }

    #[test]
    fn only_the_lone_terminal_of_a_workspace_cannot_move() {
        let mut ws = WorkspaceView::default();
        ws.tabs = vec![tab(&[1])];
        assert!(only_terminal(&ws, t(1)));
        ws.tabs = vec![tab(&[1, 2])];
        assert!(!only_terminal(&ws, t(1)));
        ws.tabs = vec![tab(&[1]), tab(&[2])];
        assert!(!only_terminal(&ws, t(1)));
    }

    #[test]
    fn alone_in_tab_is_per_tab() {
        let mut ws = WorkspaceView::default();
        ws.tabs = vec![tab(&[1]), tab(&[2, 3])];
        assert!(alone_in_tab(&ws, t(1)));
        assert!(!alone_in_tab(&ws, t(2)));
        assert!(!alone_in_tab(&ws, t(9)));
    }

    #[test]
    fn menu_choices_map_to_wire_targets() {
        let id = WorkspaceId::from(3);
        assert_eq!(
            target(WorkspaceChoice::Existing(id)),
            WorkspaceTarget::Existing(id)
        );
        assert_eq!(target(WorkspaceChoice::New), WorkspaceTarget::New);
    }
}
