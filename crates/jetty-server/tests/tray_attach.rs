//! What the server sends a tray attach, seen from the server's side (the tray's own tests script a fake server).
//! That the tray gets the Overview unasked and that `Detach` ends an observer's connection are checked in
//! `overview.rs`; this file adds the one thing those leave open, that a tray is never given a workspace.

#![allow(clippy::expect_used)]
mod common;

use common::{TestServer, attach, attach_with};
use jetty_protocol::{AttachTo, ClientMsg};

#[test]
fn a_tray_attach_gets_the_overview_and_detach_hangs_up() {
    let server = TestServer::start();
    // A window with a workspace, so there is one a wrongly attached tray could be handed.
    let (_window, _term) = attach(&server);

    let mut tray = attach_with(&server, AttachTo::Tray);
    let view = tray.wait_overview(|v| v.workspaces.len() == 1);
    assert_eq!(view.workspaces.len(), 1, "it sees the window's workspace");

    // Detach is a goodbye: the server hangs up. `wait_eof` reads every message to the end of the stream and
    // `TestClient` records a `Workspace` whenever one arrives, so this holds for all that was sent.
    tray.send(&ClientMsg::Detach);
    tray.wait_eof();
    assert!(
        tray.workspace.is_none(),
        "the tray was attached to a workspace: {:?}",
        tray.workspace
    );
}
