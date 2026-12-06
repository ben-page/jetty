//! Proves other crates can build the `non_exhaustive` types the way the server does.

use jetty_protocol::{
    AttachTo, ClientMsg, CursorShape, EncodedRow, Modes, MouseMode, RowBuilder, ScratchView,
    ServerMsg, Style, TermUpdate, TerminalId, WorkspaceId, WorkspaceView, flags,
};

#[test]
fn server_can_build_term_update_and_modes() {
    let mut modes = Modes::default();
    modes.alt_screen = true;
    modes.mouse = MouseMode::Click;

    let mut style = Style::default();
    style.flags = flags::BOLD;
    let mut b = RowBuilder::new();
    b.push_cell('x', &[], style);
    let row: EncodedRow = b.finish(0);

    let mut up = TermUpdate::default();
    up.term = TerminalId::from(3);
    up.cols = 80;
    up.rows = 24;
    up.changed.push(row);
    up.modes = modes;
    up.cursor.shape = CursorShape::Underline;

    let msg = ServerMsg::TermUpdate(up.clone());
    let mut wire = Vec::new();
    jetty_protocol::write_msg(&mut wire, &msg).unwrap();
    let back: ServerMsg = jetty_protocol::FrameReader::new(wire.as_slice())
        .read_msg()
        .unwrap()
        .unwrap();
    assert_eq!(back, ServerMsg::TermUpdate(up));
}

#[test]
fn server_can_build_scratch_and_attach_types() {
    let mut scratch = ScratchView::default();
    scratch.term = TerminalId::from(9);
    scratch.shown = true;
    let mut ws = WorkspaceView::default();
    ws.id = WorkspaceId::from(7);
    ws.scratch = Some(scratch);
    assert_eq!(ws.scratch.as_ref().map(|s| s.shown), Some(true));

    let attach = ClientMsg::Attach {
        to: AttachTo::Workspace(WorkspaceId::from(7)),
    };
    assert!(matches!(
        attach,
        ClientMsg::Attach {
            to: AttachTo::Workspace(_)
        }
    ));
    assert_eq!(AttachTo::default(), AttachTo::Default);
    let fresh = AttachTo::NewWorkspace {
        cwd_from: Some(TerminalId::from(9)),
    };
    assert!(matches!(
        fresh,
        AttachTo::NewWorkspace {
            cwd_from: Some(t)
        } if t == TerminalId::from(9)
    ));
}
