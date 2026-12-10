//! Saving workspace layouts and restoring them as detached workspaces with fresh shells (ADR-0034).

use super::{Effect, Model};
use crate::agent::{AdapterId, AgentSessionId};
use crate::ids::{TerminalId, WorkspaceId};
use crate::layout::{Layout, MAX_SPLIT_DEPTH};
use crate::model::{Launch, MAX_WORKSPACE_NAME, Scratch, Tab, TerminalInfo, cut_chars};
use crate::saved::{SavedAgent, SavedLayout, SavedPane, SavedTab, SavedTerminal, SavedWorkspace};
use crate::time::UnixSeconds;

/// Ratio of a restored split whose saved ratio is not a number.
const DEFAULT_RATIO: f32 = 0.5;

impl Model {
    /// Every workspace's layout to save: detached workspaces in the order they were detached, then shown ones, so the
    /// last is the one a plain launch reattaches first after a restore.
    #[must_use]
    pub fn saved_layout(&self) -> SavedLayout {
        let shown = self
            .workspaces
            .values()
            .filter(|wk| wk.shown_in.is_some())
            .map(|wk| wk.id);
        let order: Vec<WorkspaceId> = self.detached.iter().copied().chain(shown).collect();
        SavedLayout {
            workspaces: order
                .into_iter()
                .filter_map(|id| self.saved_workspace(id))
                .collect(),
        }
    }

    fn saved_workspace(&self, id: WorkspaceId) -> Option<SavedWorkspace> {
        let wk = self.workspaces.get(&id)?;
        let tabs: Vec<SavedTab> = wk
            .tabs
            .iter()
            .filter_map(|tab| {
                let tree = self.saved_pane(&tab.layout)?;
                let focused = tab
                    .layout
                    .terminals()
                    .iter()
                    .position(|t| *t == tab.focused)
                    .unwrap_or(0);
                Some(SavedTab {
                    tree,
                    focused,
                    custom_title: tab.custom_title.clone(),
                })
            })
            .collect();
        if tabs.is_empty() {
            return None;
        }
        Some(SavedWorkspace {
            name: wk.name.clone(),
            renamed: wk.renamed,
            repo: wk.repo.clone(),
            active_tab: wk.active_tab.min(tabs.len() - 1),
            tabs,
            scratch: wk
                .scratch
                .and_then(|s| self.terminals.get(&s.terminal))
                .map(saved_terminal),
        })
    }

    /// `layout` with each terminal's saved record; `None` if a terminal is unknown.
    fn saved_pane(&self, layout: &Layout) -> Option<SavedPane> {
        Some(match layout {
            Layout::Leaf(t) => SavedPane::Leaf(saved_terminal(self.terminals.get(t)?)),
            Layout::Split { dir, ratio, a, b } => SavedPane::Split {
                dir: *dir,
                ratio: *ratio,
                a: Box::new(self.saved_pane(a)?),
                b: Box::new(self.saved_pane(b)?),
            },
        })
    }

    /// Restores `saved` as detached workspaces, most recently used last in the detached list. Every terminal starts
    /// as the shell in its saved folder, with its profile's name and its saved title; nothing it ran runs again: the
    /// command [`SavedTerminal::held_command`] picks (with `resume` for agents) is held on the terminal until the
    /// user runs or dismisses it. A workspace without a tab, and a tab deeper than [`MAX_SPLIT_DEPTH`], are skipped;
    /// a scratch terminal comes back hidden. A name already taken gets a generated one.
    pub fn restore(
        &mut self,
        saved: SavedLayout,
        resume: &dyn Fn(&AdapterId, &AgentSessionId) -> Option<Vec<String>>,
        now_unix: UnixSeconds,
    ) -> Vec<Effect> {
        checked!(self, {
            let mut fx = Vec::new();
            for sw in saved.workspaces {
                self.restore_workspace(sw, resume, now_unix, &mut fx);
            }
            fx
        })
    }

    fn restore_workspace(
        &mut self,
        sw: SavedWorkspace,
        resume: &dyn Fn(&AdapterId, &AgentSessionId) -> Option<Vec<String>>,
        now_unix: UnixSeconds,
        fx: &mut Vec<Effect>,
    ) {
        let tabs: Vec<SavedTab> = sw
            .tabs
            .into_iter()
            .filter(|t| t.tree.depth() <= MAX_SPLIT_DEPTH)
            .collect();
        if tabs.is_empty() {
            return;
        }
        let ws = self.create_workspace(None, Some(now_unix));
        let name = cut_chars(sw.name.trim(), MAX_WORKSPACE_NAME).to_owned();
        let taken = self
            .workspaces
            .values()
            .any(|w| w.id != ws && w.name == name);
        let restored: Vec<Tab> = tabs
            .into_iter()
            .map(|st| {
                let layout = self.restore_pane(st.tree, resume, fx);
                let order = layout.terminals();
                Tab {
                    id: self.ids.next(),
                    focused: order[st.focused.min(order.len() - 1)],
                    layout,
                    custom_title: st.custom_title,
                }
            })
            .collect();
        let scratch = sw.scratch.map(|t| Scratch {
            terminal: self.restore_terminal(t, resume, fx),
            shown: false,
        });
        if let Some(wk) = self.workspaces.get_mut(&ws) {
            if !name.is_empty() && !taken {
                wk.name = name;
            }
            wk.renamed = sw.renamed;
            wk.repo = sw.repo;
            wk.active_tab = sw.active_tab.min(restored.len() - 1);
            wk.tabs = restored;
            wk.scratch = scratch;
        }
    }

    fn restore_pane(
        &mut self,
        pane: SavedPane,
        resume: &dyn Fn(&AdapterId, &AgentSessionId) -> Option<Vec<String>>,
        fx: &mut Vec<Effect>,
    ) -> Layout {
        match pane {
            SavedPane::Leaf(t) => Layout::Leaf(self.restore_terminal(t, resume, fx)),
            SavedPane::Split { dir, ratio, a, b } => Layout::Split {
                dir,
                ratio: if ratio.is_nan() {
                    DEFAULT_RATIO
                } else {
                    ratio.clamp(0.05, 0.95)
                },
                a: Box::new(self.restore_pane(*a, resume, fx)),
                b: Box::new(self.restore_pane(*b, resume, fx)),
            },
        }
    }

    /// A fresh shell for saved terminal `t`, its command held.
    fn restore_terminal(
        &mut self,
        t: SavedTerminal,
        resume: &dyn Fn(&AdapterId, &AgentSessionId) -> Option<Vec<String>>,
        fx: &mut Vec<Effect>,
    ) -> TerminalId {
        let held = t.held_command(resume);
        let launch = Launch {
            profile: t.profile,
            ..Launch::default()
        };
        let id = self.spawn_info(t.cwd.clone(), &launch);
        if let Some(info) = self.terminals.get_mut(&id) {
            if !t.title.is_empty() {
                info.title = t.title;
            }
            info.held = held;
        }
        fx.push(Effect::SpawnTerminal {
            id,
            cwd: t.cwd,
            launch,
        });
        id
    }

    /// Takes terminal `t`'s held command, if any: it is run or dismissed once.
    pub fn take_held(&mut self, t: TerminalId) -> Option<String> {
        checked!(self, { self.terminals.get_mut(&t)?.held.take() })
    }

    /// Ends every terminal and closes every shown window without recording sessions in Recently closed: the
    /// workspaces were saved, and the next server restores them (`SIGTERM`, ADR-0034).
    pub fn end_for_restart(&mut self) -> Vec<Effect> {
        checked!(self, {
            let mut fx: Vec<Effect> = self
                .terminals
                .keys()
                .map(|t| Effect::KillTerminal(*t))
                .collect();
            self.terminals.clear();
            fx.extend(
                self.workspaces
                    .values()
                    .filter_map(|wk| wk.shown_in)
                    .map(Effect::CloseWindow),
            );
            self.workspaces.clear();
            self.detached.clear();
            fx.push(Effect::ServerMayExit);
            fx
        })
    }
}

/// What is saved about `info`.
fn saved_terminal(info: &TerminalInfo) -> SavedTerminal {
    let agent = match &info.detected {
        Some(a) => Some(SavedAgent {
            adapter: a.adapter.clone(),
            session: a.session.clone(),
        }),
        None => info.agent.clone().map(|adapter| SavedAgent {
            adapter,
            session: None,
        }),
    };
    SavedTerminal {
        cwd: info.cwd.path().map(str::to_owned),
        title: info.title.clone(),
        profile: info.profile.clone(),
        command: info.launched.clone(),
        agent,
        running: info.command.rerunnable().map(str::to_owned),
        held: info.held.clone(),
    }
}

#[cfg(test)]
mod tests;
