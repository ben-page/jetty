//! End Workspace's question: the pure text the confirmation shows, and the
//! button that confirms it.

use jetty_protocol::{
    ClientMsg, LayoutNode, OverviewTerminal, OverviewWorkspace, TerminalId, WorkspaceView,
};

use crate::overview::terminal_title;

/// The confirming button's label.
pub const OK: &str = "End Workspace";

/// The label of the button that confirms `then`: [`OK`] for End Workspace,
/// "End" for the Overview's other confirmations.
#[must_use]
pub fn ok_label(then: &ClientMsg) -> &'static str {
    if matches!(then, ClientMsg::EndWorkspace { .. }) {
        OK
    } else {
        "End"
    }
}

/// The question End Workspace asks: the workspace's name, then one line per
/// tab (or terminal) that ends, "(running)" after busy ones, and the Scratch
/// Terminal. `lines` are (title, busy); `scratch` is whether the Scratch
/// Terminal is busy, when there is one.
#[must_use]
pub fn end_question(
    name: &str,
    lines: impl IntoIterator<Item = (String, bool)>,
    scratch: Option<bool>,
) -> String {
    let mut out = format!("End workspace \"{name}\"? This ends:\n");
    let mut any = false;
    let mut line = |title: &str, busy: bool| {
        any = true;
        out.push_str("  ");
        out.push_str(title);
        if busy {
            out.push_str(" (running)");
        }
        out.push('\n');
    };
    for (title, busy) in lines {
        line(&title, busy);
    }
    if let Some(busy) = scratch {
        line("Scratch Terminal", busy);
    }
    if !any {
        out.push_str("There are no terminals.\n");
    }
    out
}

/// The question for this window's own workspace: its tabs, busy when any
/// terminal in the tab is (`busy` is the window's `ForegroundBusy` flags).
#[must_use]
pub fn window_question(ws: &WorkspaceView, busy: impl Fn(TerminalId) -> bool) -> String {
    let lines = ws.tabs.iter().map(|tab| {
        let title = if tab.title.is_empty() {
            "(untitled)".to_owned()
        } else {
            tab.title.clone()
        };
        let running = tab
            .layout
            .nodes
            .iter()
            .any(|n| matches!(n, LayoutNode::Leaf(t) if busy(*t)));
        (title, running)
    });
    end_question(&ws.name, lines, ws.scratch.as_ref().map(|s| busy(s.term)))
}

/// The question for a workspace picked in the Overview: its terminals, with
/// `OverviewTerminal.busy`.
#[must_use]
pub fn overview_question(ws: &OverviewWorkspace) -> String {
    let lines = ws.tabs.iter().flat_map(|tab| {
        tab.terminals
            .iter()
            .map(|t: &OverviewTerminal| (terminal_title(t, &tab.title), t.busy))
    });
    end_question(
        &ws.name,
        lines,
        ws.scratch_terminal.as_ref().map(|t| t.busy),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn end_confirmation_lists_running_terminals() {
        let q = end_question(
            "jetty",
            [("build".to_owned(), true), ("notes".to_owned(), false)],
            Some(true),
        );
        insta::assert_snapshot!(q);
    }

    #[test]
    fn an_empty_workspace_says_there_are_no_terminals() {
        let q = end_question("empty", [], None);
        assert!(q.contains("There are no terminals."), "{q}");
    }
}
