//! The Overview model's tests: row snapshots (one line per row, indented by
//! depth), selection, actions and outcomes.

use jetty_protocol::{
    AttachTo, AttentionView, BranchView, ClientMsg, ContextView, DesktopServicesView, OverviewTab,
    OverviewTerminal, OverviewView, OverviewWorkspace, SessionId, SessionView, StatusView, TabId,
    TerminalId, WindowId, WorkspaceId, WorkspaceSummary, WorkspaceTarget,
};

use super::*;
use crate::app::WindowTarget;
use jetty_config::{RowLayout, WindowMode};

pub(super) fn term(id: u64, title: &str, status: StatusView) -> OverviewTerminal {
    let mut t = OverviewTerminal::default();
    t.view.id = TerminalId::from(id);
    t.view.status = status;
    t.title = title.to_owned();
    t
}

fn in_repo(t: OverviewTerminal, worktree: Option<&str>, branch: &str) -> OverviewTerminal {
    in_named_repo(t, "jetty", worktree, branch)
}

/// `t` in repository `repo` (at `/src/<repo>/.git`), in `worktree`, on
/// `branch`.
fn in_named_repo(
    mut t: OverviewTerminal,
    repo: &str,
    worktree: Option<&str>,
    branch: &str,
) -> OverviewTerminal {
    let mut c = ContextView::default();
    c.repo = format!("/src/{repo}/.git");
    c.repo_name = repo.to_owned();
    c.worktree = worktree.map(str::to_owned);
    c.branch = BranchView::Named(branch.to_owned());
    t.view.context = Some(c);
    t
}

pub(super) fn tab(id: u64, title: &str, terminals: Vec<OverviewTerminal>) -> OverviewTab {
    let mut t = OverviewTab::default();
    t.id = TabId::from(id);
    t.title = title.to_owned();
    t.terminals = terminals;
    t
}

pub(super) fn ws(
    id: u64,
    name: &str,
    window: Option<u64>,
    detached_at: Option<u64>,
    tabs: Vec<OverviewTab>,
) -> OverviewWorkspace {
    let mut w = OverviewWorkspace::default();
    w.id = WorkspaceId::from(id);
    w.name = name.to_owned();
    w.window = window.map(WindowId::from);
    w.detached_at_unix = detached_at;
    w.tabs = tabs;
    w
}

pub(super) fn view(workspaces: Vec<OverviewWorkspace>) -> OverviewView {
    let mut v = OverviewView::default();
    v.workspaces = workspaces;
    v.desktop = services(true, true, true);
    v
}

fn services(checked: bool, tray_host: bool, notification_service: bool) -> DesktopServicesView {
    let mut d = DesktopServicesView::default();
    d.checked = checked;
    d.tray_host = tray_host;
    d.notification_service = notification_service;
    d
}

pub(super) fn session(id: u64, title: &str, cwd: Option<&str>, cmd: Option<&str>) -> SessionView {
    let mut s = SessionView::default();
    s.id = SessionId::from(id);
    s.title = title.to_owned();
    s.cwd = cwd.map(str::to_owned);
    s.last_command = cmd.map(str::to_owned);
    s
}

fn all_rows(v: &OverviewView, closed: &[SessionView], here: Option<u64>) -> Vec<Row> {
    rows(
        v,
        closed,
        &workspace_list(StateFilter::All),
        &Collapsed::default(),
        here.map(WindowId::from),
        None,
    )
}

/// The workspace grouping with `filter` and no query: today's list.
fn workspace_list(filter: StateFilter) -> ListOptions {
    ListOptions {
        group: GroupBy::Workspace,
        filter,
        ..Default::default()
    }
}

/// The status grouping with `query`.
fn status_list(query: &str) -> ListOptions {
    ListOptions {
        group: GroupBy::Status,
        query: query.to_owned(),
        ..Default::default()
    }
}

fn at(mut t: OverviewTerminal, cwd: &str) -> OverviewTerminal {
    t.cwd = Some(cwd.to_owned());
    t
}

/// One line per row, indented by depth: sections and notices at 0, groups
/// and ungrouped terminals at 1, grouped terminals at 2.
fn render(rows: &[Row]) -> String {
    render_as(rows, false)
}

/// [`render`] for the status grouping: a terminal shows where it is
/// (`title  [workspace · folder · branch]`).
fn render_status(rows: &[Row]) -> String {
    render_as(rows, true)
}

fn render_as(rows: &[Row], by_status: bool) -> String {
    let mut out = String::new();
    for r in rows {
        let (depth, text) = match r {
            Row::Notice { text } => (0, format!("! {text}")),
            Row::Workspace {
                name,
                repo_line,
                place,
                here,
                collapsed,
                ..
            } => {
                let place = match place {
                    Place::Window(w) if *here => format!("window {} (here)", w.0),
                    Place::Window(w) => format!("window {}", w.0),
                    Place::Detached => "detached".to_owned(),
                };
                let repo = if repo_line.is_empty() {
                    String::new()
                } else {
                    format!("  {repo_line}")
                };
                (0, format!("{} {name}{repo}  {place}", fold(*collapsed)))
            }
            Row::Group { label } => (1, label.clone()),
            Row::Terminal {
                title,
                branch,
                ws_name,
                folder,
                ..
            } if by_status => (
                1,
                format!(
                    "{title}  [{ws_name} \u{b7} {} \u{b7} {}]",
                    folder.as_deref().unwrap_or("-"),
                    branch.as_deref().unwrap_or("-")
                ),
            ),
            Row::Terminal {
                title,
                status,
                branch,
                attention,
                busy,
                tab,
                grouped,
                ..
            } => {
                let depth = if *grouped { 2 } else { 1 };
                let mut s = format!("{title}  [{status:?}]");
                if let Some(b) = branch {
                    s.push_str("  ");
                    s.push_str(b);
                }
                match attention {
                    AttentionView::Muted => s.push_str("  muted"),
                    AttentionView::Watched => s.push_str("  watched"),
                    _ => {}
                }
                if *busy {
                    s.push_str("  busy");
                }
                if tab.is_none() {
                    s.push_str("  (scratch terminal)");
                }
                (depth, s)
            }
            Row::StatusHeader { status, count } => (
                0,
                format!("## {} ({count})", super::list::status_heading(*status)),
            ),
            Row::QuietHeader { count, collapsed } => {
                (0, format!("{} Quiet ({count})", fold(*collapsed)))
            }
            Row::ClosedHeader { count, collapsed } => {
                (0, format!("{} Recently Closed ({count})", fold(*collapsed)))
            }
            Row::Closed {
                title,
                cwd,
                has_command,
                ..
            } => (
                1,
                format!(
                    "{title}  {}{}",
                    cwd.as_deref().unwrap_or("-"),
                    if *has_command { "  has command" } else { "" }
                ),
            ),
        };
        out.push_str(&"  ".repeat(depth));
        out.push_str(&text);
        out.push('\n');
    }
    out
}

fn fold(collapsed: bool) -> char {
    if collapsed { '▸' } else { '▾' }
}

/// A busy terminal and an agent that needs the user, in two shown windows
/// and two detached workspaces.
fn sample() -> OverviewView {
    let mut busy = term(2, "cargo watch", StatusView::Working);
    busy.busy = true;
    let mut muted = term(3, "psql staging", StatusView::Idle);
    muted.attention = AttentionView::Muted;
    view(vec![
        ws(
            1,
            "terminal-emulator",
            Some(1),
            None,
            vec![
                tab(
                    10,
                    "claude",
                    vec![term(1, "claude: plan", StatusView::NeedsYou)],
                ),
                tab(11, "build", vec![busy]),
            ],
        ),
        ws(
            2,
            "docs",
            Some(2),
            None,
            vec![tab(
                12,
                "notes",
                vec![term(4, "vim notes", StatusView::Done)],
            )],
        ),
        ws(
            3,
            "old",
            None,
            Some(100),
            vec![tab(13, "ssh", vec![term(5, "ssh box", StatusView::Idle)])],
        ),
        ws(4, "ops", None, Some(200), vec![tab(14, "db", vec![muted])]),
    ])
}

#[test]
fn snapshot_two_windows_and_a_detached() {
    let closed = [session(9, "htop", Some("/tmp"), None)];
    // terminal-emulator's terminals share one worktree of `jetty`.
    let mut v = sample();
    for t in v.workspaces[0]
        .tabs
        .iter_mut()
        .flat_map(|tab| tab.terminals.iter_mut())
    {
        *t = in_repo(t.clone(), Some("/src/jetty"), "main");
    }
    insta::assert_snapshot!(render(&all_rows(&v, &closed, Some(2))));
}

#[test]
fn snapshot_filter_needs_you() {
    let r = rows(
        &sample(),
        &[session(9, "htop", None, None)],
        &workspace_list(StateFilter::Only(StatusView::NeedsYou)),
        &Collapsed::default(),
        Some(WindowId::from(1)),
        None,
    );
    insta::assert_snapshot!(render(&r));
}

#[test]
fn snapshot_collapsed_and_closed() {
    let mut c = Collapsed::default();
    c.toggle_workspace(WorkspaceId::from(1));
    c.toggle_closed();
    let closed = [
        session(9, "htop", Some("/tmp"), None),
        session(8, "npm start", Some("/web"), Some("npm start")),
    ];
    let r = rows(
        &sample(),
        &closed,
        &workspace_list(StateFilter::All),
        &c,
        None,
        None,
    );
    insta::assert_snapshot!(render(&r));
    c.toggle_closed();
    let r = rows(
        &sample(),
        &closed,
        &workspace_list(StateFilter::All),
        &c,
        None,
        None,
    );
    insta::assert_snapshot!("snapshot_collapsed_and_closed_open_closed", render(&r));
}

#[test]
fn snapshot_scratch_last() {
    let mut w = ws(
        1,
        "main",
        Some(1),
        None,
        vec![tab(10, "zsh", vec![term(1, "zsh", StatusView::Idle)])],
    );
    w.scratch_terminal = Some(term(2, "ignored title", StatusView::NewOutput));
    insta::assert_snapshot!(render(&all_rows(&view(vec![w]), &[], Some(1))));
}

#[test]
fn snapshot_missing_services_notice() {
    let mut v = sample();
    v.desktop = services(true, false, false);
    insta::assert_snapshot!(render(&all_rows(&v, &[], Some(1))));
    // Not checked yet: no notice.
    v.desktop = services(false, false, false);
    assert!(
        all_rows(&v, &[], Some(1))
            .iter()
            .all(|r| !matches!(r, Row::Notice { .. }))
    );
}

#[test]
fn snapshot_grouped_by_worktree() {
    let mut w = ws(
        1,
        "jetty",
        Some(1),
        None,
        vec![
            tab(
                10,
                "a",
                vec![in_repo(
                    term(1, "claude: plan-architecture", StatusView::Idle),
                    Some("/src/jetty"),
                    "main",
                )],
            ),
            tab(
                11,
                "b",
                vec![in_repo(
                    term(2, "claude: multiline-tabs", StatusView::NeedsYou),
                    Some("/src/jetty-feat-tabs"),
                    "feat-tabs",
                )],
            ),
            tab(
                14,
                "e",
                vec![{
                    // Context whose branch is not known yet: still in its group.
                    let mut t = in_repo(
                        term(6, "just cloned", StatusView::Idle),
                        Some("/src/jetty-feat-tabs"),
                        "x",
                    );
                    if let Some(c) = t.view.context.as_mut() {
                        c.branch = BranchView::Unknown;
                    }
                    t
                }],
            ),
            tab(12, "c", vec![term(3, "zsh", StatusView::Idle)]),
            tab(
                13,
                "d",
                vec![in_repo(
                    term(4, "cargo test", StatusView::Working),
                    Some("/src/jetty"),
                    "main",
                )],
            ),
        ],
    );
    w.scratch_terminal = Some(term(5, "", StatusView::Idle));
    // A detached workspace in one worktree of `jetty`.
    let review = ws(
        2,
        "review",
        None,
        Some(100),
        vec![tab(
            15,
            "f",
            vec![in_repo(
                term(7, "git log", StatusView::Idle),
                Some("/src/jetty-review"),
                "review",
            )],
        )],
    );
    insta::assert_snapshot!(render(&all_rows(&view(vec![w, review]), &[], Some(1))));
}

/// The contexts of `terms`, the ones without context left out.
fn contexts(terms: &[OverviewTerminal]) -> Vec<&ContextView> {
    terms
        .iter()
        .filter_map(|t| t.view.context.as_ref())
        .collect()
}

fn idle(id: u64) -> OverviewTerminal {
    term(id, "zsh", StatusView::Idle)
}

#[test]
fn repo_line_without_context_is_empty() {
    let terms = [idle(1), idle(2)];
    assert_eq!(model::repo_line("notes", &contexts(&terms)), "");
}

#[test]
fn repo_line_one_worktree_shows_repo_and_the_most_reported_branch() {
    let wt = Some("/src/jetty");
    let terms = [
        in_repo(idle(1), wt, "fix"),
        in_repo(idle(2), wt, "main"),
        idle(3),
        in_repo(idle(4), wt, "main"),
    ];
    assert_eq!(
        model::repo_line("notes", &contexts(&terms)),
        "jetty \u{b7} main"
    );
    // A tie goes to the branch reported first.
    let terms = [in_repo(idle(1), wt, "fix"), in_repo(idle(2), wt, "main")];
    assert_eq!(
        model::repo_line("notes", &contexts(&terms)),
        "jetty \u{b7} fix"
    );
}

#[test]
fn repo_line_one_worktree_of_the_workspaces_own_repo_shows_only_the_branch() {
    let terms = [in_repo(idle(1), Some("/src/jetty"), "main")];
    assert_eq!(model::repo_line("jetty", &contexts(&terms)), "\u{b7} main");
}

#[test]
fn repo_line_several_worktrees_shows_the_repo_unless_it_is_the_workspace() {
    let terms = [
        in_repo(idle(1), Some("/src/jetty"), "main"),
        in_repo(idle(2), Some("/src/jetty-feat"), "feat"),
    ];
    assert_eq!(model::repo_line("notes", &contexts(&terms)), "jetty");
    assert_eq!(model::repo_line("jetty", &contexts(&terms)), "");
}

#[test]
fn repo_line_several_repos_lists_them_in_order_of_first_appearance() {
    let terms = [
        in_named_repo(idle(1), "notes", Some("/src/notes"), "main"),
        in_repo(idle(2), Some("/src/jetty"), "main"),
        in_named_repo(idle(3), "notes", Some("/src/notes"), "main"),
    ];
    assert_eq!(model::repo_line("x", &contexts(&terms)), "notes, jetty");
}

#[test]
fn repo_line_unknown_branch_leaves_the_branch_out() {
    let mut t = in_repo(idle(1), Some("/src/jetty"), "x");
    if let Some(c) = t.view.context.as_mut() {
        c.branch = BranchView::Unknown;
    }
    let terms = [t];
    assert_eq!(model::repo_line("notes", &contexts(&terms)), "jetty");
    assert_eq!(model::repo_line("jetty", &contexts(&terms)), "");
}

#[test]
fn single_worktree_workspace_has_no_group_row() {
    let wt = Some("/src/jetty");
    let w = ws(
        1,
        "notes",
        Some(1),
        None,
        vec![
            tab(10, "a", vec![in_repo(idle(1), wt, "main")]),
            tab(11, "b", vec![idle(2)]),
            tab(12, "c", vec![in_repo(idle(3), wt, "main")]),
        ],
    );
    let r = all_rows(&view(vec![w]), &[], Some(1));
    assert!(
        matches!(&r[0], Row::Workspace { repo_line, .. } if repo_line == "jetty \u{b7} main"),
        "{r:?}"
    );
    // Its terminals follow the header directly, in tab order, at depth 1.
    assert_eq!(ids(&r), [1, 2, 3]);
    assert_eq!(r.len(), 4, "{r:?}");
    assert!(
        r[1..]
            .iter()
            .all(|row| matches!(row, Row::Terminal { grouped: false, .. })),
        "{r:?}"
    );
    let t = list::texts(&r, None);
    assert!(t[1..].iter().all(|t| t.depth == 1));
}

/// Workspace 1 (shown here, two terminals), workspace 2 (one terminal,
/// folded), workspace 3 (empty), and one recently closed session.
fn card_rows() -> Vec<Row> {
    let v = view(vec![
        ws(
            1,
            "one",
            Some(1),
            None,
            vec![tab(10, "a", vec![idle(1), idle(2)])],
        ),
        ws(2, "two", Some(2), None, vec![tab(11, "b", vec![idle(3)])]),
        ws(3, "three", None, Some(5), vec![]),
    ]);
    let mut c = Collapsed::default();
    c.toggle_workspace(WorkspaceId::from(2));
    rows(
        &v,
        &[session(9, "htop", None, None)],
        &workspace_list(StateFilter::All),
        &c,
        Some(WindowId::from(1)),
        None,
    )
}

#[test]
fn card_parts_cover_each_workspace() {
    use list::CardPart;
    let t = list::texts(&card_rows(), None);
    let parts: Vec<CardPart> = t.iter().map(|t| t.card).collect();
    assert_eq!(
        parts,
        [
            CardPart::Header,
            CardPart::Body,
            CardPart::Last,
            CardPart::HeaderOnly,
            CardPart::HeaderOnly,
            CardPart::None,
            CardPart::None,
        ]
    );
    // The status grouping has no cards.
    let r = rows(
        &sample(),
        &[],
        &status_list(""),
        &unfolded(),
        Some(WindowId::from(1)),
        None,
    );
    assert!(
        list::texts(&r, None)
            .iter()
            .all(|t| t.card == CardPart::None)
    );
}

#[test]
fn cards_are_spaced_apart_and_padded_at_the_bottom() {
    use list::{CARD_GAP, CARD_PAD, ROW_H};
    let t = list::texts(&card_rows(), None);
    let mut tops = Vec::new();
    list::row_tops(&t, wide(RowLayout::Auto), &mut tops);
    let h = ROW_H;
    let one = 3.0 * h + CARD_PAD;
    let want = [
        0.0,
        h,
        2.0 * h,
        one,
        // Each later card, and Recently closed after a card, starts after
        // a gap.
        one + CARD_GAP + h,
        one + 2.0 * (CARD_GAP + h),
        one + 3.0 * (CARD_GAP + h),
        one + 3.0 * (CARD_GAP + h) + h,
    ];
    assert_eq!(tops, want);
}

/// The line modes of a list 900 points wide under `rows = layout`.
fn wide(layout: RowLayout) -> list::Lines {
    list::lines(layout, 900.0)
}

/// The line modes of a list 300 points wide under `rows = layout`.
fn narrow(layout: RowLayout) -> list::Lines {
    list::lines(layout, 300.0)
}

#[test]
fn workspace_header_is_two_lines_when_narrow() {
    use list::{ROW_H, ROW2_H};
    let t = list::texts(&card_rows(), None);
    let mut tops = Vec::new();
    list::row_tops(&t, narrow(RowLayout::Auto), &mut tops);
    assert_eq!(tops[1] - tops[0], ROW2_H);
    // Body rows keep one line.
    assert_eq!(tops[2] - tops[1], ROW_H);
    list::row_tops(&t, wide(RowLayout::Auto), &mut tops);
    assert_eq!(tops[1] - tops[0], ROW_H);
}

#[test]
fn header_lines_follow_the_width_and_status_rows_the_setting() {
    use list::{ROW_H, ROW2_H};
    let t = list::texts(&card_rows(), None);
    let mut tops = Vec::new();
    // The header wraps only when the list is narrow, whatever `rows` says.
    list::row_tops(&t, wide(RowLayout::TwoLine), &mut tops);
    assert_eq!(tops[1] - tops[0], ROW_H);
    list::row_tops(&t, narrow(RowLayout::OneLine), &mut tops);
    assert_eq!(tops[1] - tops[0], ROW2_H);
    // A status-view terminal follows `rows` (row 0 is its heading).
    let r = rows(
        &sample(),
        &[],
        &status_list(""),
        &unfolded(),
        Some(WindowId::from(1)),
        None,
    );
    let t = list::texts(&r, None);
    list::row_tops(&t, wide(RowLayout::TwoLine), &mut tops);
    assert_eq!(tops[2] - tops[1], ROW2_H);
    list::row_tops(&t, narrow(RowLayout::OneLine), &mut tops);
    assert_eq!(tops[2] - tops[1], ROW_H);
}

#[test]
fn a_scratch_only_workspace_is_a_header_and_a_last_row() {
    use list::CardPart;
    let mut w = ws(1, "solo", Some(1), None, vec![]);
    w.scratch_terminal = Some(idle(1));
    let r = all_rows(&view(vec![w]), &[], Some(1));
    let parts: Vec<(CardPart, bool)> = list::texts(&r, None)
        .iter()
        .map(|t| (t.card, t.gap))
        .collect();
    assert_eq!(parts, [(CardPart::Header, false), (CardPart::Last, false)]);
}

#[test]
fn notices_are_in_no_card_and_put_no_gap_before_the_first() {
    use list::CardPart;
    let mut v = sample();
    v.desktop = services(true, false, false);
    let r = all_rows(&v, &[], Some(1));
    let t = list::texts(&r, None);
    assert!(matches!(r[2], Row::Workspace { .. }), "{r:?}");
    let parts: Vec<(CardPart, bool)> = t[..3].iter().map(|t| (t.card, t.gap)).collect();
    assert_eq!(
        parts,
        [
            (CardPart::None, false),
            (CardPart::None, false),
            (CardPart::Header, false),
        ]
    );
}

#[test]
fn select_next_skips_headers_and_clamps() {
    let closed = [session(9, "htop", None, None)];
    let mut v = sample();
    v.desktop = services(true, false, true);
    let r = all_rows(&v, &closed, Some(1));
    let sel: Vec<usize> = (0..r.len())
        .filter(|&i| !matches!(r[i], Row::Notice { .. } | Row::Group { .. }))
        .collect();
    // The notice at 0 is skipped; the first selectable row is the first workspace.
    assert_eq!(select_next(&r, None, 1), Some(sel[0]));
    assert_eq!(select_next(&r, None, -1), Some(*sel.last().unwrap()));
    assert_eq!(select_next(&r, Some(sel[0]), -1), Some(sel[0]));
    assert_eq!(select_next(&r, Some(sel[0]), 1), Some(sel[1]));
    assert_eq!(
        select_next(&r, Some(sel[0]), 1000),
        Some(*sel.last().unwrap())
    );
    let header = r
        .iter()
        .position(|x| matches!(x, Row::ClosedHeader { .. }))
        .unwrap();
    // The Recently closed header is selectable (the keyboard folds it).
    assert_eq!(select_next(&r, Some(header - 1), 1), Some(header));
    assert_eq!(select_next(&r, Some(header), 1), Some(header + 1));
    assert_eq!(select_next(&r, Some(header + 1), -1), Some(header));
    assert_eq!(select_next(&[], Some(3), 1), None);
}

#[test]
fn filter_with_no_match_is_empty_not_a_panic() {
    let r = rows(
        &sample(),
        &[session(9, "htop", None, None)],
        &workspace_list(StateFilter::Only(StatusView::Failed)),
        &Collapsed::default(),
        None,
        None,
    );
    assert_eq!(r.len(), 0);
    assert_eq!(select_next(&r, None, 1), None);
    assert_eq!(select_next(&r, Some(0), -1), None);
}

fn row_of(rows: &[Row], id: u64) -> Row {
    rows.iter()
        .find(|r| matches!(r, Row::Terminal { id: t, .. } if t.0 == id))
        .cloned()
        .expect("terminal row")
}

fn ws_row(rows: &[Row], id: u64) -> Row {
    rows.iter()
        .find(|r| matches!(r, Row::Workspace { id: w, .. } if w.0 == id))
        .cloned()
        .expect("workspace row")
}

#[test]
fn move_to_new_window_replaces_move_to_new_workspace_where_they_would_match() {
    use RowAction::{MoveToNewWindow, MoveToNewWorkspace};
    let v = sample();
    let r = all_rows(&v, &[], Some(1));
    let offered = |id, mode| {
        let a = row_actions(&row_of(&r, id), &v, &[], mode);
        (
            a.contains(&MoveToNewWindow),
            a.contains(&MoveToNewWorkspace),
        )
    };
    // A terminal sharing its workspace: in window mode a new workspace opens
    // a window anyway, so only Move to New Window; the switcher keeps both
    // (one stays detached); single window mode opens no window.
    assert_eq!(offered(1, WindowMode::Window), (true, false));
    assert_eq!(offered(1, WindowMode::Switcher), (true, true));
    assert_eq!(offered(1, WindowMode::Single), (false, true));
    // A workspace's only terminal can move nowhere.
    for mode in [WindowMode::Window, WindowMode::Switcher, WindowMode::Single] {
        assert_eq!(offered(4, mode), (false, false), "{mode:?}");
    }
}

#[test]
fn move_to_new_window_is_offered_for_a_pane_of_a_single_tab_split() {
    // The layout where pulling a pane out matters most: one tab, two panes.
    let v = view(vec![ws(
        1,
        "main",
        Some(1),
        None,
        vec![tab(
            10,
            "split",
            vec![
                term(1, "left", StatusView::Idle),
                term(2, "right", StatusView::Idle),
            ],
        )],
    )]);
    let r = all_rows(&v, &[], Some(1));
    let row = row_of(&r, 2);
    assert!(row_actions(&row, &v, &[], WindowMode::Window).contains(&RowAction::MoveToNewWindow));
    assert_eq!(
        outcome(
            RowAction::MoveToNewWindow,
            &row,
            &v,
            true,
            WindowMode::Window
        ),
        vec![Outcome::Send(ClientMsg::MoveTerminalToNewWindow {
            term: TerminalId::from(2)
        })]
    );
}

#[test]
fn row_actions_by_row_kind() {
    use RowAction::*;
    let v = sample();
    let r = all_rows(&v, &[session(9, "x", None, Some("ls"))], Some(1));
    // A needs-you terminal with a split-free tab among two tabs, four other workspaces' worth of targets.
    assert_eq!(
        row_actions(&row_of(&r, 1), &v, &[], WindowMode::Window),
        vec![
            Open,
            MoveToNewWindow,
            MoveToWorkspace(WorkspaceId::from(2)),
            MoveToWorkspace(WorkspaceId::from(3)),
            MoveToWorkspace(WorkspaceId::from(4)),
            Rename,
            Mute,
            Watch,
            End
        ]
    );
    // A Done terminal alone in its workspace: no new window, no move; Mark Seen.
    assert_eq!(
        row_actions(&row_of(&r, 4), &v, &[], WindowMode::Window),
        vec![Open, Rename, MarkSeen, Mute, Watch, End]
    );
    // Muted shows Unmute.
    assert!(row_actions(&row_of(&r, 3), &v, &[], WindowMode::Window).contains(&Unmute));
    assert_eq!(
        row_actions(&ws_row(&r, 3), &v, &[], WindowMode::Window),
        vec![OpenWorkspace, EndWorkspace]
    );
    assert_eq!(
        row_actions(&ws_row(&r, 1), &v, &[], WindowMode::Window),
        vec![EndWorkspace]
    );
    let closed = r.iter().find(|x| matches!(x, Row::Closed { .. })).unwrap();
    assert_eq!(
        row_actions(closed, &v, &[], WindowMode::Window),
        vec![Restore]
    );
    let header = r
        .iter()
        .find(|x| matches!(x, Row::ClosedHeader { .. }))
        .unwrap();
    assert_eq!(row_actions(header, &v, &[], WindowMode::Window).len(), 0);
}

#[test]
fn scratch_terminal_offers_no_tab_actions() {
    let mut w = ws(
        1,
        "main",
        Some(1),
        None,
        vec![tab(10, "zsh", vec![term(1, "zsh", StatusView::Idle)])],
    );
    w.scratch_terminal = Some(term(2, "", StatusView::Idle));
    let v = view(vec![w]);
    let r = all_rows(&v, &[], Some(1));
    assert_eq!(
        row_actions(&row_of(&r, 2), &v, &[], WindowMode::Window),
        vec![RowAction::Open, RowAction::Mute, RowAction::Watch]
    );
    assert_eq!(
        outcome(RowAction::End, &row_of(&r, 2), &v, true, WindowMode::Window),
        vec![]
    );
}

fn reveal(t: u64) -> ClientMsg {
    ClientMsg::Reveal {
        term: TerminalId::from(t),
        activation_token: None,
    }
}

#[test]
fn open_here_reveals_and_closes() {
    let v = sample();
    let r = all_rows(&v, &[], Some(1));
    assert_eq!(
        outcome(
            RowAction::Open,
            &row_of(&r, 1),
            &v,
            true,
            WindowMode::Window
        ),
        vec![Outcome::Send(reveal(1)), Outcome::CloseOverlay]
    );
}

#[test]
fn open_elsewhere_needs_a_token() {
    let v = sample();
    let r = all_rows(&v, &[], Some(1));
    assert_eq!(
        outcome(
            RowAction::Open,
            &row_of(&r, 4),
            &v,
            true,
            WindowMode::Window
        ),
        vec![Outcome::RevealWithToken(TerminalId::from(4))]
    );
}

#[test]
fn open_elsewhere_from_an_empty_window_closes_it() {
    let v = sample();
    let r = all_rows(&v, &[], None);
    assert_eq!(
        outcome(
            RowAction::Open,
            &row_of(&r, 4),
            &v,
            false,
            WindowMode::Window
        ),
        vec![
            Outcome::RevealWithToken(TerminalId::from(4)),
            Outcome::CloseWindow
        ]
    );
}

#[test]
fn open_detached_from_an_empty_window_attaches_here() {
    let v = sample();
    let r = all_rows(&v, &[], None);
    assert_eq!(
        outcome(
            RowAction::Open,
            &row_of(&r, 5),
            &v,
            false,
            WindowMode::Window
        ),
        vec![
            Outcome::AttachHere(AttachTo::Workspace(WorkspaceId::from(3))),
            Outcome::Send(reveal(5)),
            Outcome::CloseOverlay
        ]
    );
    // From a window in window mode the server answers with OpenWindow.
    let r = all_rows(&v, &[], Some(1));
    assert_eq!(
        outcome(
            RowAction::Open,
            &row_of(&r, 5),
            &v,
            true,
            WindowMode::Window
        ),
        vec![Outcome::Send(reveal(5))]
    );
    // Opening the workspace row itself.
    assert_eq!(
        outcome(
            RowAction::OpenWorkspace,
            &ws_row(&r, 3),
            &v,
            true,
            WindowMode::Window
        ),
        vec![Outcome::Launch(WindowTarget::Workspace(WorkspaceId::from(
            3
        )))]
    );
    let r = all_rows(&v, &[], None);
    assert_eq!(
        outcome(
            RowAction::OpenWorkspace,
            &ws_row(&r, 3),
            &v,
            false,
            WindowMode::Window
        ),
        vec![
            Outcome::AttachHere(AttachTo::Workspace(WorkspaceId::from(3))),
            Outcome::CloseOverlay
        ]
    );
}

/// A window that switches between workspaces shows a detached terminal's
/// workspace in place (the server's `deliver`), so the Overview closes
/// with the one double click, as for a terminal of its own workspace.
#[test]
fn open_detached_in_a_switching_window_closes_the_overlay() {
    let v = sample();
    let r = all_rows(&v, &[], Some(1));
    for mode in [WindowMode::Switcher, WindowMode::Single] {
        assert_eq!(
            outcome(RowAction::Open, &row_of(&r, 5), &v, true, mode),
            vec![Outcome::Send(reveal(5)), Outcome::CloseOverlay],
            "{mode:?}"
        );
    }
}

#[test]
fn open_a_workspace_shown_elsewhere_raises_its_window() {
    let v = sample();
    let r = all_rows(&v, &[], Some(2));
    // Raised as it is: no terminal is revealed, so its window's tab and
    // focused pane stay (#177).
    assert_eq!(
        outcome(
            RowAction::Open,
            &ws_row(&r, 1),
            &v,
            true,
            WindowMode::Window
        ),
        vec![Outcome::RaiseWithToken(WorkspaceId::from(1))]
    );
    // From a window with no workspace, which then closes.
    assert_eq!(
        outcome(
            RowAction::Open,
            &ws_row(&r, 1),
            &v,
            false,
            WindowMode::Window
        ),
        vec![
            Outcome::RaiseWithToken(WorkspaceId::from(1)),
            Outcome::CloseWindow
        ]
    );
    // Its own workspace just closes the overlay.
    assert_eq!(
        outcome(
            RowAction::Open,
            &ws_row(&r, 2),
            &v,
            true,
            WindowMode::Window
        ),
        vec![Outcome::CloseOverlay]
    );
}

#[test]
fn move_to_new_window_moves_only_the_terminal() {
    let v = sample();
    // Alone in its workspace there is nothing to move: it opens (Shift+Enter).
    let r = all_rows(&v, &[], Some(2));
    let only = row_of(&r, 4);
    assert_eq!(
        outcome(
            RowAction::MoveToNewWindow,
            &only,
            &v,
            true,
            WindowMode::Window
        ),
        outcome(RowAction::Open, &only, &v, true, WindowMode::Window)
    );
    // One of two tabs: the terminal moves (its tab with it, alone there).
    let r = all_rows(&v, &[], Some(1));
    assert_eq!(
        outcome(
            RowAction::MoveToNewWindow,
            &row_of(&r, 2),
            &v,
            true,
            WindowMode::Window
        ),
        vec![Outcome::Send(ClientMsg::MoveTerminalToNewWindow {
            term: TerminalId::from(2)
        })]
    );
}

#[test]
fn end_busy_asks_first() {
    let v = sample();
    let r = all_rows(&v, &[], Some(1));
    let close = |t: u64| ClientMsg::CloseTerminal {
        term: TerminalId::from(t),
    };
    assert_eq!(
        outcome(RowAction::End, &row_of(&r, 1), &v, true, WindowMode::Window),
        vec![Outcome::Send(close(1))]
    );
    assert_eq!(
        outcome(RowAction::End, &row_of(&r, 2), &v, true, WindowMode::Window),
        vec![Outcome::Confirm {
            text: "\"cargo watch\" is still running. End it?".to_owned(),
            then: close(2)
        }]
    );
}

#[test]
fn mute_toggles_attention() {
    let v = sample();
    let r = all_rows(&v, &[], Some(1));
    let set = |t: u64, a| {
        vec![Outcome::Send(ClientMsg::SetAttention {
            term: TerminalId::from(t),
            attention: a,
        })]
    };
    assert_eq!(
        outcome(
            RowAction::Mute,
            &row_of(&r, 1),
            &v,
            true,
            WindowMode::Window
        ),
        set(1, AttentionView::Muted)
    );
    assert_eq!(
        outcome(
            RowAction::Unmute,
            &row_of(&r, 3),
            &v,
            true,
            WindowMode::Window
        ),
        set(3, AttentionView::Normal)
    );
    assert_eq!(
        outcome(
            RowAction::Watch,
            &row_of(&r, 1),
            &v,
            true,
            WindowMode::Window
        ),
        set(1, AttentionView::Watched)
    );
    assert_eq!(
        outcome(
            RowAction::Unwatch,
            &row_of(&r, 1),
            &v,
            true,
            WindowMode::Window
        ),
        set(1, AttentionView::Normal)
    );
}

#[test]
fn move_sends_the_terminal_move_to_the_workspace() {
    let v = sample();
    let r = all_rows(&v, &[], Some(1));
    assert_eq!(
        outcome(
            RowAction::MoveToWorkspace(WorkspaceId::from(2)),
            &row_of(&r, 2),
            &v,
            true,
            WindowMode::Window
        ),
        vec![Outcome::Send(ClientMsg::MoveTerminalToWorkspace {
            term: TerminalId::from(2),
            to: WorkspaceTarget::Existing(WorkspaceId::from(2))
        })]
    );
}

#[test]
fn rename_and_mark_seen() {
    let v = sample();
    let r = all_rows(&v, &[], Some(1));
    assert_eq!(
        outcome(
            RowAction::Rename,
            &row_of(&r, 2),
            &v,
            true,
            WindowMode::Window
        ),
        vec![Outcome::RenameDialog(TabId::from(11))]
    );
    assert_eq!(
        outcome(
            RowAction::MarkSeen,
            &row_of(&r, 4),
            &v,
            true,
            WindowMode::Window
        ),
        vec![Outcome::Send(ClientMsg::MarkSeen {
            term: TerminalId::from(4)
        })]
    );
}

#[test]
fn restore_with_command_asks() {
    let v = sample();
    let closed = [
        session(8, "npm start", None, Some("npm start")),
        session(9, "htop", None, None),
        session(7, "idle", None, Some("")),
    ];
    let r = all_rows(&v, &closed, Some(1));
    let closed_rows: Vec<&Row> = r
        .iter()
        .filter(|x| matches!(x, Row::Closed { .. }))
        .collect();
    assert_eq!(
        outcome(
            RowAction::Restore,
            closed_rows[0],
            &v,
            true,
            WindowMode::Window
        ),
        vec![Outcome::RerunDialog(SessionId::from(8))]
    );
    let plain = |s: u64| {
        vec![Outcome::Send(ClientMsg::ReopenClosed {
            session: SessionId::from(s),
            rerun: false,
            launch: None,
        })]
    };
    assert_eq!(
        outcome(
            RowAction::Restore,
            closed_rows[1],
            &v,
            true,
            WindowMode::Window
        ),
        plain(9)
    );
    // An empty command is no command; and a window without a workspace sends the same message.
    assert_eq!(
        outcome(
            RowAction::Restore,
            closed_rows[2],
            &v,
            false,
            WindowMode::Window
        ),
        plain(7)
    );
}

#[test]
fn quit_all_text_lists_every_terminal_by_workspace() {
    let mut v = sample();
    v.workspaces[1].scratch_terminal = Some(term(6, "ignored", StatusView::Idle));
    v.workspaces.push(ws(9, "empty", None, Some(1), vec![]));
    insta::assert_snapshot!(quit_all_text(&v));
    assert!(quit_all_text(&OverviewView::default()).contains("There are no terminals."));
}

/// The ids of the terminal rows, in order.
fn ids(rows: &[Row]) -> Vec<u64> {
    rows.iter()
        .filter_map(|r| match r {
            Row::Terminal { id, .. } => Some(id.0),
            _ => None,
        })
        .collect()
}

fn unfolded() -> Collapsed {
    let mut c = Collapsed::default();
    c.toggle_quiet();
    c
}

fn by_status(
    v: &OverviewView,
    closed: &[SessionView],
    opts: &ListOptions,
    c: &Collapsed,
    keep: Option<Keep>,
) -> Vec<Row> {
    rows(v, closed, opts, c, Some(WindowId::from(1)), keep)
}

#[test]
fn snapshot_status_view() {
    let closed = [session(9, "htop", Some("/tmp"), None)];
    let r = by_status(
        &sample(),
        &closed,
        &status_list(""),
        &Collapsed::default(),
        None,
    );
    insta::assert_snapshot!(render_status(&r));
}

#[test]
fn status_view_order_is_workspace_then_tab_never_title() {
    let v = view(vec![
        ws(
            1,
            "here",
            Some(1),
            None,
            vec![tab(10, "a", vec![term(1, "zeta", StatusView::Done)])],
        ),
        ws(
            2,
            "away",
            None,
            Some(5),
            vec![tab(11, "b", vec![term(2, "alpha", StatusView::Done)])],
        ),
    ]);
    let r = by_status(&v, &[], &status_list(""), &Collapsed::default(), None);
    assert_eq!(ids(&r), vec![1, 2]);
}

#[test]
fn status_view_quiet_opens_when_unfolded_or_searching() {
    let v = sample();
    let folded = by_status(&v, &[], &status_list(""), &Collapsed::default(), None);
    assert_eq!(ids(&folded), vec![1, 4, 2]);
    let open = by_status(&v, &[], &status_list(""), &unfolded(), None);
    assert_eq!(ids(&open), vec![1, 4, 2, 3, 5]);
    assert!(open.contains(&Row::QuietHeader {
        count: 2,
        collapsed: false
    }));
    let found = by_status(&v, &[], &status_list("ssh"), &Collapsed::default(), None);
    assert_eq!(ids(&found), vec![5]);
    assert!(found.contains(&Row::QuietHeader {
        count: 1,
        collapsed: false
    }));
}

#[test]
fn status_view_lists_the_scratch_terminal_under_its_status() {
    // The badge counts a scratch terminal that needs you, so the default
    // view must list it: titled "scratch", with no tab, after its
    // workspace's tabs.
    let mut v = sample();
    v.workspaces[0].scratch_terminal = Some(term(6, "ignored", StatusView::NeedsYou));
    v.workspaces[1].scratch_terminal = Some(term(7, "", StatusView::Idle));
    let r = by_status(&v, &[], &status_list(""), &unfolded(), None);
    let scratch = r
        .iter()
        .find(|row| matches!(row, Row::Terminal { id, .. } if id.0 == 6))
        .expect("the scratch terminal is listed");
    assert!(matches!(
        scratch,
        Row::Terminal { tab: None, title, status: StatusView::NeedsYou, .. } if title == "scratch"
    ));
    let needs_you = r
        .iter()
        .position(|row| {
            matches!(
                row,
                Row::StatusHeader {
                    status: StatusView::NeedsYou,
                    ..
                }
            )
        })
        .expect("a Needs you heading");
    assert!(r.contains(&Row::StatusHeader {
        status: StatusView::NeedsYou,
        count: 2
    }));
    assert!(r[needs_you..].iter().take(3).any(|row| row == scratch));
    // The idle one under Quiet; a search finds it by its title.
    assert!(ids(&r).contains(&7));
    let found = by_status(
        &v,
        &[],
        &status_list("scratch"),
        &Collapsed::default(),
        None,
    );
    assert_eq!(ids(&found), vec![6, 7]);
}

#[test]
fn status_view_keep_holds_the_row_under_its_old_heading() {
    let mut v = sample();
    v.workspaces[1].tabs[0].terminals[0].view.status = StatusView::Idle;
    let keep = Keep {
        term: TerminalId::from(4),
        status: StatusView::Done,
    };
    let r = by_status(&v, &[], &status_list(""), &Collapsed::default(), Some(keep));
    insta::assert_snapshot!(render_status(&r));
    assert!(r.contains(&Row::StatusHeader {
        status: StatusView::Done,
        count: 1
    }));
}

fn searchable() -> OverviewView {
    let mut v = sample();
    v.workspaces[0].tabs[1].terminals[0] =
        at(term(2, "cargo watch", StatusView::Working), "/srv/app");
    v.workspaces[1].tabs[0].terminals[0] =
        in_repo(term(4, "vim notes", StatusView::Done), None, "feature/x");
    v
}

#[test]
fn search_matches_title_workspace_folder_and_branch() {
    let v = searchable();
    for (q, want) in [("CLAUDE", 1), ("docs", 4), ("/srv", 2), ("feature/x", 4)] {
        let s = by_status(&v, &[], &status_list(q), &Collapsed::default(), None);
        assert_eq!(ids(&s), vec![want], "status view, query {q}");
        let w = rows(
            &v,
            &[],
            &ListOptions {
                group: GroupBy::Workspace,
                query: q.to_owned(),
                ..Default::default()
            },
            &Collapsed::default(),
            Some(WindowId::from(1)),
            None,
        );
        assert_eq!(ids(&w), vec![want], "workspace view, query {q}");
    }
}

#[test]
fn search_with_no_match_is_empty_not_a_panic() {
    let mut v = sample();
    v.desktop = services(true, false, true);
    for group in [GroupBy::Status, GroupBy::Workspace] {
        let opts = ListOptions {
            group,
            query: "nothing like this".to_owned(),
            ..Default::default()
        };
        let r = rows(
            &v,
            &[session(9, "htop", None, None)],
            &opts,
            &Collapsed::default(),
            Some(WindowId::from(1)),
            None,
        );
        assert_eq!(r.len(), 1, "{group:?}: only the notice");
        assert!(matches!(r[0], Row::Notice { .. }));
    }
}

#[test]
fn search_opens_folded_workspaces_and_recently_closed() {
    let mut c = Collapsed::default();
    c.toggle_workspace(WorkspaceId::from(1));
    c.toggle_closed();
    let closed = [session(9, "htop", Some("/tmp"), None)];
    let opts = |q: &str| ListOptions {
        group: GroupBy::Workspace,
        query: q.to_owned(),
        ..Default::default()
    };
    let run = |q: &str| {
        rows(
            &sample(),
            &closed,
            &opts(q),
            &c,
            Some(WindowId::from(1)),
            None,
        )
    };
    assert_eq!(ids(&run("plan")), vec![1]);
    let r = run("htop");
    assert!(r.iter().any(|x| matches!(x, Row::Closed { .. })));
    assert_eq!(ids(&r), Vec::<u64>::new());
}

#[test]
fn keep_never_overrides_the_query() {
    let keep = Keep {
        term: TerminalId::from(1),
        status: StatusView::NeedsYou,
    };
    for group in [GroupBy::Status, GroupBy::Workspace] {
        let opts = ListOptions {
            group,
            query: "vim".to_owned(),
            ..Default::default()
        };
        let r = rows(
            &sample(),
            &[],
            &opts,
            &Collapsed::default(),
            Some(WindowId::from(1)),
            Some(keep),
        );
        assert_eq!(ids(&r), vec![4], "{group:?}");
    }
}

#[test]
fn workspace_rows_offer_end_workspace() {
    let v = sample();
    let r = all_rows(&v, &[], Some(1));
    // Detached (3), shown in another window (2), and here (1).
    for n in [3, 2, 1] {
        let row = ws_row(&r, n);
        assert!(
            row_actions(&row, &v, &[], WindowMode::Window).contains(&RowAction::EndWorkspace),
            "workspace {n}"
        );
        let out = outcome(RowAction::EndWorkspace, &row, &v, true, WindowMode::Window);
        let [Outcome::Confirm { text, then }] = out.as_slice() else {
            panic!("workspace {n}: {out:?}");
        };
        assert_eq!(
            *then,
            ClientMsg::EndWorkspace {
                workspace: WorkspaceId::from(n)
            }
        );
        assert!(text.contains('"') && text.contains("End"), "{text}");
    }
    assert_eq!(
        super::list::action_label(RowAction::EndWorkspace, &v),
        "End Workspace"
    );
    // A terminal row does not offer it.
    assert!(
        !row_actions(&row_of(&r, 1), &v, &[], WindowMode::Window)
            .contains(&RowAction::EndWorkspace)
    );
}

/// A view with `jetty` terminals 1 (in workspace 1, two terminals), 2 and
/// 3 (alone in workspace 2) and a terminal without a context.
fn repo_view() -> OverviewView {
    view(vec![
        ws(
            1,
            "main",
            Some(1),
            None,
            vec![tab(
                10,
                "a",
                vec![
                    in_repo(term(1, "one", StatusView::Idle), None, "main"),
                    term(2, "two", StatusView::Idle),
                ],
            )],
        ),
        ws(
            2,
            "jetty",
            Some(2),
            None,
            vec![tab(
                11,
                "b",
                vec![in_repo(term(3, "three", StatusView::Idle), None, "main")],
            )],
        ),
    ])
}

fn home(id: u64, repo: Option<&str>) -> WorkspaceSummary {
    let mut w = WorkspaceSummary::default();
    w.id = WorkspaceId::from(id);
    w.repo = repo.map(str::to_owned);
    w
}

#[test]
fn terminal_rows_offer_new_and_repo_workspace() {
    let v = repo_view();
    let r = all_rows(&v, &[], Some(1));
    let t1 = TerminalId::from(1);
    let homes = [home(1, None), home(2, Some("/src/jetty/.git"))];
    // Switcher mode, which offers Move to New Workspace beside Move to New Window.
    assert_eq!(
        row_actions(&row_of(&r, 1), &v, &homes, WindowMode::Switcher),
        vec![
            RowAction::Open,
            RowAction::MoveToNewWindow,
            RowAction::MoveToWorkspace(WorkspaceId::from(2)),
            RowAction::MoveToNewWorkspace,
            RowAction::MoveToRepoWorkspace(t1),
            RowAction::Rename,
            RowAction::Mute,
            RowAction::Watch,
            RowAction::End,
        ]
    );
    // No context: no repo workspace, but a new one.
    let a = row_actions(&row_of(&r, 2), &v, &homes, WindowMode::Switcher);
    assert!(a.contains(&RowAction::MoveToNewWorkspace), "{a:?}");
    assert!(
        !a.iter()
            .any(|x| matches!(x, RowAction::MoveToRepoWorkspace(_)))
    );
    // The only terminal of its workspace: neither.
    let a = row_actions(&row_of(&r, 3), &v, &homes, WindowMode::Switcher);
    assert!(!a.contains(&RowAction::MoveToNewWorkspace), "{a:?}");
    assert!(
        !a.iter()
            .any(|x| matches!(x, RowAction::MoveToRepoWorkspace(_)))
    );
}

#[test]
fn repo_workspace_is_not_offered_where_the_terminal_already_is() {
    let v = repo_view();
    let r = all_rows(&v, &[], Some(1));
    let in_it = [home(1, Some("/src/jetty/.git")), home(2, None)];
    let a = row_actions(&row_of(&r, 1), &v, &in_it, WindowMode::Switcher);
    assert!(
        !a.iter()
            .any(|x| matches!(x, RowAction::MoveToRepoWorkspace(_))),
        "{a:?}"
    );
    assert!(a.contains(&RowAction::MoveToNewWorkspace));
    // The repo has no workspace yet: the server makes one.
    let none = [home(1, None), home(2, None)];
    assert!(
        row_actions(&row_of(&r, 1), &v, &none, WindowMode::Switcher)
            .contains(&RowAction::MoveToRepoWorkspace(TerminalId::from(1)))
    );
}

#[test]
fn new_and_repo_workspace_send_their_moves() {
    let v = repo_view();
    let r = all_rows(&v, &[], Some(1));
    let t1 = TerminalId::from(1);
    assert_eq!(
        outcome(
            RowAction::MoveToNewWorkspace,
            &row_of(&r, 1),
            &v,
            true,
            WindowMode::Window
        ),
        vec![Outcome::Send(ClientMsg::MoveTerminalToWorkspace {
            term: t1,
            to: WorkspaceTarget::New
        })]
    );
    assert_eq!(
        outcome(
            RowAction::MoveToRepoWorkspace(t1),
            &row_of(&r, 1),
            &v,
            true,
            WindowMode::Window
        ),
        vec![Outcome::Send(ClientMsg::MoveTerminalToWorkspace {
            term: t1,
            to: WorkspaceTarget::Repo
        })]
    );
}

#[test]
fn new_and_repo_workspace_labels() {
    let v = repo_view();
    assert_eq!(
        super::list::action_label(RowAction::MoveToNewWorkspace, &v),
        "Move to New Workspace"
    );
    assert_eq!(
        super::list::action_label(RowAction::MoveToRepoWorkspace(TerminalId::from(1)), &v),
        "Move to jetty workspace"
    );
}
