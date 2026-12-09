//! Promote Pane to Tab: a pane leaves its split for a new tab after its own,
//! still running, and only a window's own workspace's panes can be promoted.

#![allow(clippy::expect_used)]
mod common;

use common::{TestServer, active_terms, attach, leaves};
use jetty_protocol::{ClientMsg, SplitDir, TerminalId};

#[test]
fn promote_pane_makes_a_tab_and_keeps_it_running() {
    let server = TestServer::start();
    let (mut c, first) = attach(&server);
    c.send(&ClientMsg::Split {
        term: TerminalId::from(first),
        dir: SplitDir::Right,
    });
    let split = c.wait_workspace(|w| leaves(&w.tabs[0]).len() == 2);
    let b = leaves(&split.tabs[0])
        .into_iter()
        .find(|t| *t != first)
        .expect("the new pane");

    c.send(&ClientMsg::PromotePane {
        term: TerminalId::from(b),
    });
    let ws = c.wait_workspace(|w| w.tabs.len() == 2);
    assert_eq!(
        active_terms(&ws),
        vec![b],
        "the promoted pane's tab is active"
    );
    assert_eq!(leaves(&ws.tabs[0]), vec![first]);

    c.type_str(b, "echo still-$((40+2))\n");
    c.wait_screen(b, "still-42");
    assert!(
        c.closed.as_ref().is_none_or(Vec::is_empty),
        "promoting is not closing: {:?}",
        c.closed
    );
}

#[test]
fn promote_pane_ignores_another_workspaces_terminal() {
    let server = TestServer::start();
    let (mut one, first) = attach(&server);
    one.send(&ClientMsg::Split {
        term: TerminalId::from(first),
        dir: SplitDir::Right,
    });
    let split = one.wait_workspace(|w| leaves(&w.tabs[0]).len() == 2);
    let pane = leaves(&split.tabs[0])
        .into_iter()
        .find(|t| *t != first)
        .expect("the new pane");

    let (mut two, own) = attach(&server);
    assert_ne!(
        one.workspace.as_ref().map(|w| w.id),
        two.workspace.as_ref().map(|w| w.id)
    );
    two.send(&ClientMsg::PromotePane {
        term: TerminalId::from(pane),
    });
    // The server handles one client's messages in order: once this echo
    // returns, the PromotePane before it has been handled.
    two.type_str(own, "echo sync-$((40+2))\n");
    two.wait_screen(own, "sync-42");
    // Client one's own round trip, so any wrongly sent update has arrived.
    one.type_str(first, "echo sync-$((40+3))\n");
    one.wait_screen(first, "sync-43");

    let view = one.workspace.as_ref().expect("view");
    assert_eq!(view.tabs.len(), 1, "no new tab");
    assert_eq!(leaves(&view.tabs[0]).len(), 2, "both panes stay split");
}
