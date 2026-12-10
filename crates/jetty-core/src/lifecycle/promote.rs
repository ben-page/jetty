//! Promoting a pane: it leaves its split and becomes a tab of its own.

use super::{Effect, Model};
use crate::ids::{TerminalId, WorkspaceId};
use crate::layout::Layout;
use crate::model::Tab;

impl Model {
    /// Moves pane `t` out of its split into a new tab directly after its old tab, active and focused; the terminal
    /// keeps running. The old tab's focus moves as it does when a pane closes. No effects when `t` is not in a tab
    /// of `ws` (unknown, another workspace's, or the scratch terminal) or is alone in its tab.
    pub fn promote_pane(&mut self, ws: WorkspaceId, t: TerminalId) -> Vec<Effect> {
        checked!(self, {
            let Some(wk) = self.workspaces.get(&ws) else {
                return Vec::new();
            };
            let Some(idx) = wk.tabs.iter().position(|tab| {
                let panes = tab.layout.terminals();
                panes.len() > 1 && panes.contains(&t)
            }) else {
                return Vec::new();
            };
            self.remove_from_layout(ws, t);
            let tab = Tab {
                id: self.ids.next(),
                layout: Layout::leaf(t),
                focused: t,
                custom_title: None,
            };
            // The workspace was found above and nothing in between removes it.
            if let Some(wk) = self.workspaces.get_mut(&ws) {
                wk.tabs.insert(idx + 1, tab);
                wk.active_tab = idx + 1;
            }
            vec![Effect::WorkspaceChanged(ws)]
        })
    }
}

#[cfg(test)]
mod tests {
    use crate::ids::{TerminalId, WorkspaceId};
    use crate::layout::{Layout, SplitDir};
    use crate::lifecycle::test_support::{first_terminal, w};
    use crate::lifecycle::{Effect, Model};

    const NONE: [Effect; 0] = [];

    fn one_window() -> (Model, WorkspaceId) {
        let mut model = Model::new(vec![]);
        let (ws, _) = model.attach_window(w(1), 1).unwrap();
        (model, ws)
    }

    /// Splits `pane` to the right and returns the new pane.
    fn split_off(model: &mut Model, ws: WorkspaceId, pane: TerminalId) -> TerminalId {
        let fx = model.split(ws, pane, SplitDir::Right, None);
        super::super::test_support::spawned(&fx)[0]
    }

    fn tab_terminals(model: &Model, ws: WorkspaceId) -> Vec<Vec<TerminalId>> {
        let wk = model.workspace(ws).unwrap();
        wk.tabs.iter().map(|pane| pane.layout.terminals()).collect()
    }

    #[test]
    fn promote_pane_makes_a_new_active_tab() {
        let (mut model, ws) = one_window();
        let left = first_terminal(&model, ws);
        let right = split_off(&mut model, ws, left);
        let fx = model.promote_pane(ws, right);
        assert_eq!(fx, vec![Effect::WorkspaceChanged(ws)]);
        let wk = model.workspace(ws).unwrap();
        assert_eq!(wk.tabs.len(), 2);
        assert_eq!(wk.tabs[1].layout, Layout::leaf(right));
        assert_eq!(wk.tabs[1].focused, right);
        assert_eq!(wk.tabs[1].custom_title, None);
        assert_eq!(wk.active_tab, 1);
        assert_eq!(wk.tabs[0].layout, Layout::leaf(left));
    }

    #[test]
    fn promote_pane_inserts_after_its_old_tab() {
        let (mut model, ws) = one_window();
        let before = first_terminal(&model, ws);
        model.new_tab(ws, None);
        let left = model.workspace(ws).unwrap().tabs[1].layout.terminals()[0];
        let right = split_off(&mut model, ws, left);
        model.new_tab(ws, None);
        let after = model.workspace(ws).unwrap().tabs[2].layout.terminals()[0];
        model.promote_pane(ws, right);
        assert_eq!(
            tab_terminals(&model, ws),
            vec![vec![before], vec![left], vec![right], vec![after]]
        );
        assert_eq!(model.workspace(ws).unwrap().active_tab, 2);
    }

    #[test]
    fn promote_pane_moves_the_old_tabs_focus() {
        let (mut model, ws) = one_window();
        let left = first_terminal(&model, ws);
        let right = split_off(&mut model, ws, left);
        let third = split_off(&mut model, ws, right);
        model.focus(ws, right);
        model.promote_pane(ws, right);
        let wk = model.workspace(ws).unwrap();
        let old = &wk.tabs[0];
        assert!(old.focused == left || old.focused == third);
        assert!(old.layout.terminals().contains(&old.focused));
        assert!(!old.layout.terminals().contains(&right));
    }

    #[test]
    fn promote_pane_is_a_no_op_for_a_lone_pane_scratch_or_unknown() {
        let (mut model, ws) = one_window();
        let left = first_terminal(&model, ws);
        model.toggle_scratch(ws, None);
        let scratch = model.workspace(ws).unwrap().scratch.unwrap().terminal;
        for pane in [left, scratch, TerminalId::from(999)] {
            let before = model.workspace(ws).unwrap().clone();
            assert_eq!(model.promote_pane(ws, pane), NONE);
            assert_eq!(model.workspace(ws).unwrap(), &before);
        }
    }

    #[test]
    fn promote_pane_ignores_a_terminal_of_another_workspace() {
        let mut model = Model::new(vec![]);
        let (ws1, _) = model.attach_window(w(1), 1).unwrap();
        let (ws2, _) = model.attach_window(w(2), 1).unwrap();
        let left = first_terminal(&model, ws1);
        let right = split_off(&mut model, ws1, left);
        let before = model.workspace(ws1).unwrap().clone();
        assert_eq!(model.promote_pane(ws2, right), NONE);
        assert_eq!(model.workspace(ws1).unwrap(), &before);
    }

    #[test]
    fn promote_pane_spawns_and_kills_nothing() {
        let (mut model, ws) = one_window();
        let left = first_terminal(&model, ws);
        let right = split_off(&mut model, ws, left);
        assert_eq!(
            model.promote_pane(ws, right),
            vec![Effect::WorkspaceChanged(ws)]
        );
        assert_eq!(model.recently_closed(), []);
    }
}
