//! The Overview: every workspace, shown or detached, with its tabs and
//! terminals, as subscribed windows, empty windows and the tray see it.

use jetty_core::{Attention, Model, Tab, TerminalId, Workspace};
use jetty_protocol::{
    AttentionView, DesktopServicesView, OverviewTab, OverviewTerminal, OverviewView,
    OverviewWorkspace,
};

use crate::view::{
    ViewInputs, status_view, tab_title, terminal_cwd, terminal_title, terminal_view, wire_name,
    wire_path,
};

/// Per-terminal answers the Overview needs from the router.
struct Facts<'a> {
    inputs: &'a ViewInputs<'a>,
    looking: &'a dyn Fn(TerminalId) -> bool,
    busy: &'a dyn Fn(TerminalId) -> bool,
}

/// The Overview of `model` now, workspaces in id order. `looking` says
/// whether someone is looking at a terminal (`Router::looking`), `busy`
/// whether a program, not the shell, owns its foreground; `desktop` is what
/// the tray helper last reported. Titles and folders are cut to the wire's
/// caps ([`wire_name`], [`wire_path`]).
pub(crate) fn overview_view(
    model: &Model,
    inputs: &ViewInputs<'_>,
    looking: &dyn Fn(TerminalId) -> bool,
    busy: &dyn Fn(TerminalId) -> bool,
    desktop: DesktopServicesView,
) -> OverviewView {
    let facts = Facts {
        inputs,
        looking,
        busy,
    };
    let mut v = OverviewView::default();
    v.workspaces = model
        .workspaces()
        .map(|wk| workspace(wk, model, &facts))
        .collect();
    v.desktop = desktop;
    v
}

fn workspace(wk: &Workspace, model: &Model, facts: &Facts<'_>) -> OverviewWorkspace {
    let mut v = OverviewWorkspace::default();
    v.id = wk.id.into();
    v.name = wire_name(&wk.name);
    v.window = wk.shown_in.map(Into::into);
    v.detached_at_unix = wk.detached_at;
    v.active_tab = u32::try_from(wk.active_tab).unwrap_or(u32::MAX);
    v.tabs = wk
        .tabs
        .iter()
        .map(|tab| tab_of(tab, model, facts))
        .collect();
    v.scratch_terminal = wk.scratch.map(|s| terminal(s.terminal, model, facts));
    v
}

fn tab_of(tab: &Tab, model: &Model, facts: &Facts<'_>) -> OverviewTab {
    let mut v = OverviewTab::default();
    v.id = tab.id.into();
    v.title = wire_name(&tab_title(tab, model, facts.inputs));
    v.status = status_view(facts.inputs.status.tab_status(tab));
    v.terminals = tab
        .layout
        .terminals()
        .into_iter()
        .map(|t| terminal(t, model, facts))
        .collect();
    v
}

fn terminal(t: TerminalId, model: &Model, facts: &Facts<'_>) -> OverviewTerminal {
    let inputs = facts.inputs;
    let mut v = OverviewTerminal::default();
    v.view = terminal_view(t, model, inputs.status);
    v.title = wire_name(&terminal_title(t, model, inputs));
    v.cwd = terminal_cwd(t, model, inputs.cwd_of)
        .as_deref()
        .and_then(wire_path);
    v.attention = model
        .terminal(t)
        .map_or(AttentionView::Normal, |i| attention_view(i.attention));
    v.looking = (facts.looking)(t);
    v.busy = (facts.busy)(t);
    v
}

/// An attention setting on the wire.
fn attention_view(a: Attention) -> AttentionView {
    match a {
        Attention::Normal => AttentionView::Normal,
        Attention::Muted => AttentionView::Muted,
        Attention::Watched => AttentionView::Watched,
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use jetty_core::{
        Attention, ReportState, SplitDir, StatusInput, StatusReport, StatusThresholds, WindowId,
    };
    use jetty_protocol::{AttentionView, StatusView};

    use super::*;
    use crate::router::StatusBoard;

    fn board_for(m: &Model) -> StatusBoard {
        let mut board = StatusBoard::new(StatusThresholds::default());
        for wk in m.workspaces() {
            for t in wk.terminals() {
                board.register(t, Duration::ZERO);
            }
        }
        board
    }

    fn view(m: &Model, board: &StatusBoard, looking: &dyn Fn(TerminalId) -> bool) -> OverviewView {
        let inputs = ViewInputs {
            cwd_of: &|_| None,
            status: board,
        };
        overview_view(
            m,
            &inputs,
            looking,
            &|_| false,
            DesktopServicesView::default(),
        )
    }

    fn active(m: &Model, ws: jetty_core::WorkspaceId) -> TerminalId {
        let wk = m.workspace(ws).expect("workspace");
        wk.tabs[wk.active_tab].focused
    }

    #[test]
    fn view_lists_shown_and_detached_workspaces() {
        let mut m = Model::new(Vec::new());
        let (shown, _) = m.attach_window(WindowId::from(1), 10).unwrap();
        let (gone, _) = m.attach_window(WindowId::from(2), 10).unwrap();
        m.new_tab(gone, None);
        m.detach_window(WindowId::from(2), 42);
        m.rename_workspace(gone, "later".into());
        let board = board_for(&m);
        let v = view(&m, &board, &|_| false);

        let ids: Vec<u64> = v.workspaces.iter().map(|w| w.id.0).collect();
        assert_eq!(ids, [shown.get(), gone.get()], "id order");
        let (a, b) = (&v.workspaces[0], &v.workspaces[1]);
        assert_eq!(a.window, Some(WindowId::from(1).into()));
        assert_eq!(a.detached_at_unix, None);
        assert_eq!(a.tabs.len(), 1);
        assert_eq!(b.window, None);
        assert_eq!(b.detached_at_unix, Some(42));
        assert_eq!(b.name, "later");
        assert_eq!(b.tabs.len(), 2);
        assert_eq!(b.active_tab, 1);
        let wk = m.workspace(gone).expect("workspace");
        for (tab, model_tab) in b.tabs.iter().zip(&wk.tabs) {
            assert_eq!(tab.id, model_tab.id.into());
            assert_eq!(tab.title, "terminal");
            let terms: Vec<u64> = tab.terminals.iter().map(|t| t.view.id.0).collect();
            assert_eq!(terms, [model_tab.focused.get()]);
        }
        assert_eq!(v.desktop, DesktopServicesView::default());
    }

    #[test]
    fn view_carries_status_attention_and_looking() {
        let mut m = Model::new(Vec::new());
        let (ws, _) = m.attach_window(WindowId::from(1), 10).unwrap();
        let a = active(&m, ws);
        m.split(ws, a, SplitDir::Right, None);
        let b = active(&m, ws);
        m.set_title(a, "vim".into());
        m.set_cwd(b, "/srv/www".into());
        m.set_attention(a, Attention::Watched);
        m.set_attention(b, Attention::Muted);
        let mut board = board_for(&m);
        let blocked = StatusInput::Report(StatusReport {
            state: ReportState::Blocked,
            id: None,
            kind: None,
            progress: None,
            app: None,
            title: None,
            msg: Some("approve?".into()),
        });
        board.apply(a, blocked, Duration::ZERO);
        let inputs = ViewInputs {
            cwd_of: &|_| None,
            status: &board,
        };
        let mut desktop = DesktopServicesView::default();
        desktop.checked = true;
        desktop.tray_host = true;
        let v = overview_view(&m, &inputs, &|t| t == b, &|t| t == a, desktop);

        let tab = &v.workspaces[0].tabs[0];
        assert_eq!(tab.status, StatusView::NeedsYou);
        // The focused pane names the tab, as in the workspace view.
        assert_eq!(tab.title, "www");
        let (ta, tb) = (&tab.terminals[0], &tab.terminals[1]);
        assert_eq!(ta.view.id, a.into());
        assert_eq!(ta.view.status, StatusView::NeedsYou);
        assert_eq!(ta.view.status_msg.as_deref(), Some("approve?"));
        assert_eq!(ta.title, "vim");
        assert_eq!(ta.attention, AttentionView::Watched);
        assert!(!ta.looking);
        assert!(ta.busy);
        assert_eq!(tb.view.status, StatusView::Idle);
        assert_eq!(tb.title, "www");
        assert_eq!(tb.cwd.as_deref(), Some("/srv/www"));
        assert_eq!(tb.attention, AttentionView::Muted);
        assert!(tb.looking);
        assert!(!tb.busy);
        assert!(v.desktop.checked && v.desktop.tray_host && !v.desktop.notification_service);
    }

    #[test]
    fn scratch_terminal_is_listed_separately() {
        let mut m = Model::new(Vec::new());
        let (ws, _) = m.attach_window(WindowId::from(1), 10).unwrap();
        let first = active(&m, ws);
        m.toggle_scratch(ws, None);
        let scratch = m
            .workspace(ws)
            .and_then(|wk| wk.scratch)
            .expect("scratch")
            .terminal;
        let board = board_for(&m);
        let v = view(&m, &board, &|_| false);

        let w = &v.workspaces[0];
        let in_tabs: Vec<u64> = w
            .tabs
            .iter()
            .flat_map(|t| t.terminals.iter().map(|t| t.view.id.0))
            .collect();
        assert_eq!(in_tabs, [first.get()], "the scratch is in no tab");
        let s = w.scratch_terminal.as_ref().expect("scratch listed");
        assert_eq!(s.view.id, scratch.into());
        assert_eq!(s.title, "terminal");
    }
}
