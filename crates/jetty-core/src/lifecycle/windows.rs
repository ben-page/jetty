//! Moving tabs between workspaces and attaching a named or new workspace.

use super::{Effect, Model, push_unique};
use crate::ids::{TabId, WindowId, WorkspaceId};
use crate::model::Launch;

impl Model {
    /// Moves `tab` out of `from` into a new detached workspace for a new
    /// window. `None` (and no change) when `from` or `tab` is unknown or `tab`
    /// is `from`'s only tab.
    pub fn move_tab_to_new_workspace(
        &mut self,
        from: WorkspaceId,
        tab: TabId,
        now_unix: u64,
    ) -> Option<(WorkspaceId, Vec<Effect>)> {
        checked!(self, {
            let src = self.workspaces.get(&from)?;
            if src.tabs.len() < 2 || !src.tabs.iter().any(|t| t.id == tab) {
                return None;
            }
            let moved = self.take_tab(from, tab)?;
            let ws = self.create_workspace(None, Some(now_unix));
            if let Some(wk) = self.workspaces.get_mut(&ws) {
                wk.tabs.push(moved);
            }
            Some((
                ws,
                vec![Effect::WorkspaceChanged(from), Effect::WorkspaceChanged(ws)],
            ))
        })
    }

    /// Moves `tab` from `from` to `to` at `index` (clamped; `None` appends) and
    /// makes it `to`'s active tab. Refused (no effects) when either is
    /// unknown, `from == to`, or `tab` is not in `from`. A source left with no
    /// tabs is retired (its window closes).
    pub fn move_tab_to_workspace(
        &mut self,
        from: WorkspaceId,
        tab: TabId,
        to: WorkspaceId,
        index: Option<usize>,
        now_unix: u64,
    ) -> Vec<Effect> {
        checked!(self, {
            let known = from != to
                && self.workspaces.contains_key(&to)
                && self
                    .workspaces
                    .get(&from)
                    .is_some_and(|wk| wk.tabs.iter().any(|t| t.id == tab));
            if !known {
                return Vec::new();
            }
            let Some(moved) = self.take_tab(from, tab) else {
                return Vec::new();
            };
            if let Some(dst) = self.workspaces.get_mut(&to) {
                let at = index.map_or(dst.tabs.len(), |i| i.min(dst.tabs.len()));
                dst.tabs.insert(at, moved);
                dst.active_tab = at;
            }
            let mut fx = Vec::new();
            self.retire_if_empty(from, now_unix, &mut fx);
            if self.workspaces.contains_key(&from) {
                push_unique(&mut fx, Effect::WorkspaceChanged(from));
            }
            push_unique(&mut fx, Effect::WorkspaceChanged(to));
            fx
        })
    }

    /// Shows detached workspace `ws` in window `w`. `None` (and no change)
    /// when `ws` is unknown or shown elsewhere, or `w` already shows a
    /// workspace.
    pub fn attach_window_to(&mut self, w: WindowId, ws: WorkspaceId) -> Option<Vec<Effect>> {
        checked!(self, {
            if self.shown_workspace(w).is_some() {
                return None;
            }
            let pos = self.detached.iter().position(|d| *d == ws)?;
            let wk = self.workspaces.get_mut(&ws)?;
            wk.shown_in = Some(w);
            wk.detached_at = None;
            self.detached.remove(pos);
            Some(vec![Effect::WorkspaceChanged(ws)])
        })
    }

    /// Shows a new generated-name workspace with one tab started in
    /// `cwd` in window `w` (New Window), running `launch`. Never takes a
    /// detached workspace. `None` (and no change) when `w` already shows a
    /// workspace.
    pub fn attach_window_to_new(
        &mut self,
        w: WindowId,
        cwd: Option<String>,
        launch: Launch,
    ) -> Option<(WorkspaceId, Vec<Effect>)> {
        checked!(self, {
            if self.shown_workspace(w).is_some() {
                return None;
            }
            let id = self.create_workspace(Some(w), None);
            let mut fx = self.new_tab_with(id, cwd, launch);
            push_unique(&mut fx, Effect::WorkspaceChanged(id));
            Some((id, fx))
        })
    }

    /// Removes `tab` from `ws`, keeping its active tab in range.
    pub(super) fn take_tab(&mut self, ws: WorkspaceId, tab: TabId) -> Option<crate::model::Tab> {
        let wk = self.workspaces.get_mut(&ws)?;
        let idx = wk.tabs.iter().position(|t| t.id == tab)?;
        let moved = wk.tabs.remove(idx);
        if idx < wk.active_tab {
            wk.active_tab -= 1;
        }
        wk.active_tab = wk.active_tab.min(wk.tabs.len().saturating_sub(1));
        Some(moved)
    }
}

#[cfg(test)]
mod tests {
    use crate::ids::{TabId, WorkspaceId};
    use crate::layout::SplitDir;
    use crate::lifecycle::test_support::{first_terminal, spawned, two_windows, w};
    use crate::lifecycle::{Effect, Model};
    use crate::model::Launch;

    const NONE: [Effect; 0] = [];

    fn tab_ids(m: &Model, ws: WorkspaceId) -> Vec<TabId> {
        m.workspace(ws).unwrap().tabs.iter().map(|t| t.id).collect()
    }

    #[test]
    fn move_tab_to_new_workspace_creates_a_detached_workspace() {
        let (mut m, a, b) = two_windows();
        let tab = tab_ids(&m, a)[1];
        let (ws, fx) = m.move_tab_to_new_workspace(a, tab, 5).unwrap();
        let wk = m.workspace(ws).unwrap();
        assert_ne!(wk.name, m.workspace(a).unwrap().name);
        assert_ne!(wk.name, m.workspace(b).unwrap().name);
        assert_eq!(tab_ids(&m, ws), vec![tab]);
        assert_eq!(wk.shown_in, None);
        assert_eq!(m.workspace(a).unwrap().tabs.len(), 1);
        assert!(fx.contains(&Effect::WorkspaceChanged(a)));
    }

    #[test]
    fn moved_tab_workspace_waits_detached_for_its_window() {
        let (mut m, a, _b) = two_windows();
        let tab = tab_ids(&m, a)[1];
        let (ws, _) = m.move_tab_to_new_workspace(a, tab, 5).unwrap();
        let (got, _) = m.attach_window(w(9), 6).unwrap();
        assert_eq!(got, ws);
        assert_eq!(m.workspace(ws).unwrap().shown_in, Some(w(9)));
    }

    #[test]
    fn move_only_tab_to_new_workspace_is_refused() {
        let (mut m, _a, b) = two_windows();
        let tab = tab_ids(&m, b)[0];
        let before = m.workspace(b).unwrap().clone();
        assert!(m.move_tab_to_new_workspace(b, tab, 5).is_none());
        assert_eq!(m.workspace(b), Some(&before));
        assert!(
            m.move_tab_to_new_workspace(b, TabId::from(999), 5)
                .is_none()
        );
        assert!(
            m.move_tab_to_new_workspace(WorkspaceId::from(999), tab, 5)
                .is_none()
        );
        // No workspace was created: the next attach adds exactly one.
        let before = m.workspaces.len();
        m.attach_window(w(9), 6).unwrap();
        assert_eq!(m.workspaces.len(), before + 1);
    }

    #[test]
    fn attach_refuses_a_window_that_already_shows_a_workspace() {
        type Attach = fn(&mut Model, WorkspaceId) -> bool;
        let calls: [(&str, Attach); 4] = [
            ("attach_window_with", |m, _| {
                m.attach_window_with(w(1), 5, Some("/x".into()), Launch::default())
                    .is_none()
            }),
            ("attach_window_to", |m, c| {
                m.attach_window_to(w(1), c).is_none()
            }),
            ("attach_window_to_new", |m, _| {
                m.attach_window_to_new(w(1), None, Launch::default())
                    .is_none()
            }),
            ("attach_window", |m, _| m.attach_window(w(1), 5).is_none()),
        ];
        for (name, attach) in calls {
            // Window 1 shows `a`; `c` waits detached, so each call has a workspace it could take.
            let (mut m, a, _b) = two_windows();
            let (c, _) = m.attach_window(w(3), 1).unwrap();
            m.detach_window(w(3), 2);
            let before = (m.workspaces.clone(), m.detached.clone(), m.terminals.len());
            assert!(attach(&mut m, c), "{name} was not refused");
            let after = (m.workspaces.clone(), m.detached.clone(), m.terminals.len());
            assert_eq!(after, before, "{name} changed the model");
            assert_eq!(m.workspace(a).unwrap().shown_in, Some(w(1)));
        }
    }

    #[test]
    fn move_tab_to_workspace_inserts_and_activates() {
        let (mut m, a, b) = two_windows();
        let t0 = first_terminal(&m, a);
        m.split(a, t0, SplitDir::Right, None);
        m.new_tab(a, None);
        m.new_tab(a, None);
        let moved = tab_ids(&m, a)[0];
        m.workspaces.get_mut(&a).unwrap().tabs[0].custom_title = Some("keep".into());
        let snapshot = m.workspace(a).unwrap().tabs[0].clone();
        let b_first = tab_ids(&m, b)[0];

        m.move_tab_to_workspace(a, moved, b, Some(0), 5);
        let wk = m.workspace(b).unwrap();
        assert_eq!(wk.tabs[0], snapshot);
        assert_eq!(wk.active_tab, 0);
        assert_eq!(wk.tabs[1].id, b_first);

        let next = tab_ids(&m, a)[0];
        m.move_tab_to_workspace(a, next, b, None, 5);
        let wk = m.workspace(b).unwrap();
        assert_eq!(wk.tabs.last().unwrap().id, next);
        assert_eq!(wk.active_tab, wk.tabs.len() - 1);

        let far = tab_ids(&m, a)[0];
        m.move_tab_to_workspace(a, far, b, Some(99), 5);
        let wk = m.workspace(b).unwrap();
        assert_eq!(wk.tabs.last().unwrap().id, far);
        assert_eq!(wk.active_tab, wk.tabs.len() - 1);
    }

    #[test]
    fn moving_the_last_tab_retires_the_source() {
        let (mut m, a, b) = two_windows();
        let only = tab_ids(&m, b)[0];
        let fx = m.move_tab_to_workspace(b, only, a, None, 5);
        assert!(fx.contains(&Effect::CloseWindow(w(2))));
        assert!(m.workspace(b).is_none());
        assert!(fx.contains(&Effect::WorkspaceChanged(a)));
        // Not left in the detached list: a later attach creates a fresh workspace.
        let (fresh, _) = m.attach_window(w(3), 6).unwrap();
        assert_ne!(fresh, b);
        assert_ne!(fresh, a);
        assert_eq!(m.workspace(fresh).unwrap().tabs.len(), 1);
    }

    #[test]
    fn moving_the_last_tab_ends_the_sources_scratch_and_saves_its_record() {
        let (mut m, a, b) = two_windows();
        m.toggle_scratch(b, None);
        let s = m.workspace(b).unwrap().scratch.unwrap().terminal;
        m.set_cwd(s, "/work/scratch".into());
        let only = tab_ids(&m, b)[0];
        let fx = m.move_tab_to_workspace(b, only, a, None, 5);
        assert!(fx.contains(&Effect::KillTerminal(s)));
        assert!(fx.contains(&Effect::CloseWindow(w(2))));
        assert_eq!(
            fx.iter()
                .filter(|e| **e == Effect::PersistRecentlyClosed)
                .count(),
            1
        );
        assert!(m.terminal(s).is_none());
        let rec = &m.recently_closed()[0];
        assert_eq!(rec.cwd.as_deref(), Some("/work/scratch"));
        assert_eq!(rec.closed_at_unix, 5);
    }

    #[test]
    fn moving_the_last_tab_without_a_scratch_saves_nothing() {
        let (mut m, a, b) = two_windows();
        let only = tab_ids(&m, b)[0];
        let fx = m.move_tab_to_workspace(b, only, a, None, 5);
        assert!(!fx.contains(&Effect::PersistRecentlyClosed));
        assert_eq!(m.recently_closed().len(), 0);
    }

    #[test]
    fn move_to_same_or_unknown_workspace_is_refused() {
        let (mut m, a, b) = two_windows();
        let (c, _) = m.attach_window(w(3), 1).unwrap();
        let tab_a = tab_ids(&m, a)[0];
        let tab_c = tab_ids(&m, c)[0];
        assert_eq!(m.move_tab_to_workspace(a, tab_a, a, None, 5), NONE);
        assert_eq!(
            m.move_tab_to_workspace(a, tab_a, WorkspaceId::from(999), None, 5),
            NONE
        );
        assert_eq!(m.move_tab_to_workspace(a, tab_c, b, None, 5), NONE);
        assert_eq!(m.workspace(a).unwrap().tabs.len(), 2);
        assert_eq!(m.workspace(b).unwrap().tabs.len(), 1);
        assert_eq!(m.workspace(c).unwrap().tabs.len(), 1);
    }

    #[test]
    fn attach_window_to_takes_a_detached_workspace_only() {
        let (mut m, a, b) = two_windows();
        let (c, _) = m.attach_window(w(3), 1).unwrap();
        m.detach_window(w(3), 7);
        assert!(m.attach_window_to(w(4), a).is_none());
        assert!(m.attach_window_to(w(4), WorkspaceId::from(999)).is_none());
        let fx = m.attach_window_to(w(4), c).unwrap();
        assert!(fx.contains(&Effect::WorkspaceChanged(c)));
        let wk = m.workspace(c).unwrap();
        assert_eq!(wk.shown_in, Some(w(4)));
        assert_eq!(wk.detached_at, None);
        let (fresh, _) = m.attach_window(w(5), 8).unwrap();
        assert_ne!(fresh, c);
        assert_ne!(fresh, b);
    }

    #[test]
    fn attach_window_to_new_creates_a_fresh_workspace_never_a_detached_one() {
        let mut m = Model::new(vec![]);
        m.attach_window(w(1), 1).unwrap();
        let (two, _) = m.attach_window(w(2), 1).unwrap();
        let (three, _) = m.attach_window(w(3), 1).unwrap();
        let only = tab_ids(&m, two)[0];
        m.close_tab(two, only, 2);
        m.detach_window(w(3), 3);

        let (fresh, fx) = m
            .attach_window_to_new(w(4), Some("/work/here".into()), Launch::default())
            .unwrap();

        assert_ne!(fresh, three);
        let wk = m.workspace(fresh).unwrap();
        assert_ne!(wk.name, m.workspace(three).unwrap().name);
        assert_eq!(wk.shown_in, Some(w(4)));
        assert_eq!(wk.detached_at, None);
        assert_eq!(wk.tabs.len(), 1);
        let t = first_terminal(&m, fresh);
        assert_eq!(spawned(&fx), vec![t]);
        assert!(fx.contains(&Effect::SpawnTerminal {
            id: t,
            cwd: Some("/work/here".into()),
            launch: Launch::default(),
        }));
        assert!(fx.contains(&Effect::WorkspaceChanged(fresh)));
        assert_eq!(m.workspace(three).unwrap().shown_in, None);
        let (later, _) = m.attach_window(w(5), 4).unwrap();
        assert_eq!(later, three);
    }

    #[test]
    fn attach_window_to_new_carries_the_launch() {
        let mut m = Model::new(vec![]);
        let launch = Launch {
            command: vec!["claude".into()],
            profile: Some("Claude Code here".into()),
            ..Launch::default()
        };
        let (ws, fx) = m.attach_window_to_new(w(1), None, launch.clone()).unwrap();
        let t = first_terminal(&m, ws);
        assert!(fx.contains(&Effect::SpawnTerminal {
            id: t,
            cwd: None,
            launch
        }));
        assert_eq!(
            m.terminal(t).unwrap().profile.as_deref(),
            Some("Claude Code here")
        );
    }

    #[test]
    fn attach_window_with_reattaching_a_detached_workspace_spawns_nothing() {
        let mut m = Model::new(vec![]);
        let (ws, _) = m.attach_window(w(1), 1).unwrap();
        m.detach_window(w(1), 2);
        let launch = Launch {
            command: vec!["claude".into()],
            ..Launch::default()
        };
        let (again, fx) = m
            .attach_window_with(w(2), 3, Some("/x".into()), launch)
            .unwrap();
        assert_eq!(again, ws);
        assert_eq!(spawned(&fx), vec![]);
    }

    #[test]
    fn attach_window_with_starts_a_new_workspace_in_cwd() {
        let mut m = Model::new(vec![]);
        let (_, fx) = m
            .attach_window_with(w(1), 1, Some("/work".into()), Launch::default())
            .unwrap();
        let cwds: Vec<_> = fx
            .iter()
            .filter_map(|e| match e {
                Effect::SpawnTerminal { cwd, .. } => Some(cwd.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(cwds, vec![Some("/work".to_owned())]);
    }
}
