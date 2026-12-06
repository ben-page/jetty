//! Which workspace a window opens: the `Attach` target of the handshake.

mod common;

use std::time::Duration;

use common::{ClientOptions, TestServer, attach};
use jetty_protocol::{AttachTo, ClientMsg, WorkspaceView};

fn tab_ids(view: &WorkspaceView) -> Vec<jetty_protocol::TabId> {
    view.tabs.iter().map(|t| t.id).collect()
}

#[test]
fn attach_to_a_named_workspace_shows_it() {
    let server = TestServer::start();
    let (mut first, _) = attach(&server);
    let (mut second, _) = attach(&server);
    let first_view = first.workspace.clone().expect("first workspace");
    second.send(&ClientMsg::NewTab { cwd_from: None });
    let second_view = second.wait_workspace(|w| w.tabs.len() == 2);
    assert_ne!(first_view.id, second_view.id);
    // `extra` detaches after `second`, so a default launch would get its
    // workspace, not the second's.
    let (mut extra, _) = attach(&server);
    let extra_id = extra.workspace.as_ref().expect("extra workspace").id;
    second.send(&ClientMsg::Detach);
    second.wait_eof();
    extra.send(&ClientMsg::Detach);
    extra.wait_eof();

    let mut named = server.connect_with(ClientOptions {
        attach: AttachTo::Workspace(second_view.id),
        ..ClientOptions::default()
    });
    let named_view = named.wait_workspace(|w| !w.tabs.is_empty());
    assert_eq!(named_view.id, second_view.id);
    assert_eq!(tab_ids(&named_view), tab_ids(&second_view), "sees its tabs");
    first.drain_quiet(Duration::from_millis(200));
    assert_eq!(first.workspace.as_ref().map(|w| w.id), Some(first_view.id));

    // The second workspace is shown again: a default launch gets extra's.
    let (later, _) = attach(&server);
    assert_eq!(later.workspace.as_ref().map(|w| w.id), Some(extra_id));
}

#[test]
fn attach_to_a_shown_workspace_is_refused() {
    let server = TestServer::start();
    let (mut first, term) = attach(&server);
    let first_id = first.workspace.as_ref().expect("first workspace").id;

    let mut refused = server.connect_with(ClientOptions {
        attach: AttachTo::Workspace(first_id),
        ..ClientOptions::default()
    });
    refused.wait_until("WindowClosed", |c| c.window_closed);
    refused.wait_eof();
    assert!(
        refused.workspace.is_none(),
        "the refused window got no workspace"
    );

    // The first window is unaffected.
    first.type_str(term, "echo still$((20+2))\n");
    first.wait_screen(term, "still22");
    assert!(!first.window_closed && !first.eof);
}
