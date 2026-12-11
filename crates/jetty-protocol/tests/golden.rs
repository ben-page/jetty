//! Golden bytes: the exact framed encoding of representative messages.
//!
//! These pin the wire format. If one fails, the encoding changed: a client
//! and server of different builds can no longer talk. Bump `PROTO_VERSION`
//! (ADR "feedback-tuned push protocol", Wire evolution) and then update the
//! bytes here in the same commit. Append enum variants and struct fields
//! only at the end.
#![allow(clippy::expect_used)]

use jetty_protocol::{
    ActivityEntryView, AttachTo, AttentionView, BranchView, ClientEnv, ClientMsg, ClientPrefs,
    Color, ConsentChoice, ConsentView, ContextView, CursorShape, EncodedRow, EntryStateView,
    HandoffRequest, KeyCode, KeyEvent, KeyKind, KeyName, LaunchCwd, LaunchPlace, LaunchSpec,
    LinkTargetView, LinkView, NotificationView, NotifySourceView, OccasionView, OverviewTab,
    OverviewTerminal, OverviewView, OverviewWorkspace, PROTO_VERSION, Pos, PosRange, Run,
    ScratchView, ScreenView, SearchOutcome, SearchQuery, ServerMsg, SpanKind, StatusView, Style,
    TabId, TabView, TermUpdate, TerminalId, TerminalView, UrgencyView, WindowModeView, WorkspaceId,
    WorkspaceSummary, WorkspaceTarget, WorkspaceView, flags, write_msg,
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
fn proto_version_is_23() {
    assert_eq!(PROTO_VERSION, 23);
}

/// The handshake's bytes never change shape (ADR-0029): a newer or older
/// peer must still read them. Literal bytes, written by hand: a 4-byte
/// little-endian length, the variant, the varint version (16 = 0x10), then
/// the length-prefixed "1.0.0" (31 2e 30 2e 30).
#[test]
fn handshake_messages_are_frozen() {
    let hello = ClientMsg::Hello {
        proto: 16,
        client_version: "1.0.0".into(),
    };
    let welcome = ServerMsg::Welcome {
        proto: 16,
        server_version: "1.0.0".into(),
    };
    let incompatible = ServerMsg::Incompatible {
        server_proto: 16,
        server_version: "1.0.0".into(),
    };
    assert_eq!(
        framed(&hello),
        [
            0x08, 0, 0, 0, 0x00, 0x10, 0x05, 0x31, 0x2e, 0x30, 0x2e, 0x30
        ]
    );
    assert_eq!(
        framed(&welcome),
        [
            0x08, 0, 0, 0, 0x00, 0x10, 0x05, 0x31, 0x2e, 0x30, 0x2e, 0x30
        ]
    );
    assert_eq!(
        framed(&incompatible),
        [
            0x08, 0, 0, 0, 0x01, 0x10, 0x05, 0x31, 0x2e, 0x30, 0x2e, 0x30
        ]
    );
}

#[test]
fn new_workspace_attach_is_pinned() {
    // AttachTo::NewWorkspace is AttachTo variant 2, its `cwd_from` an
    // Option, then (PROTO_VERSION 23) its `name` an Option.
    assert_bytes(
        &ClientMsg::Attach {
            to: AttachTo::NewWorkspace {
                cwd_from: Some(TerminalId::from(9)),
                name: None,
            },
            launch: None,
            env: Box::default(),
        },
        "0a 00 00 00 16 02 01 09 00 00 00 00 00 00",
    );
    assert_bytes(
        &ClientMsg::Attach {
            to: AttachTo::NewWorkspace {
                cwd_from: None,
                name: None,
            },
            launch: None,
            env: Box::default(),
        },
        "09 00 00 00 16 02 00 00 00 00 00 00 00",
    );
    assert_bytes(
        &ClientMsg::Attach {
            to: AttachTo::NewWorkspace {
                cwd_from: None,
                name: Some("ab".into()),
            },
            launch: None,
            env: Box::default(),
        },
        "0c 00 00 00 16 02 00 01 02 61 62 00 00 00 00 00",
    );
}

#[test]
fn client_messages_are_pinned() {
    assert_bytes(
        &ClientMsg::Hello {
            proto: PROTO_VERSION,
            client_version: "jetty".into(),
        },
        "08 00 00 00 00 17 05 6a 65 74 74 79",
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
            env: Box::default(),
        },
        "08 00 00 00 16 01 07 00 00 00 00 00",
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
    assert_bytes(&empty_launch(), "08 00 00 00 1d 00 00 00 00 01 00 00");
    // Appended in PROTO_VERSION 7: SetPrefs is variant 30 (0x1e), SwitchWorkspace 31
    // (0x1f), MoveTerminalToWorkspace 34 (0x22); WindowModeView::Switcher is 1,
    // WorkspaceTarget::Repo is 2.
    let mut prefs = ClientPrefs::default();
    prefs.window_mode = WindowModeView::Switcher;
    prefs.auto_workspace_per_repo = true;
    assert_bytes(&ClientMsg::SetPrefs(prefs), "03 00 00 00 1e 01 01");
    assert_bytes(
        &ClientMsg::SwitchWorkspace {
            to: AttachTo::Workspace(WorkspaceId::from(7)),
            launch: None,
        },
        "04 00 00 00 1f 01 07 00",
    );
    assert_bytes(
        &ClientMsg::MoveTerminalToWorkspace {
            term: TerminalId::from(5),
            to: WorkspaceTarget::Repo,
        },
        "03 00 00 00 22 05 02",
    );
    // Appended in PROTO_VERSION 16, after PromotePane: EndWorkspace is variant 56 (0x38), with one
    // WorkspaceId field (a varint).
    assert_bytes(
        &ClientMsg::EndWorkspace {
            workspace: WorkspaceId::from(7),
        },
        "02 00 00 00 38 07",
    );
}

#[test]
fn agent_client_messages_are_pinned() {
    // Appended in PROTO_VERSION 8: MarkSeen is ClientMsg variant 35 (0x23),
    // Consent variant 37 (0x25).
    assert_bytes(
        &ClientMsg::MarkSeen {
            term: TerminalId::from(7),
        },
        "02 00 00 00 23 07",
    );
    // ActivityOutput is ClientMsg variant 36 (0x24); entry 300 is the
    // varint ac 02.
    assert_bytes(
        &ClientMsg::ActivityOutput {
            term: TerminalId::from(7),
            entry: 300,
        },
        "04 00 00 00 24 07 ac 02",
    );
    // The last variant: an insert before it (not an append) moves its index.
    assert_bytes(
        &ClientMsg::Consent {
            adapter: "a".into(),
            choice: ConsentChoice::Never,
        },
        "04 00 00 00 25 01 61 02",
    );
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
            launch: None,
        },
        "04 00 00 00 12 08 01 00",
    );
    // Appended in PROTO_VERSION 8: ReopenClosed gains `launch`.
    assert_bytes(
        &ClientMsg::ReopenClosed {
            session: jetty_protocol::SessionId::from(8),
            rerun: true,
            launch: Some(empty_spec()),
        },
        "0a 00 00 00 12 08 01 01 00 00 00 00 01 00",
    );
    assert_bytes(&empty_launch(), "08 00 00 00 1d 00 00 00 00 01 00 00");
    assert_bytes(
        &ClientMsg::Attach {
            to: AttachTo::Default,
            launch: Some(empty_spec()),
            env: Box::default(),
        },
        "0d 00 00 00 16 00 01 00 00 00 00 01 00 00 00 00 00",
    );
}

/// Source `Osc99` (variant 1), title "hi", body "ok", `Critical` (variant 2),
/// `Unfocused` (variant 1).
fn notification() -> NotificationView {
    let mut n = NotificationView::default();
    n.term = TerminalId::from(7);
    n.source = NotifySourceView::Osc99;
    n.title = Some("hi".into());
    n.body = "ok".into();
    n.urgency = Some(UrgencyView::Critical);
    n.occasion = Some(OccasionView::Unfocused);
    n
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
    u.row_starts = vec![
        Pos::new(ScreenView::Primary, 300, 0),
        Pos::new(ScreenView::Primary, 300, 80),
    ];
    u.oldest = Pos::new(ScreenView::Primary, 12, 0);
    let mut unset = u.clone();
    assert_bytes(
        &ServerMsg::TermUpdate(u),
        "35 00 00 00 03 07 ac 02 04 02 01 01 01 01 01 02 01 02 03 01 02 68 69 01 01 02 cc 81 00 01 02 01 00 00 00 01 00 00 00 00 00 05 01 ac 02 02 00 ac 02 00 00 ac 02 50 00 0c 00",
    );
    // Appended in PROTO_VERSION 6: `CursorShape::Unset` is variant 3, the
    // cursor's last byte (after row 1, col 2, visible).
    unset.cursor.shape = CursorShape::Unset;
    assert_bytes(
        &ServerMsg::TermUpdate(unset),
        "35 00 00 00 03 07 ac 02 04 02 01 01 01 01 01 02 01 02 03 01 02 68 69 01 01 02 cc 81 00 01 02 01 03 00 00 01 00 00 00 00 00 05 01 ac 02 02 00 ac 02 00 00 ac 02 50 00 0c 00",
    );
    assert_bytes(&CursorShape::Unset, "01 00 00 00 03");
    assert_bytes(&ServerMsg::WindowClosed, "01 00 00 00 08");
    // NeedsYou is variant 23 (0x17), appended in PROTO_VERSION 11; its count is a varint.
    assert_bytes(&ServerMsg::NeedsYou { count: 3 }, "02 00 00 00 17 03");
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
        "0a 00 00 00 02 07 00 00 00 01 09 01 00 00",
    );
    assert_bytes(
        &ServerMsg::TabDropOffered {
            tab: TabId::from(5),
        },
        "02 00 00 00 0a 05",
    );
    // Appended in PROTO_VERSION 7: Workspaces is variant 11 (0x0b), RepoOffer 12 (0x0c).
    let mut sum = WorkspaceSummary::default();
    sum.id = WorkspaceId::from(7);
    sum.name = "jetty".into();
    sum.shown = true;
    sum.repo = Some("/r/.git".into());
    sum.tabs = 2;
    assert_bytes(
        &ServerMsg::Workspaces(vec![sum]),
        "14 00 00 00 0b 01 07 05 6a 65 74 74 79 01 01 07 2f 72 2f 2e 67 69 74 02",
    );
    // The workspace gains `terminals` and `repo` after `scratch`; a terminal is
    // `id`, then `context: Option<ContextView { repo, repo_name, worktree, branch }>`,
    // and `BranchView::Named` is variant 1. PROTO_VERSION 8 appends the terminal's
    // `status` (Idle), `status_msg` and `agent` (both None): `00 00 00`; PROTO_VERSION 19 appends
    // its `profile` (None): `00`; PROTO_VERSION 20 its `held_command` (None): `00`.
    let mut ctx = ContextView::default();
    ctx.repo = "/r/.git".into();
    ctx.repo_name = "r".into();
    ctx.branch = BranchView::Named("main".into());
    let mut term = TerminalView::default();
    term.id = TerminalId::from(9);
    term.context = Some(ctx);
    let mut ws = WorkspaceView::default();
    ws.id = WorkspaceId::from(7);
    ws.terminals = vec![term];
    assert_bytes(
        &ServerMsg::Workspace(ws),
        "20 00 00 00 02 07 00 00 00 00 01 09 01 07 2f 72 2f 2e 67 69 74 01 72 00 01 04 6d 61 69 6e 00 00 00 00 00 00",
    );
    assert_bytes(
        &ServerMsg::RepoOffer {
            term: TerminalId::from(5),
            repo: "/r/.git".into(),
            repo_name: "r".into(),
        },
        "0c 00 00 00 0c 05 07 2f 72 2f 2e 67 69 74 01 72",
    );
}

#[test]
fn agent_server_messages_are_pinned() {
    // Appended in PROTO_VERSION 8: TabView gains `status` (NeedsYou is
    // StatusView variant 6); the workspace ends with empty `terminals` and no
    // `repo`.
    let mut tab = TabView::default();
    tab.status = StatusView::NeedsYou;
    let mut ws = WorkspaceView::default();
    ws.id = WorkspaceId::from(7);
    ws.tabs = vec![tab];
    assert_bytes(
        &ServerMsg::Workspace(ws),
        "0d 00 00 00 02 07 00 01 00 00 00 00 06 00 00 00 00",
    );
    // Activity is ServerMsg variant 13 (0x0d); Failed is EntryStateView
    // variant 2; 1000 is the varint e8 07.
    let mut entry = ActivityEntryView::default();
    entry.id = 3;
    entry.command = "ls".into();
    entry.state = EntryStateView::Failed { exit: Some(1) };
    entry.started_unix_ms = Some(1000);
    entry.duration_ms = Some(5);
    entry.output_bytes = 10;
    entry.output_truncated = true;
    let mut activity = ServerMsg::Activity {
        term: TerminalId::from(7),
        reset: false,
        entries: vec![entry],
    };
    assert_bytes(
        &activity,
        "12 00 00 00 0d 07 00 01 03 02 6c 73 02 01 02 01 e8 07 01 05 0a 01",
    );
    activity = ServerMsg::TerminalNotification(notification());
    // The last variant (16, 0x10): an insert before it (not an append) moves its index.
    assert_bytes(
        &activity,
        "0e 00 00 00 10 07 01 01 02 68 69 02 6f 6b 01 02 01 01",
    );
}

#[test]
fn activity_output_and_consent_request_are_pinned() {
    // ActivityOutput is ServerMsg variant 14 (0x0e): term 7, entry 3, text
    // "ok" (length 2), truncated.
    assert_bytes(
        &ServerMsg::ActivityOutput {
            term: TerminalId::from(7),
            entry: 3,
            text: "ok".into(),
            truncated: true,
        },
        "07 00 00 00 0e 07 03 02 6f 6b 01",
    );
    // ConsentRequest is ServerMsg variant 15 (0x0f): four strings, each its
    // length then its bytes ("a", "A", "/p", "{}").
    let mut consent = ConsentView::default();
    consent.adapter = "a".into();
    consent.agent_name = "A".into();
    consent.path = "/p".into();
    consent.addition = "{}".into();
    assert_bytes(
        &ServerMsg::ConsentRequest(consent),
        "0b 00 00 00 0f 01 61 01 41 02 2f 70 02 7b 7d",
    );
}

#[test]
fn overview_messages_are_pinned() {
    // Appended in PROTO_VERSION 9: AttachTo::Overview is variant 3; Reveal is
    // ClientMsg variant 40 (0x28), its token an Option<String>.
    assert_bytes(
        &ClientMsg::Attach {
            to: AttachTo::Overview,
            launch: None,
            env: Box::default(),
        },
        "07 00 00 00 16 03 00 00 00 00 00",
    );
    assert_bytes(
        &ClientMsg::Reveal {
            term: TerminalId::from(7),
            activation_token: Some("t".into()),
        },
        "05 00 00 00 28 07 01 01 74",
    );
    // Raise is ServerMsg variant 18 (0x12); Overview is 17 (0x11).
    assert_bytes(
        &ServerMsg::Raise {
            activation_token: None,
        },
        "02 00 00 00 12 00",
    );
    let mut view = TerminalView::default();
    view.id = TerminalId::from(5);
    view.status = StatusView::NeedsYou;
    let mut term = OverviewTerminal::default();
    term.view = view;
    term.title = "sh".into();
    term.attention = AttentionView::Muted;
    term.busy = true;
    let mut tab = OverviewTab::default();
    tab.id = TabId::from(3);
    tab.title = "t".into();
    tab.status = StatusView::NeedsYou;
    tab.terminals = vec![term];
    let mut ws = OverviewWorkspace::default();
    ws.id = WorkspaceId::from(7);
    ws.name = "w".into();
    ws.detached_at_unix = Some(1000);
    ws.tabs = vec![tab];
    let mut overview = OverviewView::default();
    overview.workspaces = vec![ws];
    // workspaces: len 1; workspace: id 7, name "w", window None, detached
    // Some(1000 = e8 07), active_tab 0, tabs len 1; tab: id 3, title "t",
    // status 6, terminals len 1; terminal: view (id 5, context None, status 6,
    // no message, no agent, no profile, no held command), title "sh", cwd None, attention 1 (Muted),
    // looking false, busy true; scratch None; desktop: three false bools.
    assert_bytes(
        &ServerMsg::Overview(overview),
        "22 00 00 00 11 01 07 01 77 00 01 e8 07 00 01 03 01 74 06 01 05 00 06 00 00 00 00 02 73 68 00 01 00 01 00 00 00 00",
    );
}

fn at(line: u64, offset: u32) -> Pos {
    Pos::new(ScreenView::Primary, line, offset)
}

#[test]
fn key_and_text_messages_are_pinned() {
    // Appended in PROTO_VERSION 10, after the Overview's seven: Key is ClientMsg variant 45 (0x2d),
    // Text 46, FocusReport 47. A `Char` key is `KeyCode` variant 0 then the char as a
    // length-prefixed string; `Named` is variant 1, and `KeyName::F` is variant 76 (0x4c).
    let mut event = KeyEvent::new(KeyCode::Char('a'), KeyKind::Press);
    event.mods = 5;
    event.text = "a".into();
    event.shifted = Some('A');
    event.base_layout = Some('a');
    assert_bytes(
        &ClientMsg::Key {
            term: TerminalId::from(7),
            event,
        },
        "0f 00 00 00 2d 07 00 01 61 05 00 01 61 01 01 41 01 01 61",
    );
    assert_bytes(
        &ClientMsg::Key {
            term: TerminalId::from(7),
            event: KeyEvent::new(KeyCode::Named(KeyName::F(12)), KeyKind::Release),
        },
        "0a 00 00 00 2d 07 01 4c 0c 00 02 00 00 00",
    );
    assert_bytes(
        &ClientMsg::Text {
            term: TerminalId::from(7),
            text: "日本".into(),
        },
        "09 00 00 00 2e 07 06 e6 97 a5 e6 9c ac",
    );
    assert_bytes(
        &ClientMsg::FocusReport {
            term: TerminalId::from(7),
            focused: true,
        },
        "03 00 00 00 2f 07 01",
    );
}

#[test]
fn query_messages_are_pinned() {
    let term = TerminalId::from(7);
    let range = PosRange::new(at(300, 5), at(300, 9));
    // ClientMsg variants 48 (0x30) to 50. A `Pos` is screen (0 primary), line varint, offset varint.
    assert_bytes(
        &ClientMsg::SelectRange {
            term,
            range: PosRange::new(at(300, 5), Pos::new(ScreenView::Alternate, 2, 0)),
            block: true,
        },
        "0a 00 00 00 30 07 00 ac 02 05 01 02 00 01",
    );
    assert_bytes(
        &ClientMsg::Span {
            term,
            request: 3,
            at: at(300, 5),
            kind: SpanKind::Line,
            word_chars: "-_".into(),
        },
        "0b 00 00 00 31 07 03 00 ac 02 05 01 02 2d 5f",
    );
    // The query is pattern, kind (literal), case (smart is 2), from, direction (backward is 1).
    assert_bytes(
        &ClientMsg::Search {
            term,
            request: 4,
            query: SearchQuery::new("ab".into(), at(300, 5)),
        },
        "0d 00 00 00 32 07 04 02 61 62 00 02 00 ac 02 05 01",
    );
    // ServerMsg variants 21 (0x15) and 22, after the Overview's four.
    assert_bytes(
        &ServerMsg::Span {
            term,
            request: 3,
            range: Some(range),
        },
        "0c 00 00 00 15 07 03 01 00 ac 02 05 00 ac 02 09",
    );
    assert_bytes(
        &ServerMsg::Span {
            term,
            request: 3,
            range: None,
        },
        "04 00 00 00 15 07 03 00",
    );
    let result = |outcome| ServerMsg::SearchResult {
        term,
        request: 4,
        outcome,
    };
    assert_bytes(
        &result(SearchOutcome::Found(range)),
        "0c 00 00 00 16 07 04 00 00 ac 02 05 00 ac 02 09",
    );
    assert_bytes(&result(SearchOutcome::NotFound), "04 00 00 00 16 07 04 01");
    assert_bytes(&result(SearchOutcome::Gone), "04 00 00 00 16 07 04 02");
    assert_bytes(
        &result(SearchOutcome::BadPattern("x".into())),
        "06 00 00 00 16 07 04 03 01 78",
    );
    // Appended in PROTO_VERSION 12: SearchVisible is ClientMsg variant 51 (0x33) and ScrollTo 52 (0x34);
    // SearchMatches is ServerMsg variant 24 (0x18).
    assert_bytes(
        &ClientMsg::SearchVisible {
            term,
            request: 5,
            query: SearchQuery::new("ab".into(), at(300, 5)),
            within: range,
        },
        "15 00 00 00 33 07 05 02 61 62 00 02 00 ac 02 05 01 00 ac 02 05 00 ac 02 09",
    );
    assert_bytes(
        &ClientMsg::ScrollTo {
            term,
            at: at(300, 5),
        },
        "06 00 00 00 34 07 00 ac 02 05",
    );
    assert_bytes(
        &ServerMsg::SearchMatches {
            term,
            request: 5,
            matches: vec![range],
        },
        "0c 00 00 00 18 07 05 01 00 ac 02 05 00 ac 02 09",
    );
    assert_bytes(
        &ServerMsg::SearchMatches {
            term,
            request: 5,
            matches: vec![],
        },
        "04 00 00 00 18 07 05 00",
    );
    // Appended in PROTO_VERSION 13: ScrollToOffset is ClientMsg variant 53 (0x35); the offset is a varint.
    assert_bytes(
        &ClientMsg::ScrollToOffset { term, offset: 300 },
        "04 00 00 00 35 07 ac 02",
    );
    assert_bytes(
        &ClientMsg::ScrollToOffset { term, offset: 0 },
        "03 00 00 00 35 07 00",
    );
}

#[test]
fn clear_all_is_pinned() {
    // Appended in PROTO_VERSION 14, after ScrollToOffset: MarkAllSeen is ClientMsg variant 54 (0x36),
    // a unit variant with no fields.
    assert_bytes(&ClientMsg::MarkAllSeen, "01 00 00 00 36");
}

#[test]
fn promote_pane_is_pinned() {
    // Appended in PROTO_VERSION 15, after MarkAllSeen: PromotePane is ClientMsg variant 55 (0x37),
    // with one TerminalId field (a varint).
    assert_bytes(
        &ClientMsg::PromotePane {
            term: TerminalId::from(3),
        },
        "02 00 00 00 37 03",
    );
}

#[test]
fn preview_size_messages_are_pinned() {
    // Appended in PROTO_VERSION 17, after EndWorkspace: ReleasePreviewSize is ClientMsg variant 57 (0x39),
    // with one TerminalId field (a varint).
    assert_bytes(
        &ClientMsg::ReleasePreviewSize {
            term: TerminalId::from(3),
        },
        "02 00 00 00 39 03",
    );
    // After SearchMatches: SizeReleased is ServerMsg variant 25 (0x19), with one TerminalId field.
    assert_bytes(
        &ServerMsg::SizeReleased {
            term: TerminalId::from(3),
        },
        "02 00 00 00 19 03",
    );
}

#[test]
fn single_window_mode_is_pinned() {
    // Appended in PROTO_VERSION 17, after Switcher: WindowModeView::Single is 2. SetPrefs is ClientMsg variant
    // 30 (0x1e); auto workspace per repo off is 0.
    let mut prefs = ClientPrefs::default();
    prefs.window_mode = WindowModeView::Single;
    assert_bytes(&ClientMsg::SetPrefs(prefs), "03 00 00 00 1e 02 00");
}

#[test]
fn attach_env_is_pinned() {
    // Appended in PROTO_VERSION 18: `Attach.env` is a `ClientEnv` of four Option<String>s, in the order
    // display, wayland_display, ssh_auth_sock, session_bus.
    let mut env = ClientEnv::default();
    env.display = Some(":0".into());
    env.wayland_display = Some("w".into());
    env.session_bus = Some("b".into());
    assert_bytes(
        &ClientMsg::Attach {
            to: AttachTo::Default,
            launch: None,
            env: Box::new(env),
        },
        "0e 00 00 00 16 00 00 01 02 3a 30 01 01 77 00 01 01 62",
    );
}

#[test]
fn launch_handoff_is_pinned() {
    // Appended in PROTO_VERSION 17, after Tray: AttachTo::Handoff is variant 5, its request then an
    // Option<String> token. Attach is ClientMsg variant 22 (0x16); launch None is 0. HandoffRequest:
    // Raise 0, NewWorkspace 1 (an Option<TerminalId>), Workspace 2 (a varint id).
    let attach = |request| ClientMsg::Attach {
        to: AttachTo::Handoff {
            request,
            activation_token: Some("t".into()),
        },
        launch: None,
        env: Box::default(),
    };
    assert_bytes(
        &attach(HandoffRequest::Raise),
        "0b 00 00 00 16 05 00 01 01 74 00 00 00 00 00",
    );
    assert_bytes(
        &attach(HandoffRequest::NewWorkspace {
            cwd_from: Some(TerminalId::from(9)),
        }),
        "0d 00 00 00 16 05 01 01 09 01 01 74 00 00 00 00 00",
    );
    assert_bytes(
        &ClientMsg::Attach {
            to: AttachTo::Handoff {
                request: HandoffRequest::Workspace(WorkspaceId::from(7)),
                activation_token: None,
            },
            launch: None,
            env: Box::default(),
        },
        "0a 00 00 00 16 05 02 07 00 00 00 00 00 00",
    );
    // After SizeReleased: HandedOff is ServerMsg variant 26 (0x1a), with no fields.
    assert_bytes(&ServerMsg::HandedOff, "01 00 00 00 1a");
}

#[test]
fn move_terminal_to_new_window_is_pinned() {
    // Appended in PROTO_VERSION 21, after AnswerHeld: MoveTerminalToNewWindow is ClientMsg variant 60
    // (0x3c), with one TerminalId field (a varint).
    assert_bytes(
        &ClientMsg::MoveTerminalToNewWindow {
            term: TerminalId::from(5),
        },
        "02 00 00 00 3c 05",
    );
}

#[test]
fn raise_workspace_is_pinned() {
    // Appended in PROTO_VERSION 17, after ReleasePreviewSize: RaiseWorkspace is ClientMsg variant 58
    // (0x3a), a WorkspaceId (a varint) then an Option<String> token.
    assert_bytes(
        &ClientMsg::RaiseWorkspace {
            workspace: WorkspaceId::from(7),
            activation_token: Some("tok".into()),
        },
        "07 00 00 00 3a 07 01 03 74 6f 6b",
    );
    assert_bytes(
        &ClientMsg::RaiseWorkspace {
            workspace: WorkspaceId::from(7),
            activation_token: None,
        },
        "03 00 00 00 3a 07 00",
    );
}

#[test]
fn held_commands_are_pinned() {
    // Appended in PROTO_VERSION 20, after RaiseWorkspace: AnswerHeld is ClientMsg variant 59 (0x3b), a
    // TerminalId (a varint) then a bool.
    assert_bytes(
        &ClientMsg::AnswerHeld {
            term: TerminalId::from(3),
            run: true,
        },
        "03 00 00 00 3b 03 01",
    );
    // TerminalView's `held_command` follows `profile`: Some is 01, then the length-prefixed string.
    let mut term = TerminalView::default();
    term.id = TerminalId::from(9);
    term.held_command = Some("make".into());
    let mut ws = WorkspaceView::default();
    ws.id = WorkspaceId::from(7);
    ws.terminals = vec![term];
    assert_bytes(
        &ServerMsg::Workspace(ws),
        "14 00 00 00 02 07 00 00 00 00 01 09 00 00 00 00 00 01 04 6d 61 6b 65 00",
    );
}

#[test]
fn link_messages_are_pinned() {
    let term = TerminalId::from(7);
    let range = PosRange::new(at(300, 5), at(300, 9));
    // Appended in PROTO_VERSION 22, after MoveTerminalToNewWindow: LinkAt is ClientMsg variant 61 (0x3d): term,
    // request, then a `Pos`.
    assert_bytes(
        &ClientMsg::LinkAt {
            term,
            request: 3,
            at: at(300, 5),
        },
        "07 00 00 00 3d 07 03 00 ac 02 05",
    );
    // After HandedOff: Link is ServerMsg variant 27 (0x1b): term, request, then an Option<LinkView>; a
    // LinkView is its ranges (a length, then each range) and its target (the variant, then its fields).
    let link = |ranges: Vec<PosRange>, target| ServerMsg::Link {
        term,
        request: 3,
        link: Some(LinkView::new(ranges, target)),
    };
    assert_bytes(
        &link(vec![range], LinkTargetView::Url("ab".into())),
        "11 00 00 00 1b 07 03 01 01 00 ac 02 05 00 ac 02 09 00 02 61 62",
    );
    assert_bytes(
        &link(
            vec![],
            LinkTargetView::File {
                path: "/p".into(),
                line: Some(3),
                col: None,
            },
        ),
        "0c 00 00 00 1b 07 03 01 00 01 02 2f 70 01 03 00",
    );
    assert_bytes(
        &link(vec![], LinkTargetView::RefusedScheme("x".into())),
        "08 00 00 00 1b 07 03 01 00 02 01 78",
    );
    assert_bytes(
        &link(vec![], LinkTargetView::RefusedHost("h".into())),
        "08 00 00 00 1b 07 03 01 00 03 01 68",
    );
    assert_bytes(
        &ServerMsg::Link {
            term,
            request: 3,
            link: None,
        },
        "04 00 00 00 1b 07 03 00",
    );
}
