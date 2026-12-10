//! Conversions from the domain model to wire views.

use jetty_core::{
    ActivityEntry, AgentInfo, Branch, Cwd, DEFAULT_TITLE, EntryState, Model, NotifySource,
    Occasion, SessionRecord, Status, Tab, TerminalContext, TerminalId, TerminalNotification,
    Urgency, Workspace,
};
use jetty_protocol::{
    ActivityEntryView, AgentView, BranchView, ContextView, EntryStateView, LayoutView, MAX_ARG,
    MAX_STATUS_MSG, MAX_TITLE, NotificationView, NotifySourceView, OccasionView, ScratchView,
    SessionView, StatusView, TabView, TerminalView, UrgencyView, WorkspaceView,
};

use crate::router::StatusBoard;

/// The OS-reported working folder of a running terminal
/// (`TerminalIo::cwd`), for terminals whose shell reports none.
pub(crate) type CwdOf<'a> = &'a dyn Fn(TerminalId) -> Option<String>;

/// What a workspace view reads besides the model. Later fields go here, not
/// into new parameters.
pub(crate) struct ViewInputs<'a> {
    /// Folders the OS reports.
    pub(crate) cwd_of: CwdOf<'a>,
    /// Terminal statuses (and their status records' titles).
    pub(crate) status: &'a StatusBoard,
}

/// The full view of a workspace, as sent on attach and on every change.
pub(crate) fn workspace_view(
    wk: &Workspace,
    model: &Model,
    inputs: &ViewInputs<'_>,
) -> WorkspaceView {
    let mut v = WorkspaceView::default();
    v.id = wk.id.into();
    v.name.clone_from(&wk.name);
    v.tabs = wk
        .tabs
        .iter()
        .map(|tab| tab_view(tab, model, inputs))
        .collect();
    v.active_tab = u32::try_from(wk.active_tab).unwrap_or(u32::MAX);
    v.scratch = wk.scratch.as_ref().map(|s| {
        let mut sv = ScratchView::default();
        sv.term = s.terminal.into();
        sv.shown = s.shown;
        sv
    });
    v.terminals = terminal_views(wk, model, inputs.status);
    v.repo = wk.repo.as_ref().and_then(|r| wire_path(r.as_str()));
    v
}

/// `s` cut to the wire's longest display name, [`MAX_TITLE`] characters
/// (git accepts longer branch names, and folder names can be longer).
pub(crate) fn wire_name(s: &str) -> String {
    s.char_indices()
        .nth(MAX_TITLE)
        .map_or(s, |(i, _)| &s[..i])
        .to_owned()
}

/// A repo id or worktree path for the wire; `None` when it is longer than
/// the wire carries ([`MAX_ARG`] bytes): a cut path would name another
/// folder.
pub(crate) fn wire_path(s: &str) -> Option<String> {
    (s.len() <= MAX_ARG).then(|| s.to_owned())
}

/// A terminal's context as clients see it: its git context, or `None`
/// outside a repository. Names are cut to the wire's caps
/// ([`wire_name`]); a repo id or worktree path longer than the wire
/// carries gives no context at all ([`wire_path`]).
pub(crate) fn context_view(ctx: &TerminalContext) -> Option<ContextView> {
    let git = ctx.git.as_ref()?;
    let mut v = ContextView::default();
    v.repo = wire_path(git.repo.as_str())?;
    v.worktree = match &git.worktree {
        Some(w) => Some(wire_path(w)?),
        None => None,
    };
    v.repo_name = wire_name(&git.repo_name);
    v.branch = match &git.branch {
        Branch::Named(b) => BranchView::Named(wire_name(b)),
        Branch::Detached(id) => BranchView::Detached(wire_name(id)),
        Branch::Unknown => BranchView::Unknown,
    };
    Some(v)
}

fn tab_view(tab: &Tab, model: &Model, inputs: &ViewInputs<'_>) -> TabView {
    let mut v = TabView::default();
    v.id = tab.id.into();
    v.title = tab_title(tab, model, inputs);
    v.layout = LayoutView::from(&tab.layout);
    v.focused = tab.focused.into();
    v.status = status_view(inputs.status.tab_status(tab));
    v
}

/// Every terminal of `wk` (the scratch terminal last) with its context, if
/// one is known, its status and its detected agent.
fn terminal_views(wk: &Workspace, model: &Model, status: &StatusBoard) -> Vec<TerminalView> {
    wk.terminals()
        .into_iter()
        .map(|t| terminal_view(t, model, status))
        .collect()
}

/// One terminal's view: its status, detected agent, context (if one is
/// known) and profile. The workspace view and the Overview both send it.
pub(crate) fn terminal_view(t: TerminalId, model: &Model, status: &StatusBoard) -> TerminalView {
    let mut v = status_terminal_view(t, model, status);
    let info = model.terminal(t);
    v.context = info.and_then(|i| i.context.as_ref()).and_then(context_view);
    // A name the wire cannot carry (from an old session file) is left out: it
    // would name no profile anyway.
    v.profile = info
        .and_then(|i| i.profile.clone())
        .filter(|p| p.chars().count() <= MAX_TITLE && !p.contains('\0'));
    v
}

/// One terminal's status part of its view (its status and detected agent):
/// no context.
fn status_terminal_view(t: TerminalId, model: &Model, status: &StatusBoard) -> TerminalView {
    let mut v = TerminalView::default();
    v.id = t.into();
    v.status = status_view(status.status(t));
    v.status_msg = status.message(t).map(|m| {
        let end = m.floor_char_boundary(MAX_STATUS_MSG);
        m[..end].to_owned()
    });
    v.agent = model
        .terminal(t)
        .and_then(|i| i.detected.as_ref())
        .map(agent_view);
    v.held_command = model.terminal(t).and_then(|i| i.held.clone());
    v
}

/// A detected agent on the wire.
fn agent_view(a: &AgentInfo) -> AgentView {
    let mut v = AgentView::default();
    a.adapter.as_str().clone_into(&mut v.adapter);
    v.name.clone_from(&a.name);
    v.title.clone_from(&a.title);
    v.session_id = a.session.as_ref().map(|s| s.as_str().to_owned());
    v
}

/// An activity entry on the wire (its output goes separately, on request).
pub(crate) fn activity_entry_view(e: &ActivityEntry) -> ActivityEntryView {
    let mut v = ActivityEntryView::default();
    v.id = e.id.get();
    v.command.clone_from(&e.command);
    v.state = match e.state {
        EntryState::Running => EntryStateView::Running,
        EntryState::Passed => EntryStateView::Passed,
        EntryState::Failed { exit } => EntryStateView::Failed { exit },
        EntryState::Interrupted => EntryStateView::Interrupted,
    };
    v.started_unix_ms = e.started_unix_ms;
    v.duration_ms = e.duration_ms;
    v.output_bytes = u32::try_from(e.output.len()).unwrap_or(u32::MAX);
    v.output_truncated = e.output_truncated;
    v
}

/// The statuses a workspace view shows: each tab's, then each terminal's
/// (its view with its detected agent, without the context, which is not a
/// status). Compared with what a client was last sent, so a status change
/// that shows nothing new sends no view.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct StatusParts {
    tabs: Vec<StatusView>,
    terminals: Vec<TerminalView>,
}

impl StatusParts {
    /// The statuses `view` shows.
    pub(crate) fn of(view: &WorkspaceView) -> Self {
        Self {
            tabs: view.tabs.iter().map(|t| t.status).collect(),
            terminals: view
                .terminals
                .iter()
                .map(|t| {
                    let mut t = t.clone();
                    t.context = None;
                    t
                })
                .collect(),
        }
    }
}

/// The statuses [`workspace_view`] would show for `wk` now.
pub(crate) fn status_parts(wk: &Workspace, model: &Model, status: &StatusBoard) -> StatusParts {
    StatusParts {
        tabs: wk
            .tabs
            .iter()
            .map(|tab| status_view(status.tab_status(tab)))
            .collect(),
        terminals: wk
            .terminals()
            .into_iter()
            .map(|t| status_terminal_view(t, model, status))
            .collect(),
    }
}

/// A status on the wire.
pub(crate) fn status_view(s: Status) -> StatusView {
    match s {
        Status::Idle => StatusView::Idle,
        Status::NewOutput => StatusView::NewOutput,
        Status::Working => StatusView::Working,
        Status::GoneQuiet => StatusView::GoneQuiet,
        Status::Done => StatusView::Done,
        Status::Failed => StatusView::Failed,
        Status::NeedsYou => StatusView::NeedsYou,
    }
}

/// Terminal `t`'s notification on the wire.
pub(crate) fn notification_view(t: TerminalId, n: &TerminalNotification) -> NotificationView {
    let mut v = NotificationView::default();
    v.term = t.into();
    v.source = match n.source {
        NotifySource::Osc9 => NotifySourceView::Osc9,
        NotifySource::Osc99 => NotifySourceView::Osc99,
        NotifySource::Osc777 => NotifySourceView::Osc777,
    };
    v.title.clone_from(&n.title);
    v.body.clone_from(&n.body);
    v.urgency = n.urgency.map(|u| match u {
        Urgency::Low => UrgencyView::Low,
        Urgency::Normal => UrgencyView::Normal,
        Urgency::Critical => UrgencyView::Critical,
    });
    v.occasion = n.occasion.map(|o| match o {
        Occasion::Always => OccasionView::Always,
        Occasion::Unfocused => OccasionView::Unfocused,
        Occasion::Invisible => OccasionView::Invisible,
    });
    v
}

/// A tab's title, first of: its custom title, else its focused
/// terminal's [`terminal_title`].
pub(crate) fn tab_title(tab: &Tab, model: &Model, inputs: &ViewInputs<'_>) -> String {
    if let Some(t) = &tab.custom_title {
        return t.clone();
    }
    terminal_title(tab.focused, model, inputs)
}

/// A terminal's title, first of: its detected agent's session name
/// (the adapter's title, never its display name, which is for the UI); the
/// title of its root status record (OSC 7501); its title from the program
/// (OSC 0/2); the last part of its folder ([`terminal_cwd`]); `terminal`.
pub(crate) fn terminal_title(t: TerminalId, model: &Model, inputs: &ViewInputs<'_>) -> String {
    let info = model.terminal(t);
    if let Some(title) = info
        .and_then(|i| i.detected.as_ref())
        .and_then(|a| a.title.as_deref())
        .filter(|t| !t.is_empty())
    {
        return title.to_owned();
    }
    if let Some(title) = inputs.status.title(t).filter(|t| !t.is_empty()) {
        return title.to_owned();
    }
    if let Some(title) = info
        .map(|i| i.title.as_str())
        .filter(|t| !t.is_empty() && *t != DEFAULT_TITLE)
    {
        return title.to_owned();
    }
    terminal_cwd(t, model, inputs.cwd_of)
        .as_deref()
        .and_then(folder_name)
        .unwrap_or_else(|| DEFAULT_TITLE.to_owned())
}

/// A terminal's folder: as its shell reported it (OSC 7), else as the OS
/// reports it now, else as last observed.
pub(crate) fn terminal_cwd(t: TerminalId, model: &Model, cwd_of: CwdOf<'_>) -> Option<String> {
    match model.terminal(t).map(|i| &i.cwd) {
        Some(Cwd::Reported(p)) => Some(p.clone()),
        Some(Cwd::Observed(p)) => cwd_of(t).or_else(|| Some(p.clone())),
        _ => cwd_of(t),
    }
}

/// The last part of a folder path (`/` for the root); `None` if empty.
fn folder_name(path: &str) -> Option<String> {
    let trimmed = path.trim_end_matches('/');
    if trimmed.is_empty() {
        return path.starts_with('/').then(|| "/".to_owned());
    }
    trimmed.rsplit('/').next().map(str::to_owned)
}

/// The Recently closed list, newest first.
pub(crate) fn session_views(records: &[SessionRecord]) -> Vec<SessionView> {
    records
        .iter()
        .map(|r| {
            let mut v = SessionView::default();
            v.id = r.id.into();
            v.title.clone_from(&r.title);
            v.cwd.clone_from(&r.cwd);
            v.last_command.clone_from(&r.last_command);
            v.profile.clone_from(&r.profile);
            v
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use jetty_core::{SessionId, SplitDir, TerminalId, UnixSeconds, WindowId};
    use jetty_protocol::LayoutNode;

    #[test]
    fn view_uses_custom_then_terminal_title_and_flat_layout() {
        let board = board();
        let mut m = Model::new(Vec::new());
        let (ws, _) = m.attach_window(WindowId::from(100)).unwrap();
        let t = active_terminal(&m, ws);
        m.set_title(t, "vim".into());
        m.split(ws, t, SplitDir::Down, None);
        let wk = m.workspace(ws).expect("workspace");
        let v = workspace_view(wk, &m, &inputs(&|_| None, &board));
        assert_eq!(v.name, wk.name);
        assert!(v.name.contains('-'), "{}", v.name);
        assert_eq!(v.tabs.len(), 1);
        assert_eq!(v.tabs[0].layout.nodes.len(), 3);
        assert!(matches!(
            v.tabs[0].layout.nodes[0],
            LayoutNode::Split { .. }
        ));
        // The new pane has focus and the default title.
        assert_eq!(v.tabs[0].title, "terminal");

        let tab = wk.tabs[0].id;
        m.rename_tab(ws, tab, Some("build".into()));
        let v = workspace_view(
            m.workspace(ws).expect("workspace"),
            &m,
            &inputs(&|_| None, &board),
        );
        assert_eq!(v.tabs[0].title, "build");
    }

    #[test]
    fn tab_title_falls_back_to_the_folder_then_terminal() {
        let board = board();
        let mut m = Model::new(Vec::new());
        let (ws, _) = m.attach_window(WindowId::from(100)).unwrap();
        let t = active_terminal(&m, ws);
        let title = |m: &Model, io: Option<&str>| {
            let io = io.map(str::to_owned);
            let wk = m.workspace(ws).expect("workspace");
            workspace_view(wk, m, &inputs(&|_| io.clone(), &board)).tabs[0]
                .title
                .clone()
        };
        // Nothing known.
        assert_eq!(title(&m, None), "terminal");
        // The folder the OS reports, when the shell reports none.
        assert_eq!(title(&m, Some("/home/me/proj")), "proj");
        assert_eq!(title(&m, Some("/")), "/");
        // A folder the shell reported (OSC 7) comes first.
        m.set_cwd(t, "/srv/www/".into());
        assert_eq!(title(&m, Some("/home/me/proj")), "www");
        // A program's title beats the folder; resetting it brings the folder back.
        m.set_title(t, "vim".into());
        assert_eq!(title(&m, Some("/home/me/proj")), "vim");
        m.set_title(t, jetty_core::DEFAULT_TITLE.into());
        assert_eq!(title(&m, None), "www");
        // A custom title beats everything.
        let tab = m.workspace(ws).expect("workspace").tabs[0].id;
        m.rename_tab(ws, tab, Some("build".into()));
        assert_eq!(title(&m, Some("/x")), "build");
    }

    #[test]
    fn a_terminal_view_names_its_profile() {
        let mut m = Model::new(Vec::new());
        let (ws, _) = m.attach_window(WindowId::from(100)).expect("attach");
        let plain = active_terminal(&m, ws);
        let launch = jetty_core::Launch {
            profile: Some("Notes".into()),
            ..jetty_core::Launch::default()
        };
        m.new_tab_with(ws, None, launch);
        let profiled = active_terminal(&m, ws);
        let v = workspace_view(
            m.workspace(ws).expect("workspace"),
            &m,
            &inputs(&|_| None, &board()),
        );
        let profile = |t: TerminalId| {
            v.terminals
                .iter()
                .find(|x| x.id == t.into())
                .and_then(|x| x.profile.clone())
        };
        assert_eq!(profile(plain), None);
        assert_eq!(profile(profiled).as_deref(), Some("Notes"));
    }

    #[test]
    fn view_lists_every_terminal_with_its_context() {
        use jetty_core::{Branch, GitContext, RepoId, TerminalContext};
        use jetty_protocol::BranchView;

        let mut m = Model::new(Vec::new());
        let (ws, _) = m.attach_window(WindowId::from(100)).unwrap();
        let first = active_terminal(&m, ws);
        m.new_tab(ws, None);
        let second = active_terminal(&m, ws);
        m.toggle_scratch(ws, None);
        let scratch = m
            .workspace(ws)
            .and_then(|wk| wk.scratch)
            .expect("scratch")
            .terminal;
        let ctx = TerminalContext {
            git: Some(GitContext {
                repo: RepoId::new("/r/jetty/.git".into()),
                repo_name: "jetty".into(),
                worktree: Some("/r/jetty".into()),
                branch: Branch::Named("main".into()),
            }),
        };
        assert!(m.set_context(second, ctx).is_some());
        // A terminal whose folder is in no repository has no context either.
        assert!(m.set_context(first, TerminalContext::default()).is_some());

        let v = workspace_view(
            m.workspace(ws).expect("workspace"),
            &m,
            &inputs(&|_| None, &board()),
        );
        let ids: Vec<u64> = v.terminals.iter().map(|t| t.id.0).collect();
        assert_eq!(ids, [first.get(), second.get(), scratch.get()]);
        assert_eq!(v.terminals[0].context, None);
        assert_eq!(v.terminals[2].context, None);
        let c = v.terminals[1].context.as_ref().expect("context");
        assert_eq!(c.branch, BranchView::Named("main".into()));
        assert_eq!(c.repo, "/r/jetty/.git");
        assert_eq!(c.repo_name, "jetty");
        assert_eq!(c.worktree.as_deref(), Some("/r/jetty"));
        assert_eq!(v.repo, None);
    }

    #[test]
    fn context_view_maps_every_branch() {
        use jetty_core::{Branch, GitContext, RepoId, TerminalContext};
        use jetty_protocol::BranchView;

        assert_eq!(context_view(&TerminalContext::default()), None);
        let with = |branch| TerminalContext {
            git: Some(GitContext {
                repo: RepoId::new("/x.git".into()),
                repo_name: "x".into(),
                worktree: None,
                branch,
            }),
        };
        let branch = |b| context_view(&with(b)).expect("view").branch;
        assert_eq!(branch(Branch::Unknown), BranchView::Unknown);
        assert_eq!(
            branch(Branch::Named("dev".into())),
            BranchView::Named("dev".into())
        );
        assert_eq!(
            branch(Branch::Detached("abc1234".into())),
            BranchView::Detached("abc1234".into())
        );
        assert_eq!(
            context_view(&with(Branch::Unknown)).expect("view").worktree,
            None
        );
    }

    fn long_git(
        repo: String,
        repo_name: String,
        worktree: String,
        branch: Branch,
    ) -> TerminalContext {
        use jetty_core::{GitContext, RepoId};
        TerminalContext {
            git: Some(GitContext {
                repo: RepoId::new(repo),
                repo_name,
                worktree: Some(worktree),
                branch,
            }),
        }
    }

    /// `ctx` as the only terminal context of a workspace message.
    fn in_workspace_msg(ctx: Option<ContextView>) -> jetty_protocol::ServerMsg {
        let mut term = TerminalView::default();
        term.context = ctx;
        let mut v = WorkspaceView::default();
        v.terminals = vec![term];
        jetty_protocol::ServerMsg::Workspace(v)
    }

    #[test]
    fn context_view_cuts_long_names_to_the_wire_cap() {
        use jetty_protocol::{MAX_TITLE, validate_server_msg};
        let long = "\u{e9}".repeat(300);
        for branch in [Branch::Named(long.clone()), Branch::Detached(long.clone())] {
            let ctx = long_git("/x/.git".into(), long.clone(), "/x".into(), branch);
            let v = context_view(&ctx).expect("view");
            assert_eq!(v.repo_name, "\u{e9}".repeat(MAX_TITLE));
            let (BranchView::Named(b) | BranchView::Detached(b)) = &v.branch else {
                panic!("branch kind kept: {:?}", v.branch);
            };
            assert_eq!(*b, "\u{e9}".repeat(MAX_TITLE));
            let msg = in_workspace_msg(Some(v));
            assert_eq!(validate_server_msg(&msg), Ok(()));
        }
    }

    #[test]
    fn context_view_drops_an_over_long_repo_or_worktree() {
        use jetty_protocol::MAX_ARG;
        let at = "r".repeat(MAX_ARG);
        let over = "r".repeat(MAX_ARG + 1);
        let named = || Branch::Named("main".into());
        let ok = long_git(at.clone(), "x".into(), at.clone(), named());
        assert!(context_view(&ok).is_some(), "at the cap");
        let repo = long_git(over.clone(), "x".into(), "/x".into(), named());
        assert_eq!(context_view(&repo), None, "repo over the cap");
        let worktree = long_git("/x/.git".into(), "x".into(), over, named());
        assert_eq!(context_view(&worktree), None, "worktree over the cap");
    }

    #[test]
    fn workspace_view_of_a_long_repo_name_is_valid() {
        use jetty_core::{GitContext, Launch, RepoId};
        use jetty_protocol::{ServerMsg, validate_server_msg};
        let mut m = Model::new(Vec::new());
        let git = GitContext {
            repo: RepoId::new("/x/.git".into()),
            repo_name: "\u{e9}".repeat(300),
            worktree: Some("/x".into()),
            branch: Branch::Unknown,
        };
        let (first, _) = m.new_tab_in_repo(&git, None, Launch::default(), UnixSeconds(1));
        let other = GitContext {
            repo: RepoId::new("/y/.git".into()),
            ..git.clone()
        };
        let (second, _) = m.new_tab_in_repo(&other, None, Launch::default(), UnixSeconds(1));
        for ws in [first, second] {
            let v = workspace_view(
                m.workspace(ws).expect("workspace"),
                &m,
                &inputs(&|_| None, &board()),
            );
            assert_eq!(validate_server_msg(&ServerMsg::Workspace(v)), Ok(()));
        }
    }

    #[test]
    fn agent_session_name_beats_program_title_but_not_custom() {
        use jetty_core::{
            AdapterId, AgentInfo, AgentSessionId, ReportState, StatusInput, StatusReport,
        };
        use jetty_protocol::AgentView;
        use std::time::Duration;

        let mut board = board();
        let mut m = Model::new(Vec::new());
        let (ws, _) = m.attach_window(WindowId::from(100)).unwrap();
        let t = active_terminal(&m, ws);
        board.register(t, Duration::ZERO);
        m.set_cwd(t, "/srv/proj".into());
        let view = |m: &Model, board: &StatusBoard| {
            let wk = m.workspace(ws).expect("workspace");
            workspace_view(wk, m, &inputs(&|_| None, board))
        };
        assert_eq!(view(&m, &board).tabs[0].title, "proj");
        // A detected agent with no session name leaves the title alone: its
        // display name is for the UI (`TerminalView.agent`), never the tab.
        m.set_detected_agent(
            t,
            Some(AgentInfo {
                adapter: AdapterId::generic(),
                name: "Generic".into(),
                title: None,
                session: None,
            }),
        );
        let v = view(&m, &board);
        assert_eq!(v.tabs[0].title, "proj");
        let mut want = AgentView::default();
        want.adapter = "generic".into();
        want.name = "Generic".into();
        assert_eq!(v.terminals[0].agent, Some(want.clone()));
        m.set_title(t, "vim".into());
        assert_eq!(view(&m, &board).tabs[0].title, "vim");
        // A status record's root title beats the program title.
        let report = StatusInput::Report(StatusReport {
            state: ReportState::Working,
            id: None,
            app: Some("tool".into()),
            title: Some("indexing".into()),
            msg: None,
        });
        board.apply(t, report, Duration::ZERO);
        assert_eq!(view(&m, &board).tabs[0].title, "indexing");
        // An empty session name counts as none.
        m.set_agent_title(t, String::new());
        assert_eq!(view(&m, &board).tabs[0].title, "indexing");
        // The agent's session name beats both.
        m.set_agent_title(t, "fix the build".into());
        m.set_agent_session(t, AgentSessionId::new("s-1").expect("id"));
        let v = view(&m, &board);
        assert_eq!(v.tabs[0].title, "fix the build");
        want.title = Some("fix the build".into());
        want.session_id = Some("s-1".into());
        assert_eq!(v.terminals[0].agent, Some(want));
        let wk = m.workspace(ws).expect("workspace");
        assert_eq!(status_parts(wk, &m, &board), StatusParts::of(&v));
        // A custom title beats everything.
        let tab = wk.tabs[0].id;
        m.rename_tab(ws, tab, Some("build".into()));
        assert_eq!(view(&m, &board).tabs[0].title, "build");
    }

    #[test]
    fn view_carries_tab_and_terminal_status() {
        use jetty_core::{ReportState, StatusInput, StatusReport, StatusThresholds};
        use jetty_protocol::{MAX_STATUS_MSG, StatusView};
        use std::time::Duration;

        let mut m = Model::new(Vec::new());
        let (ws, _) = m.attach_window(WindowId::from(100)).unwrap();
        let a = active_terminal(&m, ws);
        m.split(ws, a, SplitDir::Down, None);
        m.toggle_scratch(ws, None);
        let wk = m.workspace(ws).expect("workspace");
        let terms = wk.terminals();
        assert_eq!(terms.len(), 3, "two tab terminals and the scratch");
        let mut board = StatusBoard::new(StatusThresholds::default());
        for t in &terms {
            board.register(*t, Duration::ZERO);
        }
        let report = |state, msg: Option<String>| {
            StatusInput::Report(StatusReport {
                state,
                id: None,
                app: None,
                title: None,
                msg,
            })
        };
        // A message over the wire cap is cut at a character boundary.
        let long = "é".repeat(MAX_STATUS_MSG);
        board.apply(a, report(ReportState::Blocked, Some(long)), Duration::ZERO);
        let scratch = terms[2];
        board.apply(scratch, report(ReportState::Error, None), Duration::ZERO);
        let inputs = ViewInputs {
            cwd_of: &|_| None,
            status: &board,
        };
        let v = workspace_view(wk, &m, &inputs);
        assert_eq!(v.tabs[0].status, StatusView::NeedsYou);
        let ids: Vec<u64> = v.terminals.iter().map(|t| t.id.0).collect();
        assert_eq!(ids, terms.iter().map(|t| t.get()).collect::<Vec<_>>());
        let ta = &v.terminals[0];
        assert_eq!(ta.status, StatusView::NeedsYou);
        let msg = ta.status_msg.as_deref().expect("message");
        assert_eq!(msg.len(), MAX_STATUS_MSG);
        assert!(msg.chars().all(|c| c == 'é'));
        assert_eq!(v.terminals[1].status, StatusView::Idle);
        assert_eq!(v.terminals[2].status, StatusView::Failed);
        assert_eq!(status_parts(wk, &m, &board), StatusParts::of(&v));
    }

    #[test]
    fn session_views_keep_order_and_fields() {
        let recs = vec![SessionRecord {
            id: SessionId::from(7),
            cwd: Some("/w".into()),
            title: "t".into(),
            closed_at_unix: UnixSeconds(1),
            last_command: None,
            agent: None,
            profile: None,
        }];
        let v = session_views(&recs);
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].id.0, 7);
        assert_eq!(v[0].cwd.as_deref(), Some("/w"));
    }

    #[test]
    fn session_views_carry_the_last_command() {
        let rec = |id, last_command: Option<&str>| SessionRecord {
            id: SessionId::from(id),
            cwd: None,
            title: "t".into(),
            closed_at_unix: UnixSeconds(1),
            last_command: last_command.map(str::to_owned),
            agent: None,
            profile: None,
        };
        let v = session_views(&[rec(1, Some("make test")), rec(2, None)]);
        assert_eq!(v[0].last_command.as_deref(), Some("make test"));
        assert_eq!(v[1].last_command, None);
    }

    fn inputs<'a>(cwd_of: CwdOf<'a>, status: &'a StatusBoard) -> ViewInputs<'a> {
        ViewInputs { cwd_of, status }
    }

    fn board() -> StatusBoard {
        StatusBoard::new(jetty_core::StatusThresholds::default())
    }

    fn active_terminal(m: &Model, ws: jetty_core::WorkspaceId) -> TerminalId {
        let wk = m.workspace(ws).expect("workspace");
        wk.tabs[wk.active_tab].focused
    }
}
