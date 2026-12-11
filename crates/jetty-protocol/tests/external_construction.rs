//! Proves other crates can build the `non_exhaustive` types the way the server does.

use jetty_protocol::{
    AttachTo, BranchView, CaseMode, ClientEnv, ClientMsg, ClientPrefs, ContextView, CursorShape,
    Direction, EncodedRow, KeyCode, KeyEvent, KeyKind, KeyName, LaunchCwd, LaunchPlace, LaunchSpec,
    LinkTargetView, LinkView, Modes, MouseMode, PatternKind, Pos, PosRange, RowBuilder,
    ScratchView, ScreenView, SearchOutcome, SearchQuery, ServerMsg, Style, TermUpdate, TerminalId,
    TerminalView, WindowModeView, WorkspaceId, WorkspaceSummary, WorkspaceTarget, WorkspaceView,
    flags,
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
        launch: None,
        env: Box::default(),
    };
    assert!(matches!(
        attach,
        ClientMsg::Attach {
            to: AttachTo::Workspace(_),
            ..
        }
    ));
    assert_eq!(AttachTo::default(), AttachTo::Default);
    let fresh = AttachTo::NewWorkspace {
        cwd_from: Some(TerminalId::from(9)),
        name: Some("release prep".into()),
    };
    assert!(matches!(
        fresh,
        AttachTo::NewWorkspace {
            cwd_from: Some(t),
            name: Some(ref n),
        } if t == TerminalId::from(9) && n == "release prep"
    ));
}

#[test]
fn client_can_build_a_launch() {
    let mut spec = LaunchSpec::default();
    spec.profile = "Claude Code here".into();
    spec.command = vec!["claude".into()];
    spec.cwd = LaunchCwd::FromTerminal(TerminalId::from(4));
    spec.env = vec![("A".into(), "b".into())];
    spec.shell_integration = true;
    spec.agent = Some("claude-code".into());
    let msg = ClientMsg::Launch {
        spec: spec.clone(),
        place: LaunchPlace::default(),
    };
    assert!(matches!(
        msg,
        ClientMsg::Launch {
            place: LaunchPlace::NewTab,
            ..
        }
    ));
    let attach = ClientMsg::Attach {
        to: AttachTo::default(),
        launch: Some(spec),
        env: Box::default(),
    };
    assert!(jetty_protocol::validate_client_msg(&attach).is_ok());
}

#[test]
fn client_can_build_a_client_env() {
    let mut env = ClientEnv::default();
    env.display = Some(":0".into());
    env.wayland_display = Some("wayland-1".into());
    env.ssh_auth_sock = Some("/run/user/1000/ssh-agent.socket".into());
    env.session_bus = Some("unix:path=/run/user/1000/bus".into());
    let attach = ClientMsg::Attach {
        to: AttachTo::default(),
        launch: None,
        env: Box::new(env),
    };
    assert!(jetty_protocol::validate_client_msg(&attach).is_ok());
    assert_eq!(ClientEnv::default().session_bus, None);
}

#[test]
fn client_and_server_can_build_workspace_types() {
    let mut ctx = ContextView::default();
    ctx.repo = "/r/.git".into();
    ctx.repo_name = "r".into();
    ctx.worktree = Some("/r/wt".into());
    ctx.branch = BranchView::Detached("abc1234".into());
    let mut term = TerminalView::default();
    term.id = TerminalId::from(9);
    term.context = Some(ctx);
    let mut ws = WorkspaceView::default();
    ws.terminals = vec![term];
    ws.repo = Some("/r/.git".into());
    assert_eq!(ws.terminals.len(), 1);

    let mut sum = WorkspaceSummary::default();
    sum.id = WorkspaceId::from(7);
    sum.name = "jetty".into();
    sum.shown = true;
    sum.repo = None;
    sum.tabs = 2;
    let list = ServerMsg::Workspaces(vec![sum]);
    assert!(jetty_protocol::validate_server_msg(&list).is_ok());

    let mut prefs = ClientPrefs::default();
    assert_eq!(prefs.window_mode, WindowModeView::Window);
    prefs.window_mode = WindowModeView::Switcher;
    prefs.auto_workspace_per_repo = true;
    let msgs = [
        ClientMsg::SetPrefs(prefs),
        ClientMsg::SwitchWorkspace {
            to: AttachTo::default(),
            launch: None,
        },
        ClientMsg::RenameWorkspace {
            workspace: WorkspaceId::from(7),
            name: "x".into(),
        },
        ClientMsg::MoveTabToWorkspace {
            tab: jetty_protocol::TabId::from(1),
            to: WorkspaceTarget::New,
        },
        ClientMsg::MoveTerminalToWorkspace {
            term: TerminalId::from(1),
            to: WorkspaceTarget::Existing(WorkspaceId::from(7)),
        },
    ];
    for m in &msgs {
        assert!(jetty_protocol::validate_client_msg(m).is_ok(), "{m:?}");
    }
}

#[test]
fn server_and_client_can_build_overview_types() {
    use jetty_protocol::{
        AttentionView, DesktopServicesView, OverviewRequest, OverviewTab, OverviewTerminal,
        OverviewView, OverviewWorkspace, StatusView, TabId,
    };
    let mut term = OverviewTerminal::default();
    term.view.id = TerminalId::from(4);
    term.view.status = StatusView::NeedsYou;
    term.title = "zsh".into();
    term.cwd = Some("/home".into());
    term.attention = AttentionView::Muted;
    term.looking = true;
    term.busy = true;
    let mut tab = OverviewTab::default();
    tab.id = TabId::from(1);
    tab.terminals = vec![term.clone()];
    let mut ws = OverviewWorkspace::default();
    ws.id = WorkspaceId::from(7);
    ws.tabs = vec![tab];
    ws.scratch_terminal = Some(term);
    let mut desktop = DesktopServicesView::default();
    desktop.checked = true;
    let mut view = OverviewView::default();
    view.workspaces = vec![ws];
    view.desktop = desktop;
    assert!(jetty_protocol::validate_server_msg(&ServerMsg::Overview(view)).is_ok());
    assert_eq!(OverviewRequest::default(), OverviewRequest::Show);
    assert_eq!(AttentionView::default(), AttentionView::Normal);
    let reveal = ClientMsg::Reveal {
        term: TerminalId::from(4),
        activation_token: Some("tok".into()),
    };
    assert!(jetty_protocol::validate_client_msg(&reveal).is_ok());
}

#[test]
fn new_wire_types_are_constructible() {
    let start = Pos::new(ScreenView::Alternate, 4, 2);
    let mut end = Pos::new(ScreenView::Alternate, 4, 9);
    end.offset = 10;
    let range = PosRange::new(start, end);

    let mut event = KeyEvent::new(KeyCode::Named(KeyName::Enter), KeyKind::Repeat);
    event.mods = 1;
    event.text = "\r".into();
    event.shifted = Some('A');
    event.base_layout = Some('a');

    let mut query = SearchQuery::new("a+".into(), start);
    query.kind = PatternKind::Regex;
    query.case = CaseMode::Insensitive;
    query.direction = Direction::Forward;

    let msgs = [
        ClientMsg::Key {
            term: TerminalId::from(1),
            event,
        },
        ClientMsg::Text {
            term: TerminalId::from(1),
            text: "x".into(),
        },
        ClientMsg::SelectRange {
            term: TerminalId::from(1),
            range,
            block: false,
        },
        ClientMsg::Search {
            term: TerminalId::from(1),
            request: 1,
            query,
        },
    ];
    for m in &msgs {
        assert!(jetty_protocol::validate_client_msg(m).is_ok(), "{m:?}");
    }
    let found = ServerMsg::SearchResult {
        term: TerminalId::from(1),
        request: 1,
        outcome: SearchOutcome::Found(range),
    };
    assert!(jetty_protocol::validate_server_msg(&found).is_ok());
}

#[test]
fn link_types_are_constructible() {
    let at = Pos::new(ScreenView::Primary, 4, 2);
    let link = ServerMsg::Link {
        term: TerminalId::from(1),
        request: 1,
        link: Some(LinkView::new(
            vec![PosRange::new(at, at)],
            LinkTargetView::File {
                path: "/a".into(),
                line: Some(1),
                col: Some(2),
            },
        )),
    };
    assert!(jetty_protocol::validate_server_msg(&link).is_ok());
    let ask = ClientMsg::LinkAt {
        term: TerminalId::from(1),
        request: 1,
        at,
    };
    assert!(jetty_protocol::validate_client_msg(&ask).is_ok());
}
