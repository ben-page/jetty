//! The test-only check of [`Model`]'s invariants (listed on [`Model`]), run after every public mutating call by
//! `checked!`, and the tests that hold the model to them.

use std::collections::{BTreeMap, BTreeSet};

use super::Model;
use crate::ids::TerminalId;
use crate::model::Workspace;

/// Each invariant's number and wording, as [`Model`]'s rustdoc lists them.
const RULES: [&str; 6] = [
    "1 (a workspace is detached exactly when it is in no window, listed once)",
    "2 (a window shows at most one workspace)",
    "3 (a workspace has a tab, and its active tab is one of them)",
    "4 (a tab's focused terminal is one of its panes)",
    "5 (every live terminal is held once, and every held terminal is live)",
    "6 (a repo has at most one workspace)",
];

/// Panics with `invariant <rule>: <detail>` unless `ok`.
fn holds(ok: bool, rule: usize, detail: impl FnOnce() -> String) {
    assert!(ok, "invariant {}: {}", RULES[rule - 1], detail());
}

impl Model {
    /// Panics naming the first broken invariant.
    pub(super) fn check_invariants(&self) {
        for (i, id) in self.detached.iter().enumerate() {
            let in_no_window = self
                .workspaces
                .get(id)
                .is_some_and(|wk| wk.shown_in.is_none());
            holds(in_no_window, 1, || format!("{id:?} is listed as detached"));
            holds(!self.detached[..i].contains(id), 1, || {
                format!("{id:?} is listed twice")
            });
        }
        for wk in self.workspaces.values().filter(|wk| wk.shown_in.is_none()) {
            holds(self.detached.contains(&wk.id), 1, || {
                format!("{:?} is in no window and not listed", wk.id)
            });
        }

        let mut windows = BTreeSet::new();
        for wk in self.workspaces.values() {
            if let Some(w) = wk.shown_in {
                holds(windows.insert(w), 2, || {
                    format!("{w:?} also shows {:?}", wk.id)
                });
            }
        }

        for wk in self.workspaces.values() {
            holds(wk.active_tab < wk.tabs.len(), 3, || {
                format!(
                    "{:?}: active tab {} of {}",
                    wk.id,
                    wk.active_tab,
                    wk.tabs.len()
                )
            });
        }

        for tab in self.workspaces.values().flat_map(|wk| &wk.tabs) {
            holds(tab.layout.terminals().contains(&tab.focused), 4, || {
                format!("{:?} focuses {:?}", tab.id, tab.focused)
            });
        }

        let mut held: BTreeMap<TerminalId, usize> = BTreeMap::new();
        for t in self.workspaces.values().flat_map(Workspace::terminals) {
            *held.entry(t).or_default() += 1;
        }
        for t in self.terminals.keys() {
            let n = held.get(t).copied().unwrap_or(0);
            holds(n == 1, 5, || format!("{t:?} is held {n} times"));
        }
        for t in held.keys() {
            holds(self.terminals.contains_key(t), 5, || {
                format!("{t:?} is held but not live")
            });
        }

        let mut repos = BTreeSet::new();
        for wk in self.workspaces.values() {
            if let Some(repo) = &wk.repo {
                holds(repos.insert(repo), 6, || {
                    format!("{:?} is a second workspace of {repo:?}", wk.id)
                });
            }
        }
    }
}

mod tests {
    use std::panic::{self, AssertUnwindSafe};

    use crate::context::RepoId;
    use crate::ids::{TerminalId, WorkspaceId};
    use crate::lifecycle::Model;
    use crate::lifecycle::test_support::{two_windows, w};

    type Break = fn(&mut Model, WorkspaceId, WorkspaceId);

    fn wk(m: &mut Model, ws: WorkspaceId) -> &mut crate::model::Workspace {
        m.workspaces.get_mut(&ws).expect("a live workspace")
    }

    #[test]
    fn check_invariants_catches_each_rule() {
        let cases: [(u8, &str, Break); 12] = [
            (1, "a workspace in no window, not listed", |m, a, _| {
                wk(m, a).shown_in = None;
            }),
            (1, "a shown workspace listed as detached", |m, _, b| {
                m.detached.push(b);
            }),
            (1, "a detached workspace listed twice", |m, a, _| {
                wk(m, a).shown_in = None;
                m.detached.extend([a, a]);
            }),
            (1, "an unknown workspace listed as detached", |m, _, _| {
                m.detached.push(WorkspaceId::from(999));
            }),
            (2, "two workspaces in one window", |m, _, b| {
                wk(m, b).shown_in = Some(w(1));
            }),
            (3, "an active tab past the last", |m, a, _| {
                wk(m, a).active_tab = 2;
            }),
            (3, "a workspace with no tab", |m, a, b| {
                let tab = wk(m, b).tabs.pop().expect("b's tab");
                wk(m, a).tabs.push(tab);
            }),
            (4, "a focus outside its tab", |m, a, _| {
                let other = wk(m, a).tabs[1].focused;
                wk(m, a).tabs[0].focused = other;
            }),
            (5, "a live terminal no workspace holds", |m, _, _| {
                let mut info = m.terminals.values().next().expect("a terminal").clone();
                info.id = TerminalId::from(999);
                m.terminals.insert(info.id, info);
            }),
            (5, "a terminal held twice", |m, a, b| {
                let tab = wk(m, a).tabs[1].clone();
                wk(m, b).tabs.push(tab);
            }),
            (5, "a held terminal that is not live", |m, a, _| {
                let t = wk(m, a).tabs[1].focused;
                m.terminals.remove(&t);
            }),
            (6, "two workspaces of one repo", |m, a, b| {
                for ws in [a, b] {
                    wk(m, ws).repo = Some(RepoId::new("/r/jetty/.git".into()));
                }
            }),
        ];
        let mut missed = Vec::new();
        for (rule, what, broken) in cases {
            let (mut m, a, b) = two_windows();
            m.check_invariants();
            broken(&mut m, a, b);
            let caught = panic::catch_unwind(AssertUnwindSafe(|| m.check_invariants()));
            let message = caught
                .err()
                .and_then(|p| p.downcast_ref::<String>().cloned())
                .unwrap_or_default();
            if !message.starts_with(&format!("invariant {rule} ")) {
                missed.push(format!("rule {rule}, {what}: {message:?}"));
            }
        }
        assert!(missed.is_empty(), "not caught: {missed:#?}");
    }
}
