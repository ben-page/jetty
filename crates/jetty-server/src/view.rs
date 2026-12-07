//! Conversions from the domain model to wire views.

use jetty_core::{
    Branch, Cwd, DEFAULT_TITLE, Model, SessionRecord, Tab, TerminalContext, TerminalId, Workspace,
};
use jetty_protocol::{
    BranchView, ContextView, LayoutView, ScratchView, SessionView, TabView, TerminalView,
    WorkspaceView,
};

/// The OS-reported working folder of a running terminal
/// (`TerminalIo::cwd`), for terminals whose shell reports none.
pub(crate) type CwdOf<'a> = &'a dyn Fn(TerminalId) -> Option<String>;

/// The full view of a workspace, as sent on attach and on every change.
pub(crate) fn workspace_view(wk: &Workspace, model: &Model, cwd_of: CwdOf<'_>) -> WorkspaceView {
    let mut v = WorkspaceView::default();
    v.id = wk.id.into();
    v.name.clone_from(&wk.name);
    v.tabs = wk
        .tabs
        .iter()
        .map(|tab| tab_view(tab, model, cwd_of))
        .collect();
    v.active_tab = u32::try_from(wk.active_tab).unwrap_or(u32::MAX);
    v.scratch = wk.scratch.as_ref().map(|s| {
        let mut sv = ScratchView::default();
        sv.term = s.terminal.into();
        sv.shown = s.shown;
        sv
    });
    v.terminals = wk
        .terminals()
        .into_iter()
        .map(|t| terminal_view(t, model))
        .collect();
    v.repo = wk.repo.as_ref().map(|r| r.as_str().to_owned());
    v
}

/// One terminal of a workspace, with its context if one is known.
fn terminal_view(t: TerminalId, model: &Model) -> TerminalView {
    let mut v = TerminalView::default();
    v.id = t.into();
    v.context = model
        .terminal(t)
        .and_then(|i| i.context.as_ref())
        .and_then(context_view);
    v
}

/// A terminal's context as clients see it: its git context, or `None`
/// outside a repository.
pub(crate) fn context_view(ctx: &TerminalContext) -> Option<ContextView> {
    let git = ctx.git.as_ref()?;
    let mut v = ContextView::default();
    git.repo.as_str().clone_into(&mut v.repo);
    v.repo_name.clone_from(&git.repo_name);
    v.worktree.clone_from(&git.worktree);
    v.branch = match &git.branch {
        Branch::Named(b) => BranchView::Named(b.clone()),
        Branch::Detached(id) => BranchView::Detached(id.clone()),
        Branch::Unknown => BranchView::Unknown,
    };
    Some(v)
}

fn tab_view(tab: &Tab, model: &Model, cwd_of: CwdOf<'_>) -> TabView {
    let mut v = TabView::default();
    v.id = tab.id.into();
    v.title = tab_title(tab, model, cwd_of);
    v.layout = LayoutView::from(&tab.layout);
    v.focused = tab.focused.into();
    v
}

/// A tab's title, first of: its custom title; its focused terminal's title
/// from the program (OSC 0/2); the last part of that terminal's folder (as
/// the shell reported it with OSC 7, else as the OS reports it now, else as
/// last observed); `terminal`.
pub(crate) fn tab_title(tab: &Tab, model: &Model, cwd_of: CwdOf<'_>) -> String {
    if let Some(t) = &tab.custom_title {
        return t.clone();
    }
    let info = model.terminal(tab.focused);
    if let Some(t) = info
        .map(|i| i.title.as_str())
        .filter(|t| !t.is_empty() && *t != DEFAULT_TITLE)
    {
        return t.to_owned();
    }
    let cwd = match info.map(|i| &i.cwd) {
        Some(Cwd::Reported(p)) => Some(p.clone()),
        Some(Cwd::Observed(p)) => cwd_of(tab.focused).or_else(|| Some(p.clone())),
        _ => cwd_of(tab.focused),
    };
    cwd.as_deref()
        .and_then(folder_name)
        .unwrap_or_else(|| DEFAULT_TITLE.to_owned())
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
            v
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use jetty_core::{SessionId, SplitDir, TerminalId, WindowId};
    use jetty_protocol::LayoutNode;

    #[test]
    fn view_uses_custom_then_terminal_title_and_flat_layout() {
        let mut m = Model::new(Vec::new());
        let (ws, _) = m.attach_window(WindowId::from(100), 0);
        let t = active_terminal(&m, ws);
        m.set_title(t, "vim".into());
        m.split(ws, t, SplitDir::Down, None);
        let wk = m.workspace(ws).expect("workspace");
        let v = workspace_view(wk, &m, &|_| None);
        assert_eq!(v.name, "workspace-1");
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
        let v = workspace_view(m.workspace(ws).expect("workspace"), &m, &|_| None);
        assert_eq!(v.tabs[0].title, "build");
    }

    #[test]
    fn tab_title_falls_back_to_the_folder_then_terminal() {
        let mut m = Model::new(Vec::new());
        let (ws, _) = m.attach_window(WindowId::from(100), 0);
        let t = active_terminal(&m, ws);
        let title = |m: &Model, io: Option<&str>| {
            let io = io.map(str::to_owned);
            let wk = m.workspace(ws).expect("workspace");
            workspace_view(wk, m, &|_| io.clone()).tabs[0].title.clone()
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
    fn view_lists_every_terminal_with_its_context() {
        use jetty_core::{Branch, GitContext, RepoId, TerminalContext};
        use jetty_protocol::BranchView;

        let mut m = Model::new(Vec::new());
        let (ws, _) = m.attach_window(WindowId::from(100), 0);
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

        let v = workspace_view(m.workspace(ws).expect("workspace"), &m, &|_| None);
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

    #[test]
    fn session_views_keep_order_and_fields() {
        let recs = vec![SessionRecord {
            id: SessionId::from(7),
            cwd: Some("/w".into()),
            title: "t".into(),
            closed_at_unix: 1,
            last_command: None,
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
            closed_at_unix: 1,
            last_command: last_command.map(str::to_owned),
        };
        let v = session_views(&[rec(1, Some("make test")), rec(2, None)]);
        assert_eq!(v[0].last_command.as_deref(), Some("make test"));
        assert_eq!(v[1].last_command, None);
    }

    fn active_terminal(m: &Model, ws: jetty_core::WorkspaceId) -> TerminalId {
        let wk = m.workspace(ws).expect("workspace");
        wk.tabs[wk.active_tab].focused
    }
}
