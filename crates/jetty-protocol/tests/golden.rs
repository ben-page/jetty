//! Golden bytes: the exact framed encoding of representative messages.
//!
//! These pin the wire format. If one fails, the encoding changed: a client
//! and server of different builds can no longer talk. Bump `PROTO_VERSION`
//! (ADR "feedback-tuned push protocol", Wire evolution) and then update the
//! bytes here in the same commit. Append enum variants and struct fields
//! only at the end.
#![allow(clippy::expect_used)]

use jetty_protocol::{
    AttachTo, ClientMsg, Color, CursorShape, EncodedRow, LaunchCwd, LaunchPlace, LaunchSpec,
    PROTO_VERSION, Run, ScratchView, ServerMsg, Style, TabId, TermUpdate, TerminalId, WorkspaceId,
    WorkspaceView, flags, write_msg,
};

fn framed<T: serde::Serialize>(msg: &T) -> Vec<u8> {
    let mut out = Vec::new();
    write_msg(&mut out, msg).expect("encode");
    out
}

fn hex(b: &[u8]) -> String {
    b.iter()
        .map(|x| format!("{x:02x}"))
        .collect::<Vec<_>>()
        .join(" ")
}

#[track_caller]
fn assert_bytes<T: serde::Serialize>(msg: &T, want: &str) {
    assert_eq!(hex(&framed(msg)), want, "wire encoding changed");
}

#[test]
fn proto_version_is_6() {
    assert_eq!(PROTO_VERSION, 6);
}

#[test]
fn client_messages_are_pinned() {
    assert_bytes(
        &ClientMsg::Hello {
            proto: PROTO_VERSION,
            client_version: "jetty".into(),
        },
        "08 00 00 00 00 06 05 6a 65 74 74 79",
    );
    assert_bytes(
        &ClientMsg::Input {
            term: TerminalId::from(7),
            bytes: b"ls\r".to_vec(),
        },
        "06 00 00 00 03 07 03 6c 73 0d",
    );
    // Lines are live-relative since PROTO_VERSION 2.
    assert_bytes(
        &ClientMsg::SelectText {
            term: TerminalId::from(7),
            start: (-3, 0),
            end: (1, 79),
            block: false,
        },
        "07 00 00 00 09 07 05 00 02 4f 00",
    );
    // Appended in PROTO_VERSION 3: Attach is ClientMsg variant 22 (0x16),
    // ClaimDroppedTab variant 25 (0x19).
    assert_bytes(
        &ClientMsg::Attach {
            to: AttachTo::Workspace(WorkspaceId::from(7)),
            launch: None,
        },
        "04 00 00 00 16 01 07 00",
    );
    // AttachTo::NewWorkspace is AttachTo variant 2, its `cwd_from` an Option.
    assert_bytes(
        &ClientMsg::Attach {
            to: AttachTo::NewWorkspace {
                cwd_from: Some(TerminalId::from(9)),
            },
            launch: None,
        },
        "05 00 00 00 16 02 01 09 00",
    );
    assert_bytes(
        &ClientMsg::Attach {
            to: AttachTo::NewWorkspace { cwd_from: None },
            launch: None,
        },
        "04 00 00 00 16 02 00 00",
    );
    assert_bytes(
        &ClientMsg::ClaimDroppedTab {
            tab: TabId::from(5),
            index: Some(2),
        },
        "04 00 00 00 19 05 01 02",
    );
    assert_bytes(&ClientMsg::PromoteScratch, "01 00 00 00 1b");
    // Absolute lines since PROTO_VERSION 4: SelectTextAbs is ClientMsg
    // variant 28 (0x1c).
    assert_bytes(
        &ClientMsg::SelectTextAbs {
            term: TerminalId::from(7),
            epoch: 2,
            start: (300, 0),
            end: (301, 79),
            block: false,
        },
        "0a 00 00 00 1c 07 02 ac 02 00 ad 02 4f 00",
    );
    // The last variant: an insert before it (not an append) moves its index.
    assert_bytes(&empty_launch(), "08 00 00 00 1d 00 00 00 00 01 00 00");
}

/// An empty profile and command, the default folder, no env, shell integration
/// on, no agent.
fn empty_spec() -> LaunchSpec {
    let mut spec = LaunchSpec::default();
    spec.cwd = LaunchCwd::Default;
    spec.shell_integration = true;
    spec
}

fn empty_launch() -> ClientMsg {
    ClientMsg::Launch {
        spec: empty_spec(),
        place: LaunchPlace::NewTab,
    }
}

#[test]
fn launch_and_reopen_are_pinned() {
    // Appended in PROTO_VERSION 5: ReopenClosed (variant 18) gains `rerun`,
    // Launch is variant 29 (0x1d), Attach (variant 22) gains `launch`.
    assert_bytes(
        &ClientMsg::ReopenClosed {
            session: jetty_protocol::SessionId::from(8),
            rerun: true,
        },
        "03 00 00 00 12 08 01",
    );
    assert_bytes(&empty_launch(), "08 00 00 00 1d 00 00 00 00 01 00 00");
    assert_bytes(
        &ClientMsg::Attach {
            to: AttachTo::Default,
            launch: Some(empty_spec()),
        },
        "09 00 00 00 16 00 01 00 00 00 00 01 00",
    );
}

#[test]
fn server_messages_are_pinned() {
    let mut style = Style::default();
    style.fg = Color::Indexed(1);
    style.bg = Color::Rgb(1, 2, 3);
    style.flags = flags::BOLD;
    let mut run = Run::default();
    run.style = style;
    run.text = "hi".into();
    let mut row = EncodedRow::default();
    row.index = 1;
    row.runs = vec![run];
    row.zerowidth = vec![(1, "\u{301}".into())];
    let mut u = TermUpdate::default();
    u.term = TerminalId::from(7);
    u.seq = 300;
    u.cols = 4;
    u.rows = 2;
    u.changed = vec![row];
    u.cursor.row = 1;
    u.cursor.col = 2;
    u.cursor.visible = true;
    u.cursor.shape = CursorShape::default();
    u.modes.bracketed_paste = true;
    u.display_offset = 0;
    u.history = 5;
    u.epoch = 1;
    u.scrolled = 300;
    let mut unset = u.clone();
    assert_bytes(
        &ServerMsg::TermUpdate(u),
        "29 00 00 00 03 07 ac 02 04 02 01 01 01 01 01 02 01 02 03 01 02 68 69 01 01 02 cc 81 00 01 02 01 00 00 00 01 00 00 00 00 00 05 01 ac 02",
    );
    // Appended in PROTO_VERSION 6: `CursorShape::Unset` is variant 3, the
    // cursor's last byte (after row 1, col 2, visible).
    unset.cursor.shape = CursorShape::Unset;
    assert_bytes(
        &ServerMsg::TermUpdate(unset),
        "29 00 00 00 03 07 ac 02 04 02 01 01 01 01 01 02 01 02 03 01 02 68 69 01 01 02 cc 81 00 01 02 01 03 00 00 01 00 00 00 00 00 05 01 ac 02",
    );
    assert_bytes(&CursorShape::Unset, "01 00 00 00 03");
    assert_bytes(&ServerMsg::WindowClosed, "01 00 00 00 08");
    // Appended in PROTO_VERSION 3: OpenWindow is ServerMsg variant 9; the
    // workspace ends with `scratch: Some(ScratchView { term 9, shown })`.
    assert_bytes(
        &ServerMsg::OpenWindow {
            workspace: WorkspaceId::from(7),
        },
        "02 00 00 00 09 07",
    );
    let mut ws = WorkspaceView::default();
    ws.id = WorkspaceId::from(7);
    let mut scratch = ScratchView::default();
    scratch.term = TerminalId::from(9);
    scratch.shown = true;
    ws.scratch = Some(scratch);
    assert_bytes(
        &ServerMsg::Workspace(ws),
        "08 00 00 00 02 07 00 00 00 01 09 01",
    );
    // The last variant: an insert before it (not an append) moves its index.
    assert_bytes(
        &ServerMsg::TabDropOffered {
            tab: TabId::from(5),
        },
        "02 00 00 00 0a 05",
    );
}
