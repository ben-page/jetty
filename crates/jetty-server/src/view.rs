//! Conversions from the domain model to wire views.

use jetty_core::{Model, SessionRecord, Tab, Workspace};
use jetty_protocol::{LayoutView, SessionView, TabView, WorkspaceView};

/// The full view of a workspace, as sent on attach and on every change.
pub(crate) fn workspace_view(wk: &Workspace, model: &Model) -> WorkspaceView {
    let mut v = WorkspaceView::default();
    v.id = wk.id.into();
    v.name.clone_from(&wk.name);
    v.tabs = wk.tabs.iter().map(|tab| tab_view(tab, model)).collect();
    v.active_tab = u32::try_from(wk.active_tab).unwrap_or(u32::MAX);
    v
}

/// A tab's title is its custom title, else its focused terminal's title.
fn tab_view(tab: &Tab, model: &Model) -> TabView {
    let mut v = TabView::default();
    v.id = tab.id.into();
    v.title = tab
        .custom_title
        .clone()
        .or_else(|| model.terminal(tab.focused).map(|i| i.title.clone()))
        .unwrap_or_default();
    v.layout = LayoutView::from(&tab.layout);
    v.focused = tab.focused.into();
    v
}

/// The Recently closed list, newest first.
pub(crate) fn session_views(records: &[SessionRecord]) -> Vec<SessionView> {
    records
        .iter()
        .map(|r| {
            let mut v = SessionView::default();
            v.id = r.id.into();
            v.title.clone_from(&r.title);
            v.cwd.clone_from(&r.cwd);
            v
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use jetty_core::{SessionId, SplitDir, TerminalId, WindowId};
    use jetty_protocol::LayoutNode;

    #[test]
    fn view_uses_custom_then_terminal_title_and_flat_layout() {
        let mut m = Model::new(Vec::new());
        let (ws, _) = m.attach_window(WindowId::from(100), 0);
        let t = active_terminal(&m, ws);
        m.set_title(t, "vim".into());
        m.split(ws, t, SplitDir::Down);
        let wk = m.workspace(ws).expect("workspace");
        let v = workspace_view(wk, &m);
        assert_eq!(v.name, "workspace-1");
        assert_eq!(v.tabs.len(), 1);
        assert_eq!(v.tabs[0].layout.nodes.len(), 3);
        assert!(matches!(
            v.tabs[0].layout.nodes[0],
            LayoutNode::Split { .. }
        ));
        // The new pane has focus and the default title.
        assert_eq!(v.tabs[0].title, "terminal");

        let tab = wk.tabs[0].id;
        m.rename_tab(ws, tab, Some("build".into()));
        let v = workspace_view(m.workspace(ws).expect("workspace"), &m);
        assert_eq!(v.tabs[0].title, "build");
    }

    #[test]
    fn session_views_keep_order_and_fields() {
        let recs = vec![SessionRecord {
            id: SessionId::from(7),
            cwd: Some("/w".into()),
            title: "t".into(),
            closed_at_unix: 1,
        }];
        let v = session_views(&recs);
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].id.0, 7);
        assert_eq!(v[0].cwd.as_deref(), Some("/w"));
    }

    fn active_terminal(m: &Model, ws: jetty_core::WorkspaceId) -> TerminalId {
        let wk = m.workspace(ws).expect("workspace");
        wk.tabs[wk.active_tab].focused
    }
}
