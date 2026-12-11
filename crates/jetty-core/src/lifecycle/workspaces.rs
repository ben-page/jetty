//! Free-form workspace operations: rename, adopt a repo, move terminals and tabs, switch a window's workspace.

use super::{Effect, Model, push_unique};
use crate::context::{GitContext, RepoId};
use crate::ids::{SessionId, TabId, TerminalId, WindowId, WorkspaceId};
use crate::layout::Layout;
use crate::model::{Launch, MAX_WORKSPACE_NAME, Tab, Workspace, cut_chars};
use crate::time::UnixSeconds;

/// Where a moved terminal or tab goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorkspaceDest {
    /// An existing workspace.
    Existing(WorkspaceId),
    /// A new detached workspace.
    New,
    /// The repo workspace of the moved terminal (of the tab's focused terminal for a tab), created when missing.
    Repo,
}

/// Whether `t` is `wk`'s only terminal (alone in its only tab; the scratch terminal does not count). Such a terminal
/// cannot be moved out of `wk` ([`Model::move_terminal_to_workspace`]), so it is never offered a move.
pub(super) fn alone_in(wk: &Workspace, t: TerminalId) -> bool {
    match wk.tabs.as_slice() {
        [only] => only.layout.terminals() == [t],
        _ => false,
    }
}

impl Model {
    /// Every workspace, in id order.
    pub fn workspaces(&self) -> impl Iterator<Item = &Workspace> {
        self.workspaces.values()
    }

    /// The workspace that belongs to `repo`, if any.
    #[must_use]
    pub fn repo_workspace(&self, repo: &RepoId) -> Option<WorkspaceId> {
        self.workspaces
            .values()
            .find(|wk| wk.repo.as_ref() == Some(repo))
            .map(|wk| wk.id)
    }

    /// Creates an empty detached workspace for `git`'s repo, named after the repo (`jetty`, then `jetty-2`, ...).
    /// The caller gives it its first tab before returning.
    fn create_repo_workspace(&mut self, git: &GitContext, now_unix: UnixSeconds) -> WorkspaceId {
        let id = self.create_workspace(None, Some(now_unix));
        let name = self.repo_workspace_name(&git.repo_name);
        if let Some(wk) = self.workspaces.get_mut(&id) {
            wk.name = name;
            wk.repo = Some(git.repo.clone());
        }
        id
    }

    /// `base`, or `base-2`, `base-3`, ... when a workspace already has the name. `base` is cut so the name stays
    /// within [`MAX_WORKSPACE_NAME`] characters.
    fn repo_workspace_name(&self, base: &str) -> String {
        let taken = |name: &str| self.workspaces.values().any(|wk| wk.name == name);
        let whole = cut_chars(base, MAX_WORKSPACE_NAME);
        if !taken(whole) {
            return whole.to_owned();
        }
        (2..=self.workspaces.len() + 2)
            .map(|n| {
                let suffix = format!("-{n}");
                let room = MAX_WORKSPACE_NAME.saturating_sub(suffix.len());
                format!("{}{suffix}", cut_chars(base, room))
            })
            .find(|name| !taken(name))
            .unwrap_or_default()
    }

    /// Names `ws` as the user's choice (trimmed, cut to [`MAX_WORKSPACE_NAME`] characters). Empty names and unknown
    /// workspaces change nothing.
    #[allow(clippy::needless_pass_by_value)] // The owned name is the router's message shape.
    pub fn rename_workspace(&mut self, ws: WorkspaceId, name: String) -> Vec<Effect> {
        checked!(self, {
            let name = cut_chars(name.trim(), MAX_WORKSPACE_NAME);
            if name.is_empty() {
                return Vec::new();
            }
            let Some(wk) = self.workspaces.get_mut(&ws) else {
                return Vec::new();
            };
            name.clone_into(&mut wk.name);
            wk.renamed = true;
            vec![Effect::WorkspaceChanged(ws)]
        })
    }

    /// Makes `ws` the workspace of its only terminal's repo, replacing any repo it had, so a workspace follows its
    /// lone terminal from repo to repo. Changes nothing unless `ws` has exactly one terminal, that terminal is in a
    /// git repo, and no workspace (`ws` included) already belongs to that repo; a terminal outside every repo leaves
    /// the repo as it is. Unless renamed, it takes the repo's name.
    pub fn adopt_repo(&mut self, ws: WorkspaceId) -> Vec<Effect> {
        checked!(self, {
            let Some(wk) = self.workspaces.get(&ws) else {
                return Vec::new();
            };
            let terminals = wk.terminals();
            let [only] = terminals.as_slice() else {
                return Vec::new();
            };
            let renamed = wk.renamed;
            let Some(git) = self.git_of(*only).cloned() else {
                return Vec::new();
            };
            if self.repo_workspace(&git.repo).is_some() {
                return Vec::new();
            }
            let name = (!renamed).then(|| self.repo_workspace_name(&git.repo_name));
            if let Some(wk) = self.workspaces.get_mut(&ws) {
                wk.repo = Some(git.repo);
                if let Some(name) = name {
                    wk.name = name;
                }
            }
            vec![Effect::WorkspaceChanged(ws)]
        })
    }

    /// Appends a tab with one terminal, running `launch` in `cwd`, to the workspace of `git`'s repo, and makes it
    /// active. A repo with no workspace gets one, detached, with this tab as its first. Returns the workspace.
    pub fn new_tab_in_repo(
        &mut self,
        git: &GitContext,
        cwd: Option<String>,
        launch: Launch,
        now_unix: UnixSeconds,
    ) -> (WorkspaceId, Vec<Effect>) {
        checked!(self, {
            let ws = self
                .repo_workspace(&git.repo)
                .unwrap_or_else(|| self.create_repo_workspace(git, now_unix));
            (ws, self.new_tab_with(ws, cwd, launch))
        })
    }

    /// Reopens closed `session` as a new tab of the workspace of `git`'s repo, as [`Model::reopen_closed`] does. A
    /// repo with no workspace gets one, detached, with this tab as its first. Returns the workspace; `None`, with no
    /// change, if the session is unknown.
    pub fn reopen_closed_in_repo(
        &mut self,
        git: &GitContext,
        session: SessionId,
        rerun: bool,
        launch: Option<Launch>,
        now_unix: UnixSeconds,
    ) -> Option<(WorkspaceId, Vec<Effect>)> {
        checked!(self, {
            if !self.recently.items().iter().any(|r| r.id == session) {
                return None;
            }
            let ws = self
                .repo_workspace(&git.repo)
                .unwrap_or_else(|| self.create_repo_workspace(git, now_unix));
            Some((ws, self.reopen_closed(ws, session, rerun, launch)))
        })
    }

    /// Moves terminal `t` to `dest`: its tab when it is alone in it, otherwise it leaves its split and becomes a new
    /// last tab, active and focused. Nothing is killed or recorded. `None` (and no change) for an unknown or scratch
    /// terminal, a destination equal to the source or unknown, `Repo` without a git context, or the source's only
    /// terminal in its only tab. Returns the destination workspace.
    pub fn move_terminal_to_workspace(
        &mut self,
        t: TerminalId,
        dest: WorkspaceDest,
        now_unix: UnixSeconds,
    ) -> Option<(WorkspaceId, Vec<Effect>)> {
        checked!(self, {
            let src = self.workspaces.values().find(|wk| {
                wk.tabs
                    .iter()
                    .any(|tab| tab.layout.terminals().contains(&t))
            })?;
            let from = src.id;
            let tab = src
                .tabs
                .iter()
                .find(|tab| tab.layout.terminals().contains(&t))?;
            if alone_in(src, t) {
                return None;
            }
            let alone = tab.layout.terminals().len() == 1;
            let tab_id = tab.id;
            let git = self.git_of(t).cloned();
            let to = self.resolve_dest(from, dest, git.as_ref(), now_unix)?;
            let moved = if alone {
                self.take_tab(from, tab_id)?
            } else {
                self.remove_from_layout(from, t);
                Tab {
                    id: self.ids.next(),
                    layout: Layout::leaf(t),
                    focused: t,
                    custom_title: None,
                }
            };
            self.append_active(to, moved);
            Some((to, Self::both_changed(from, to)))
        })
    }

    /// Moves `tab` of `from` to `dest` as its last, active tab. `Repo` resolves through the tab's focused terminal.
    /// `None` (and no change) when `from` or `tab` is unknown, the destination equals the source or is unknown,
    /// `Repo` has no git context, or `tab` is the source's only tab.
    pub fn move_tab_to(
        &mut self,
        from: WorkspaceId,
        tab: TabId,
        dest: WorkspaceDest,
        now_unix: UnixSeconds,
    ) -> Option<(WorkspaceId, Vec<Effect>)> {
        checked!(self, {
            let src = self.workspaces.get(&from)?;
            let found = src.tabs.iter().find(|t| t.id == tab)?;
            if src.tabs.len() < 2 {
                return None;
            }
            let git = self.git_of(found.focused).cloned();
            let to = self.resolve_dest(from, dest, git.as_ref(), now_unix)?;
            let fx = self.move_tab_to_workspace(from, tab, to, None, now_unix);
            Some((to, fx))
        })
    }

    /// Shows workspace `to` in window `w`. A detached `to` replaces `w`'s workspace, which is detached. A `to` shown in
    /// another window swaps the two: that window shows `w`'s former workspace and its id is returned. `None` when `w`
    /// shows nothing, `to` is unknown, or `to` is already `w`'s.
    pub fn switch_window(
        &mut self,
        w: WindowId,
        to: WorkspaceId,
        now_unix: UnixSeconds,
    ) -> Option<(Option<WindowId>, Vec<Effect>)> {
        checked!(self, {
            let cur = self.shown_workspace(w)?;
            let other = self.workspaces.get(&to)?.shown_in;
            if cur == to {
                return None;
            }
            let swapped = if let Some(w2) = other {
                for (id, win) in [(to, w), (cur, w2)] {
                    if let Some(wk) = self.workspaces.get_mut(&id) {
                        wk.shown_in = Some(win);
                        if let Some(scratch) = &mut wk.scratch {
                            scratch.shown = false;
                        }
                    }
                }
                Some(w2)
            } else {
                self.detach_workspace(cur, now_unix);
                self.attach_window_to(w, to)?;
                None
            };
            Some((swapped, Self::both_changed(cur, to)))
        })
    }

    /// Detaches `w`'s workspace and shows a new one with one tab in `cwd`, running `launch`. `None` when `w` shows
    /// nothing.
    pub fn switch_window_to_new(
        &mut self,
        w: WindowId,
        cwd: Option<String>,
        launch: Launch,
        now_unix: UnixSeconds,
    ) -> Option<(WorkspaceId, Vec<Effect>)> {
        checked!(self, {
            let cur = self.shown_workspace(w)?;
            self.detach_workspace(cur, now_unix);
            // Never refused: `cur` was the only workspace in `w` (invariant 2), so `w` now shows none.
            let (ws, mut fx) = self.attach_window_to_new(w, cwd, launch)?;
            push_unique(&mut fx, Effect::WorkspaceChanged(cur));
            Some((ws, fx))
        })
    }

    /// The workspace shown in window `w`.
    pub(super) fn shown_workspace(&self, w: WindowId) -> Option<WorkspaceId> {
        self.workspaces
            .values()
            .find(|wk| wk.shown_in == Some(w))
            .map(|wk| wk.id)
    }

    /// The git context of terminal `t`, if known.
    fn git_of(&self, t: TerminalId) -> Option<&GitContext> {
        self.terminals.get(&t)?.context.as_ref()?.git.as_ref()
    }

    /// Resolves `dest` for something leaving `from`, creating a new or repo workspace only when the move can proceed.
    /// `None` when the destination is `from`, unknown, or `Repo` without `git`.
    fn resolve_dest(
        &mut self,
        from: WorkspaceId,
        dest: WorkspaceDest,
        git: Option<&GitContext>,
        now_unix: UnixSeconds,
    ) -> Option<WorkspaceId> {
        match dest {
            WorkspaceDest::Existing(to) => {
                (to != from && self.workspaces.contains_key(&to)).then_some(to)
            }
            WorkspaceDest::New => Some(self.create_workspace(None, Some(now_unix))),
            WorkspaceDest::Repo => {
                let git = git?;
                match self.repo_workspace(&git.repo) {
                    Some(to) => (to != from).then_some(to),
                    None => Some(self.create_repo_workspace(git, now_unix)),
                }
            }
        }
    }

    /// Appends `tab` to `ws` and makes it the active tab.
    fn append_active(&mut self, ws: WorkspaceId, tab: Tab) {
        if let Some(wk) = self.workspaces.get_mut(&ws) {
            wk.tabs.push(tab);
            wk.active_tab = wk.tabs.len() - 1;
        }
    }

    fn both_changed(a: WorkspaceId, b: WorkspaceId) -> Vec<Effect> {
        vec![Effect::WorkspaceChanged(a), Effect::WorkspaceChanged(b)]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::context::{Branch, GitContext, RepoId, TerminalContext};
    use crate::ids::{TabId, TerminalId};
    use crate::layout::SplitDir;
    use crate::lifecycle::test_support::{ctx, first_terminal, spawned, two_windows, w};
    use crate::lifecycle::{Effect, Model};
    use crate::model::Launch;

    fn rid(repo: &str) -> RepoId {
        RepoId::new(format!("{repo}/.git"))
    }

    fn tab_ids(m: &Model, ws: WorkspaceId) -> Vec<TabId> {
        m.workspace(ws).unwrap().tabs.iter().map(|t| t.id).collect()
    }

    const NONE: [Effect; 0] = [];

    fn has_kill(fx: &[Effect]) -> bool {
        fx.iter().any(|e| matches!(e, Effect::KillTerminal(_)))
    }

    /// Starts a terminal in `git`'s repo as a new tab of `ws` and moves it to the repo's workspace, which it returns.
    fn into_repo(
        m: &mut Model,
        ws: WorkspaceId,
        git: GitContext,
        now_unix: UnixSeconds,
    ) -> WorkspaceId {
        let t = spawned(&m.new_tab(ws, None))[0];
        m.set_context(t, TerminalContext { git: Some(git) });
        let (to, _) = m
            .move_terminal_to_workspace(t, WorkspaceDest::Repo, now_unix)
            .unwrap();
        to
    }

    /// Splits workspace `a`'s first terminal; returns (original, new).
    fn split_a(m: &mut Model, a: WorkspaceId) -> (TerminalId, TerminalId) {
        let t0 = first_terminal(m, a);
        let fx = m.split(a, t0, SplitDir::Right, None);
        (t0, spawned(&fx)[0])
    }

    #[test]
    fn rename_workspace_trims_and_marks_renamed() {
        let (mut m, a, _) = two_windows();
        let fx = m.rename_workspace(a, "  build ".into());
        assert_eq!(fx, vec![Effect::WorkspaceChanged(a)]);
        let wk = m.workspace(a).unwrap();
        assert_eq!(wk.name, "build");
        assert!(wk.renamed);
        assert_eq!(m.rename_workspace(a, "   ".into()), NONE);
        assert_eq!(m.rename_workspace(a, String::new()), NONE);
        assert_eq!(m.rename_workspace(WorkspaceId::from(999), "x".into()), NONE);
        assert_eq!(m.workspace(a).unwrap().name, "build");
    }

    #[test]
    fn workspace_names_never_exceed_the_cap() {
        let (mut m, a, b) = two_windows();
        let long = "\u{e9}".repeat(MAX_WORKSPACE_NAME + 44);
        // A repo name over the cap for three repos (the third through
        // adoption): each gets a distinct name within the cap.
        let long_git = |repo: &str| GitContext {
            repo: rid(repo),
            repo_name: long.clone(),
            worktree: None,
            branch: Branch::Unknown,
        };
        let first = into_repo(&mut m, a, long_git("/r/1"), UnixSeconds(1));
        let second = into_repo(&mut m, a, long_git("/r/2"), UnixSeconds(1));
        let t = first_terminal(&m, b);
        m.set_context(
            t,
            TerminalContext {
                git: Some(long_git("/r/3")),
            },
        );
        assert_eq!(m.adopt_repo(b), vec![Effect::WorkspaceChanged(b)]);
        let names: Vec<String> = [first, second, b]
            .iter()
            .map(|ws| m.workspace(*ws).unwrap().name.clone())
            .collect();
        assert_eq!(names[0], "\u{e9}".repeat(MAX_WORKSPACE_NAME));
        for name in &names {
            assert!(name.chars().count() <= MAX_WORKSPACE_NAME, "{name}");
        }
        assert!(
            names[1].ends_with("\u{e9}-2") && names[2].ends_with("\u{e9}-3"),
            "{names:?}"
        );
        // A user's name is cut too.
        m.rename_workspace(a, long);
        assert_eq!(
            m.workspace(a).unwrap().name,
            "\u{e9}".repeat(MAX_WORKSPACE_NAME)
        );
    }

    #[test]
    fn adopt_repo_names_a_fresh_workspace_after_its_repo() {
        let (mut m, _a, b) = two_windows();
        let t = first_terminal(&m, b);
        m.set_context(t, ctx("/r/jetty"));
        let fx = m.adopt_repo(b);
        assert_eq!(fx, vec![Effect::WorkspaceChanged(b)]);
        let wk = m.workspace(b).unwrap();
        assert_eq!(wk.name, "jetty");
        assert_eq!(wk.repo, Some(rid("/r/jetty")));
        assert!(!wk.renamed);
    }

    #[test]
    fn adopt_repo_needs_one_terminal_and_a_free_repo() {
        let (mut m, a, b) = two_windows();
        // Two terminals in `a`: no change.
        let (t0, t1) = split_a(&mut m, a);
        m.set_context(t0, ctx("/r/jetty"));
        m.set_context(t1, ctx("/r/jetty"));
        let before = m.workspace(a).unwrap().clone();
        assert_eq!(m.adopt_repo(a), NONE);
        assert_eq!(m.workspace(a), Some(&before));
        // `b` adopts; a second workspace with the same repo may not.
        let tb = first_terminal(&m, b);
        m.set_context(tb, ctx("/r/jetty"));
        let (c, _) = m.attach_window(w(3)).unwrap();
        let tc = first_terminal(&m, c);
        m.set_context(tc, ctx("/r/jetty"));
        assert_ne!(m.adopt_repo(b), NONE);
        let before = m.workspace(c).unwrap().clone();
        assert_eq!(m.adopt_repo(c), NONE);
        assert_eq!(m.workspace(c), Some(&before));
        // A second call on `b`: no change.
        assert_eq!(m.adopt_repo(b), NONE);
        // No context at all, or an unknown workspace: no change.
        assert_eq!(m.adopt_repo(WorkspaceId::from(999)), NONE);
    }

    #[test]
    fn adopt_repo_keeps_a_renamed_name() {
        let (mut m, _a, b) = two_windows();
        let t = first_terminal(&m, b);
        m.set_context(t, ctx("/r/jetty"));
        m.rename_workspace(b, "mine".into());
        assert_ne!(m.adopt_repo(b), NONE);
        let wk = m.workspace(b).unwrap();
        assert_eq!(wk.name, "mine");
        assert_eq!(wk.repo, Some(rid("/r/jetty")));
    }

    #[test]
    fn adopt_repo_follows_a_lone_terminal_into_another_repo() {
        let (mut m, _a, b) = two_windows();
        let t = first_terminal(&m, b);
        m.set_context(t, ctx("/r/jetty"));
        m.adopt_repo(b);
        m.set_context(t, ctx("/r/other"));
        assert_eq!(m.adopt_repo(b), vec![Effect::WorkspaceChanged(b)]);
        let wk = m.workspace(b).unwrap();
        assert_eq!(wk.name, "other");
        assert_eq!(wk.repo, Some(rid("/r/other")));
        assert!(!wk.renamed);
        // Back again: it follows back, and takes its old name.
        m.set_context(t, ctx("/r/jetty"));
        assert_ne!(m.adopt_repo(b), NONE);
        assert_eq!(m.workspace(b).unwrap().name, "jetty");
    }

    #[test]
    fn adopt_repo_keeps_the_repo_when_the_lone_terminal_leaves_every_repo() {
        let (mut m, _a, b) = two_windows();
        let t = first_terminal(&m, b);
        m.set_context(t, ctx("/r/jetty"));
        m.adopt_repo(b);
        m.set_context(t, TerminalContext { git: None });
        let before = m.workspace(b).unwrap().clone();
        assert_eq!(m.adopt_repo(b), NONE);
        assert_eq!(m.workspace(b), Some(&before));
    }

    #[test]
    fn adopt_repo_does_not_follow_into_a_repo_with_a_workspace() {
        let (mut m, _a, b) = two_windows();
        let (c, _) = m.attach_window(w(3)).unwrap();
        let tc = first_terminal(&m, c);
        m.set_context(tc, ctx("/r/other"));
        assert_ne!(m.adopt_repo(c), NONE);
        let t = first_terminal(&m, b);
        m.set_context(t, ctx("/r/jetty"));
        m.adopt_repo(b);
        m.set_context(t, ctx("/r/other"));
        let before = m.workspace(b).unwrap().clone();
        assert_eq!(m.adopt_repo(b), NONE);
        assert_eq!(m.workspace(b), Some(&before));
    }

    #[test]
    fn adopt_repo_follows_but_keeps_a_renamed_name() {
        let (mut m, _a, b) = two_windows();
        let t = first_terminal(&m, b);
        m.set_context(t, ctx("/r/jetty"));
        m.adopt_repo(b);
        m.rename_workspace(b, "mine".into());
        m.set_context(t, ctx("/r/other"));
        assert_ne!(m.adopt_repo(b), NONE);
        let wk = m.workspace(b).unwrap();
        assert_eq!(wk.name, "mine");
        assert_eq!(wk.repo, Some(rid("/r/other")));
    }

    #[test]
    fn adopt_repo_avoids_taken_names() {
        let (mut m, a, b) = two_windows();
        m.rename_workspace(a, "jetty".into());
        let t = first_terminal(&m, b);
        m.set_context(t, ctx("/r/jetty"));
        m.adopt_repo(b);
        assert_eq!(m.workspace(b).unwrap().name, "jetty-2");
    }

    #[test]
    fn repo_workspace_names_avoid_taken_names() {
        let (mut m, a, _b) = two_windows();
        m.rename_workspace(a, "jetty".into());
        let ws = into_repo(&mut m, a, ctx("/r/jetty").git.unwrap(), UnixSeconds(7));
        assert_eq!(m.workspace(ws).unwrap().name, "jetty-2");
        let ws3 = into_repo(&mut m, a, ctx("/q/jetty").git.unwrap(), UnixSeconds(7));
        assert_eq!(m.workspace(ws3).unwrap().name, "jetty-3");
        let wk = m.workspace(ws).unwrap();
        assert_eq!(wk.repo, Some(rid("/r/jetty")));
        assert_eq!(wk.shown_in, None);
        assert_eq!(wk.detached_at, Some(UnixSeconds(7)));
        assert_eq!(wk.tabs.len(), 1);
        assert_eq!(m.repo_workspace(&rid("/r/jetty")), Some(ws));
        assert_eq!(m.repo_workspace(&rid("/none")), None);
        let ids: Vec<_> = m.workspaces().map(|wk| wk.id).collect();
        assert!(ids.windows(2).all(|p| p[0] < p[1]));
        assert_eq!(ids.len(), 4);
    }

    #[test]
    fn a_new_tab_in_a_repo_makes_its_workspace_once() {
        let (mut m, _a, _b) = two_windows();
        let git = ctx("/r/jetty").git.unwrap();
        let (ws, fx) = m.new_tab_in_repo(
            &git,
            Some("/r/jetty".into()),
            Launch::default(),
            UnixSeconds(7),
        );
        let wk = m.workspace(ws).unwrap();
        assert_eq!(
            (wk.name.as_str(), wk.repo.as_ref()),
            ("jetty", Some(&git.repo))
        );
        assert_eq!(
            (wk.tabs.len(), wk.shown_in, wk.detached_at),
            (1, None, Some(UnixSeconds(7)))
        );
        assert_eq!(spawned(&fx), vec![first_terminal(&m, ws)]);
        let (again, _) = m.new_tab_in_repo(&git, None, Launch::default(), UnixSeconds(8));
        assert_eq!(again, ws);
        assert_eq!(m.workspace(ws).unwrap().tabs.len(), 2);
        assert_eq!(m.workspace(ws).unwrap().active_tab, 1);
        assert_eq!(m.workspaces().count(), 3);
    }

    #[test]
    fn move_terminal_out_of_a_split_makes_a_tab() {
        let (mut m, a, b) = two_windows();
        let (t0, t1) = split_a(&mut m, a);
        let tab_a = tab_ids(&m, a)[0];
        let (ws, fx) = m
            .move_terminal_to_workspace(t1, WorkspaceDest::Existing(b), UnixSeconds(5))
            .unwrap();
        assert_eq!(ws, b);
        assert!(fx.contains(&Effect::WorkspaceChanged(a)));
        assert!(fx.contains(&Effect::WorkspaceChanged(b)));
        assert!(!has_kill(&fx));
        let src = m.workspace(a).unwrap();
        assert_eq!(src.tabs[0].id, tab_a);
        assert_eq!(src.tabs[0].layout.terminals(), vec![t0]);
        assert_eq!(src.tabs[0].focused, t0);
        let dst = m.workspace(b).unwrap();
        assert_eq!(dst.tabs.len(), 2);
        assert_eq!(dst.active_tab, 1);
        let moved = dst.tabs.last().unwrap();
        assert_eq!(moved.layout.terminals(), vec![t1]);
        assert_eq!(moved.focused, t1);
        assert_eq!(moved.custom_title, None);
        assert!(m.terminal(t1).is_some());
        assert_eq!(m.recently_closed(), []);
    }

    #[test]
    fn move_lone_terminal_moves_its_tab() {
        let (mut m, a, b) = two_windows();
        let tab = tab_ids(&m, a)[1];
        m.rename_tab(a, tab, Some("keep".into()));
        let t = m.workspace(a).unwrap().tabs[1].focused;
        let (ws, fx) = m
            .move_terminal_to_workspace(t, WorkspaceDest::Existing(b), UnixSeconds(5))
            .unwrap();
        assert_eq!(ws, b);
        assert!(!has_kill(&fx));
        assert_eq!(m.workspace(a).unwrap().tabs.len(), 1);
        let dst = m.workspace(b).unwrap();
        assert_eq!(dst.tabs.last().unwrap().id, tab);
        assert_eq!(dst.active_tab, 1);
        assert_eq!(dst.tabs[1].custom_title.as_deref(), Some("keep"));
    }

    #[test]
    fn move_terminal_to_new_workspace_is_detached() {
        let (mut m, a, _b) = two_windows();
        let t = m.workspace(a).unwrap().tabs[1].focused;
        let (ws, _) = m
            .move_terminal_to_workspace(t, WorkspaceDest::New, UnixSeconds(9))
            .unwrap();
        let wk = m.workspace(ws).unwrap();
        assert_eq!(wk.shown_in, None);
        assert_eq!(wk.detached_at, Some(UnixSeconds(9)));
        assert_eq!(wk.tabs.len(), 1);
    }

    #[test]
    fn move_terminal_to_repo_creates_then_reuses_the_repo_workspace() {
        let (mut m, a, _b) = two_windows();
        let t0 = first_terminal(&m, a);
        let t1 = m.workspace(a).unwrap().tabs[1].focused;
        m.set_context(t0, ctx("/r/jetty"));
        m.set_context(t1, ctx("/r/jetty"));
        let (ws, _) = m
            .move_terminal_to_workspace(t1, WorkspaceDest::Repo, UnixSeconds(5))
            .unwrap();
        let wk = m.workspace(ws).unwrap();
        assert_eq!(wk.name, "jetty");
        assert_eq!(wk.repo, Some(rid("/r/jetty")));
        assert_eq!(wk.shown_in, None);
        // Second terminal of the same repo: split off then move.
        let fx = m.split(a, t0, SplitDir::Right, None);
        let t2 = spawned(&fx)[0];
        m.set_context(t2, ctx("/r/jetty"));
        let (again, _) = m
            .move_terminal_to_workspace(t2, WorkspaceDest::Repo, UnixSeconds(6))
            .unwrap();
        assert_eq!(again, ws);
        assert_eq!(m.workspace(ws).unwrap().tabs.len(), 2);
        assert_eq!(m.workspaces().filter(|w| w.repo.is_some()).count(), 1);
    }

    #[test]
    fn move_only_tab_is_refused() {
        let (mut m, _a, b) = two_windows();
        let t = first_terminal(&m, b);
        let tab = tab_ids(&m, b)[0];
        let before = m.workspace(b).unwrap().clone();
        assert!(
            m.move_terminal_to_workspace(t, WorkspaceDest::New, UnixSeconds(5))
                .is_none()
        );
        assert!(
            m.move_tab_to(b, tab, WorkspaceDest::New, UnixSeconds(5))
                .is_none()
        );
        assert_eq!(m.workspace(b), Some(&before));
        assert_eq!(m.workspaces().count(), 2);
    }

    #[test]
    fn move_scratch_or_without_repo_is_refused() {
        let (mut m, a, b) = two_windows();
        let fx = m.toggle_scratch(a, None);
        let scr = spawned(&fx)[0];
        let t = m.workspace(a).unwrap().tabs[1].focused;
        let before = m.workspace(a).unwrap().clone();
        assert!(
            m.move_terminal_to_workspace(scr, WorkspaceDest::Existing(b), UnixSeconds(5))
                .is_none()
        );
        // No git context.
        assert!(
            m.move_terminal_to_workspace(t, WorkspaceDest::Repo, UnixSeconds(5))
                .is_none()
        );
        // Same source, unknown destination, unknown terminal.
        assert!(
            m.move_terminal_to_workspace(t, WorkspaceDest::Existing(a), UnixSeconds(5))
                .is_none()
        );
        assert!(
            m.move_terminal_to_workspace(
                t,
                WorkspaceDest::Existing(WorkspaceId::from(999)),
                UnixSeconds(5)
            )
            .is_none()
        );
        assert!(
            m.move_terminal_to_workspace(TerminalId::from(999), WorkspaceDest::New, UnixSeconds(5))
                .is_none()
        );
        // The repo workspace is the source itself.
        m.set_context(t, ctx("/r/jetty"));
        m.adopt_repo(a); // two terminals in `a`: refused, so set the repo by hand.
        m.workspaces.get_mut(&a).unwrap().repo = Some(rid("/r/jetty"));
        let count = m.workspaces().count();
        assert!(
            m.move_terminal_to_workspace(t, WorkspaceDest::Repo, UnixSeconds(5))
                .is_none()
        );
        assert_eq!(m.workspaces().count(), count);
        assert_eq!(m.workspace(a).unwrap().tabs.len(), before.tabs.len());
    }

    #[test]
    fn move_tab_to_resolves_destinations() {
        let (mut m, a, b) = two_windows();
        let tab = tab_ids(&m, a)[1];
        let (ws, _) = m
            .move_tab_to(a, tab, WorkspaceDest::Existing(b), UnixSeconds(5))
            .unwrap();
        assert_eq!(ws, b);
        assert_eq!(m.workspace(b).unwrap().tabs.last().unwrap().id, tab);
        // Back, then to a repo workspace through the focused terminal.
        let t = m.workspace(b).unwrap().tabs[1].focused;
        m.set_context(t, ctx("/r/jetty"));
        let (rws, _) = m
            .move_tab_to(b, tab, WorkspaceDest::Repo, UnixSeconds(6))
            .unwrap();
        assert_eq!(m.workspace(rws).unwrap().name, "jetty");
        assert_eq!(m.workspace(rws).unwrap().tabs[0].id, tab);
        // Refusals: same workspace, unknown tab.
        m.new_tab(b, None);
        let other = tab_ids(&m, b)[1];
        assert!(
            m.move_tab_to(b, other, WorkspaceDest::Existing(b), UnixSeconds(7))
                .is_none()
        );
        assert!(
            m.move_tab_to(b, other, WorkspaceDest::Repo, UnixSeconds(7))
                .is_none()
        );
        let (neww, _) = m
            .move_tab_to(b, other, WorkspaceDest::New, UnixSeconds(7))
            .unwrap();
        assert_eq!(m.workspace(neww).unwrap().tabs[0].id, other);
    }

    #[test]
    fn switch_to_a_detached_workspace() {
        let (mut m, a, b) = two_windows();
        let (c, _) = m.attach_window(w(3)).unwrap();
        m.detach_window(w(3), UnixSeconds(2));
        let fx = m.toggle_scratch(a, None);
        let scr = spawned(&fx)[0];
        let (swapped, fx) = m.switch_window(w(1), c, UnixSeconds(10)).unwrap();
        assert_eq!(swapped, None);
        assert!(fx.contains(&Effect::WorkspaceChanged(a)));
        assert!(fx.contains(&Effect::WorkspaceChanged(c)));
        let old = m.workspace(a).unwrap();
        assert_eq!(old.shown_in, None);
        assert_eq!(old.detached_at, Some(UnixSeconds(10)));
        assert!(!old.scratch.unwrap().shown);
        assert_eq!(old.scratch.unwrap().terminal, scr);
        let new = m.workspace(c).unwrap();
        assert_eq!(new.shown_in, Some(w(1)));
        assert_eq!(new.detached_at, None);
        let (next, _) = m.attach_window(w(4)).unwrap();
        assert_eq!(next, a);
        assert_ne!(next, b);
    }

    #[test]
    fn switch_to_a_workspace_shown_elsewhere_swaps() {
        let (mut m, a, b) = two_windows();
        m.toggle_scratch(a, None);
        m.toggle_scratch(b, None);
        let (other, fx) = m.switch_window(w(1), b, UnixSeconds(10)).unwrap();
        assert_eq!(other, Some(w(2)));
        assert!(fx.contains(&Effect::WorkspaceChanged(a)));
        assert!(fx.contains(&Effect::WorkspaceChanged(b)));
        assert_eq!(m.workspace(b).unwrap().shown_in, Some(w(1)));
        assert_eq!(m.workspace(a).unwrap().shown_in, Some(w(2)));
        assert!(!m.workspace(a).unwrap().scratch.unwrap().shown);
        assert!(!m.workspace(b).unwrap().scratch.unwrap().shown);
        assert_eq!(m.workspace(a).unwrap().detached_at, None);
        // No detached workspace appeared.
        let (fresh, _) = m.attach_window(w(3)).unwrap();
        assert_ne!(fresh, a);
        assert_ne!(fresh, b);
    }

    #[test]
    fn switch_to_unknown_or_current_is_refused() {
        let (mut m, a, _b) = two_windows();
        assert!(m.switch_window(w(1), a, UnixSeconds(5)).is_none());
        assert!(
            m.switch_window(w(1), WorkspaceId::from(999), UnixSeconds(5))
                .is_none()
        );
        let (c, _) = m.attach_window(w(3)).unwrap();
        m.detach_window(w(3), UnixSeconds(2));
        assert!(m.switch_window(w(9), c, UnixSeconds(5)).is_none());
        assert!(
            m.switch_window_to_new(w(9), None, Launch::default(), UnixSeconds(5))
                .is_none()
        );
        assert_eq!(m.workspace(c).unwrap().shown_in, None);
        assert_eq!(m.workspace(a).unwrap().shown_in, Some(w(1)));
    }

    #[test]
    fn switch_to_new_detaches_and_starts_one_tab() {
        let (mut m, a, _b) = two_windows();
        let (ws, fx) = m
            .switch_window_to_new(
                w(1),
                Some("/work".into()),
                Launch::default(),
                UnixSeconds(10),
            )
            .unwrap();
        assert_ne!(ws, a);
        assert_eq!(m.workspace(a).unwrap().shown_in, None);
        assert_eq!(m.workspace(a).unwrap().detached_at, Some(UnixSeconds(10)));
        let wk = m.workspace(ws).unwrap();
        assert_eq!(wk.shown_in, Some(w(1)));
        assert_eq!(wk.tabs.len(), 1);
        let spawns: Vec<_> = fx
            .iter()
            .filter_map(|e| match e {
                Effect::SpawnTerminal { cwd, .. } => Some(cwd.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(spawns, vec![Some("/work".to_owned())]);
        assert!(fx.contains(&Effect::WorkspaceChanged(a)));
    }

    #[test]
    fn offer_skips_a_terminal_already_in_its_repo_workspace() {
        let (mut m, _a, b) = two_windows();
        let t = first_terminal(&m, b);
        m.set_context(t, ctx("/r/a"));
        m.adopt_repo(b);
        // A second terminal, so `t` is not alone in its workspace.
        m.split(b, t, SplitDir::Right, None);
        let ch = m.set_context(t, ctx("/r/b")).unwrap();
        assert_eq!(ch.offer, ctx("/r/b").git);
        let ch = m.set_context(t, ctx("/r/a")).unwrap();
        assert!(ch.repo_changed);
        assert_eq!(ch.offer, None);
    }
}
