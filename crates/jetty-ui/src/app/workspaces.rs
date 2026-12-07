//! The window's side of workspaces: the server's workspace list and the
//! switcher entries made from it, the preferences the server needs (sent once
//! the connection is ready and again whenever the settings change them),
//! carrying out workspace commands (new, rename, open, moving tabs and panes
//! between workspaces), and the Rename Workspace dialog.

use egui::{Key, Ui};
use jetty_protocol::{
    ClientMsg, ClientPrefs, TerminalId, WorkspaceId, WorkspaceSummary, WorkspaceTarget,
    WorkspaceView,
};

use super::commands::{MoveTabOutcome, ONLY_ONE_TAB, move_tab_outcome, tab_terms};
use super::{ClientApp, Dialog};
use crate::conn::ConnState;
use crate::menus::{Command, WorkspaceChoice};
use crate::workspaces::{
    SwitcherEntry, WorkspaceOutcome, new_workspace, open_workspace, prefs_of, rename_message,
    switcher_entries,
};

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
        self.refresh_switcher();
    }

    /// Recomputes the switcher entries from the list and this window's
    /// workspace (when either changes, never per frame).
    pub(super) fn refresh_switcher(&mut self) {
        let current = self.ws.as_ref().map(|w| w.id);
        self.workspaces.switcher = switcher_entries(&self.workspaces.list, current);
    }

    /// Carries out a workspace command; other commands do nothing here.
    pub(super) fn run_workspace_command(&mut self, cmd: Command) {
        let mode = self.settings.workspaces.window_mode;
        match cmd {
            Command::NewWorkspace => {
                let launch = self.profiles.default_launch(&self.settings);
                self.carry_out(new_workspace(mode, self.focused, launch));
            }
            Command::RenameWorkspace => {
                if let Some(ws) = &self.ws {
                    self.dialog = Some(Dialog::RenameWorkspace {
                        workspace: ws.id,
                        text: ws.name.clone(),
                    });
                }
            }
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

    fn carry_out(&mut self, outcome: WorkspaceOutcome) {
        match outcome {
            WorkspaceOutcome::Send(msg) => self.send(msg),
            WorkspaceOutcome::OpenWindow(id) => self.queue_window(id),
            WorkspaceOutcome::NewWindow => self.run(Command::NewWindow),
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

/// The Rename Workspace dialog's contents for one frame. Sets `close` when
/// the user is done; returns the rename to send, if any (empty text renames
/// nothing).
pub(super) fn rename_workspace_dialog(
    ui: &mut Ui,
    workspace: WorkspaceId,
    text: &mut String,
    close: &mut bool,
) -> Option<ClientMsg> {
    ui.label("Rename workspace");
    let edit = ui.text_edit_singleline(text);
    if !edit.has_focus() && !edit.lost_focus() {
        edit.request_focus();
    }
    let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
    let mut msg = None;
    ui.horizontal(|ui| {
        if ui.button("Rename").clicked() || enter {
            msg = rename_message(workspace, text);
            *close = true;
        }
        if ui.button("Cancel").clicked() || ui.input(|i| i.key_pressed(Key::Escape)) {
            *close = true;
        }
    });
    msg
}

#[cfg(test)]
mod tests {
    use super::*;
    use jetty_protocol::{LayoutNode, SplitDir, TabView};

    fn t(n: u64) -> TerminalId {
        TerminalId::from(n)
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
    fn menu_choices_map_to_wire_targets() {
        let id = WorkspaceId::from(3);
        assert_eq!(
            target(WorkspaceChoice::Existing(id)),
            WorkspaceTarget::Existing(id)
        );
        assert_eq!(target(WorkspaceChoice::New), WorkspaceTarget::New);
    }
}
