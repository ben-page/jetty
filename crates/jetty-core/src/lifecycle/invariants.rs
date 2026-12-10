//! The test-only check of [`Model`]'s invariants (listed on [`Model`]), run after every public mutating call by
//! `checked!`. Its tests are in `invariants/tests.rs`; the random operations they apply, in `invariants/random.rs`.

use std::collections::{BTreeMap, BTreeSet};

use super::Model;
use crate::ids::TerminalId;
use crate::model::Workspace;

/// Each invariant, in the words of [`Model`]'s rustdoc; invariant `n` is `RULES[n - 1]`.
const RULES: [&str; 6] = [
    "A workspace is detached (shows in no window) exactly when its id is in the detached list, which lists each id \
     once and only live workspaces.",
    "A window shows at most one workspace.",
    "A workspace has at least one tab, and its active tab is one of them.",
    "A tab's focused terminal is one of its panes.",
    "Every live terminal is held exactly once (a pane of a tab, or a scratch terminal) by exactly one workspace, and \
     every terminal a workspace holds is live.",
    "A repo has at most one workspace.",
];

/// Panics with `invariant <rule> (<its wording>): <detail>` unless `ok`.
fn holds(ok: bool, rule: usize, detail: impl FnOnce() -> String) {
    assert!(ok, "invariant {rule} ({}): {}", RULES[rule - 1], detail());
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

mod random;
mod tests;
