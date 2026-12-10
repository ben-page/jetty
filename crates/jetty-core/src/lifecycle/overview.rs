//! Operations the Overview view and its row actions use: attention, reveal, reopening into a new workspace, and
//! lookups by terminal.

use super::{Effect, Model};
use crate::ids::{SessionId, TabId, TerminalId, WorkspaceId};
use crate::model::{Attention, Launch};
use crate::time::UnixSeconds;

impl Model {
    /// Detached workspaces, most recently detached last.
    #[must_use]
    pub fn detached(&self) -> &[WorkspaceId] {
        &self.detached
    }

    /// The workspace holding terminal `t`, in a tab or as the scratch terminal.
    #[must_use]
    pub fn workspace_of(&self, t: TerminalId) -> Option<WorkspaceId> {
        self.workspaces
            .values()
            .find(|wk| wk.terminals().contains(&t))
            .map(|wk| wk.id)
    }

    /// The workspace holding `tab`.
    #[must_use]
    pub fn workspace_of_tab(&self, tab: TabId) -> Option<WorkspaceId> {
        self.workspaces
            .values()
            .find(|wk| wk.tabs.iter().any(|t| t.id == tab))
            .map(|wk| wk.id)
    }

    /// Sets how much `t`'s activity draws attention. `WorkspaceChanged` when it changed; nothing for an unknown
    /// terminal or the same value.
    pub fn set_attention(&mut self, t: TerminalId, a: Attention) -> Vec<Effect> {
        checked!(self, {
            let Some(info) = self.terminals.get_mut(&t) else {
                return Vec::new();
            };
            if info.attention == a {
                return Vec::new();
            }
            info.attention = a;
            match self.workspace_of(t) {
                Some(ws) => vec![Effect::WorkspaceChanged(ws)],
                None => Vec::new(),
            }
        })
    }

    /// Selects `t`'s tab and focuses it, or shows the scratch terminal if `t` is the scratch. `None` if `t` is
    /// unknown. Changes the model only: a detached workspace stays detached.
    pub fn reveal(&mut self, t: TerminalId) -> Option<(WorkspaceId, Vec<Effect>)> {
        checked!(self, {
            self.terminals.get(&t)?;
            let ws = self.workspace_of(t)?;
            let wk = self.workspaces.get_mut(&ws)?;
            if let Some(scratch) = wk.scratch.as_mut().filter(|s| s.terminal == t) {
                scratch.shown = true;
                return Some((ws, vec![Effect::WorkspaceChanged(ws)]));
            }
            Some((ws, self.focus(ws, t)))
        })
    }

    /// Reopens a Recently closed session as the only tab of a new detached workspace; `rerun` and `launch` behave
    /// as in [`Model::reopen_closed`]. `None`, with no change, if the session is unknown.
    pub fn reopen_closed_detached(
        &mut self,
        session: SessionId,
        rerun: bool,
        launch: Option<Launch>,
        now_unix: UnixSeconds,
    ) -> Option<(WorkspaceId, Vec<Effect>)> {
        checked!(self, {
            if !self.recently.items().iter().any(|r| r.id == session) {
                return None;
            }
            let ws = self.create_workspace(None, Some(now_unix));
            let fx = self.reopen_closed(ws, session, rerun, launch);
            Some((ws, fx))
        })
    }
}

#[cfg(test)]
mod tests {
    use crate::ids::{SessionId, TerminalId};
    use crate::layout::SplitDir;
    use crate::lifecycle::test_support::{ctx, first_terminal, run_command, spawned, w};
    use crate::lifecycle::{Effect, Model};
    use crate::model::{Attention, Launch};
    use crate::time::UnixSeconds;

    const NONE: [Effect; 0] = [];

    fn profile_launch(command: &[&str]) -> Launch {
        Launch {
            command: command.iter().map(|s| (*s).to_owned()).collect(),
            profile: Some("Claude Code here".into()),
            ..Launch::default()
        }
    }

    #[test]
    fn workspaces_iterate_in_id_order_and_detached_follows_detach_order() {
        let mut m = Model::new(vec![]);
        let (ws1, _) = m.attach_window(w(1)).unwrap();
        let (ws2, _) = m.attach_window(w(2)).unwrap();
        let (ws3, _) = m.attach_window(w(3)).unwrap();
        m.detach_window(w(3), UnixSeconds(5));
        m.detach_window(w(1), UnixSeconds(6));
        assert_eq!(m.detached(), [ws3, ws1]);
        let ids: Vec<_> = m.workspaces().map(|wk| wk.id).collect();
        assert_eq!(ids, [ws1, ws2, ws3]);
    }

    #[test]
    fn workspace_of_finds_tab_and_scratch_terminals() {
        let mut m = Model::new(vec![]);
        let (ws, _) = m.attach_window(w(1)).unwrap();
        let (other, _) = m.attach_window(w(2)).unwrap();
        let first = first_terminal(&m, ws);
        let split = spawned(&m.split(ws, first, SplitDir::Right, None))[0];
        let tab2 = spawned(&m.new_tab(ws, None))[0];
        let scratch = spawned(&m.toggle_scratch(ws, None))[0];
        for t in [first, split, tab2, scratch] {
            assert_eq!(m.workspace_of(t), Some(ws));
        }
        assert_eq!(m.workspace_of(first_terminal(&m, other)), Some(other));
        assert_eq!(m.workspace_of(TerminalId::from(999)), None);
        let tab = m.workspace(ws).unwrap().tabs[1].id;
        assert_eq!(m.workspace_of_tab(tab), Some(ws));
    }

    #[test]
    fn set_attention_changes_once() {
        let mut m = Model::new(vec![]);
        let (ws, _) = m.attach_window(w(1)).unwrap();
        let t = first_terminal(&m, ws);
        assert_eq!(m.terminal(t).unwrap().attention, Attention::Normal);
        assert_eq!(
            m.set_attention(t, Attention::Muted),
            [Effect::WorkspaceChanged(ws)]
        );
        assert_eq!(m.terminal(t).unwrap().attention, Attention::Muted);
        assert_eq!(m.set_attention(t, Attention::Muted), NONE);
        assert_eq!(
            m.set_attention(TerminalId::from(999), Attention::Watched),
            NONE
        );
    }

    #[test]
    fn reveal_selects_the_tab_and_focuses_the_split_pane() {
        let mut m = Model::new(vec![]);
        let (ws, _) = m.attach_window(w(1)).unwrap();
        m.new_tab(ws, None);
        let t3 = spawned(&m.new_tab(ws, None))[0];
        let right = spawned(&m.split(ws, t3, SplitDir::Right, None))[0];
        m.select_tab(ws, 0);
        let (got, fx) = m.reveal(right).unwrap();
        assert_eq!(got, ws);
        assert!(fx.contains(&Effect::WorkspaceChanged(ws)));
        let wk = m.workspace(ws).unwrap();
        assert_eq!(wk.active_tab, 2);
        assert_eq!(wk.tabs[2].focused, right);
    }

    #[test]
    fn reveal_shows_a_hidden_scratch() {
        let mut m = Model::new(vec![]);
        let (ws, _) = m.attach_window(w(1)).unwrap();
        m.new_tab(ws, None);
        let s = spawned(&m.toggle_scratch(ws, None))[0];
        m.toggle_scratch(ws, None);
        m.select_tab(ws, 1);
        assert!(!m.workspace(ws).unwrap().scratch.unwrap().shown);
        let (got, fx) = m.reveal(s).unwrap();
        assert_eq!(got, ws);
        assert!(fx.contains(&Effect::WorkspaceChanged(ws)));
        let wk = m.workspace(ws).unwrap();
        assert!(wk.scratch.unwrap().shown);
        assert_eq!(wk.active_tab, 1);
    }

    #[test]
    fn reveal_refuses_unknown_and_exited_terminals() {
        let mut m = Model::new(vec![]);
        let (ws, _) = m.attach_window(w(1)).unwrap();
        let t = first_terminal(&m, ws);
        assert_eq!(m.reveal(TerminalId::from(999)), None);
        m.new_tab(ws, None);
        m.terminal_exited(t, UnixSeconds(3));
        assert_eq!(m.reveal(t), None);
    }

    #[test]
    fn reveal_in_a_detached_workspace_changes_the_model_only() {
        let mut m = Model::new(vec![]);
        let (ws, _) = m.attach_window(w(1)).unwrap();
        let t2 = spawned(&m.new_tab(ws, None))[0];
        m.select_tab(ws, 0);
        m.detach_window(w(1), UnixSeconds(5));
        let (got, _) = m.reveal(t2).unwrap();
        assert_eq!(got, ws);
        assert_eq!(m.workspace(ws).unwrap().shown_in, None);
        m.attach_window_to(w(2), ws).unwrap();
        assert_eq!(m.workspace(ws).unwrap().active_tab, 1);
    }

    fn closed(m: &mut Model, ws: crate::ids::WorkspaceId) -> SessionId {
        m.new_tab_with(ws, Some("/proj".into()), Launch::default());
        let t = m.workspace(ws).unwrap().tabs[1].layout.terminals()[0];
        run_command(m, t, "tail -f log");
        m.close_terminal(t, UnixSeconds(5));
        m.recently_closed()[0].id
    }

    #[test]
    fn a_reopen_into_a_repo_workspace_leaves_no_empty_workspace() {
        let mut m = Model::new(vec![]);
        let (ws, _) = m.attach_window(w(1)).unwrap();
        let sid = closed(&mut m, ws);
        let git = ctx("/r/jetty").git.unwrap();
        let count = m.workspaces().count();
        assert_eq!(
            m.reopen_closed_in_repo(&git, SessionId::from(999), false, None, UnixSeconds(9)),
            None
        );
        assert_eq!(m.workspaces().count(), count);
        assert_eq!(m.repo_workspace(&git.repo), None);
        // A known session makes the repo's workspace, with the reopened tab as its only one.
        let (rws, fx) = m
            .reopen_closed_in_repo(&git, sid, false, None, UnixSeconds(9))
            .unwrap();
        let wk = m.workspace(rws).unwrap();
        assert_eq!(
            (wk.tabs.len(), wk.repo.as_ref(), wk.shown_in),
            (1, Some(&git.repo), None)
        );
        assert!(fx.contains(&Effect::PersistRecentlyClosed));
        // Reopened already: refused, and the repo's workspace keeps its one tab.
        assert_eq!(
            m.reopen_closed_in_repo(&git, sid, false, None, UnixSeconds(9)),
            None
        );
        assert_eq!(m.workspace(rws).unwrap().tabs.len(), 1);
    }

    #[test]
    fn reopen_closed_detached_makes_a_detached_workspace() {
        let mut m = Model::new(vec![]);
        let (ws, _) = m.attach_window(w(1)).unwrap();
        let sid = closed(&mut m, ws);
        let (new, fx) = m
            .reopen_closed_detached(sid, false, None, UnixSeconds(9))
            .unwrap();
        assert_ne!(new, ws);
        let wk = m.workspace(new).unwrap();
        assert_eq!(
            (wk.tabs.len(), wk.shown_in, wk.detached_at),
            (1, None, Some(UnixSeconds(9)))
        );
        assert_eq!(m.detached().last(), Some(&new));
        assert!(matches!(
            &fx[0],
            Effect::SpawnTerminal { cwd, .. } if cwd.as_deref() == Some("/proj")
        ));
        assert!(fx.contains(&Effect::PersistRecentlyClosed));
        assert!(
            !fx.iter()
                .any(|e| matches!(e, Effect::TypeAtFirstPrompt { .. }))
        );
        assert_eq!(m.recently_closed(), []);

        let mut m = Model::new(vec![]);
        let (ws, _) = m.attach_window(w(1)).unwrap();
        let sid = closed(&mut m, ws);
        let (new, fx) = m
            .reopen_closed_detached(sid, true, None, UnixSeconds(9))
            .unwrap();
        let t = first_terminal(&m, new);
        assert!(fx.contains(&Effect::TypeAtFirstPrompt {
            id: t,
            text: "tail -f log".into()
        }));
    }

    #[test]
    fn reopen_closed_detached_honours_the_launch_like_reopen_closed() {
        let mut m = Model::new(vec![]);
        let (ws, _) = m.attach_window(w(1)).unwrap();
        let sid = closed(&mut m, ws);
        let launch = profile_launch(&["claude"]);
        let (new, fx) = m
            .reopen_closed_detached(sid, true, Some(launch.clone()), UnixSeconds(9))
            .unwrap();
        assert!(matches!(
            &fx[0],
            Effect::SpawnTerminal { cwd, launch: l, .. }
                if cwd.as_deref() == Some("/proj") && *l == launch
        ));
        assert!(
            !fx.iter()
                .any(|e| matches!(e, Effect::TypeAtFirstPrompt { .. }))
        );
        let t = first_terminal(&m, new);
        assert_eq!(
            m.terminal(t).unwrap().profile.as_deref(),
            Some("Claude Code here")
        );
    }

    #[test]
    fn reopen_closed_detached_unknown_session_changes_nothing() {
        let mut m = Model::new(vec![]);
        let (ws, _) = m.attach_window(w(1)).unwrap();
        let before = m.workspaces().count();
        assert_eq!(
            m.reopen_closed_detached(SessionId::from(77), false, None, UnixSeconds(9)),
            None
        );
        assert_eq!(m.workspaces().count(), before);
        assert_eq!(m.detached(), []);
        assert!(m.workspace(ws).is_some());
    }
}
