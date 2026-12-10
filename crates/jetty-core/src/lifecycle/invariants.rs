//! The test-only check of [`Model`]'s invariants (listed on [`Model`]), run after every public mutating call by
//! `checked!`, and the tests that hold the model to them.

use std::collections::{BTreeMap, BTreeSet};

use super::Model;
use crate::ids::TerminalId;
use crate::model::Workspace;

/// Each invariant's number and wording, as [`Model`]'s rustdoc lists them.
const RULES: [&str; 6] = [
    "1 (a workspace is detached exactly when it is in no window, listed once)",
    "2 (a window shows at most one workspace)",
    "3 (a workspace has a tab, and its active tab is one of them)",
    "4 (a tab's focused terminal is one of its panes)",
    "5 (every live terminal is held once, and every held terminal is live)",
    "6 (a repo has at most one workspace)",
];

/// Panics with `invariant <rule>: <detail>` unless `ok`.
fn holds(ok: bool, rule: usize, detail: impl FnOnce() -> String) {
    assert!(ok, "invariant {}: {}", RULES[rule - 1], detail());
}

impl Model {
    /// Panics naming the first broken invariant.
    pub(super) fn check_invariants(&self) {
        for (i, id) in self.detached.iter().enumerate() {
            let in_no_window = self
                .workspaces
                .get(id)
                .is_some_and(|wk| wk.shown_in.is_none());
            holds(in_no_window, 1, || format!("{id:?} is listed as detached"));
            holds(!self.detached[..i].contains(id), 1, || {
                format!("{id:?} is listed twice")
            });
        }
        for wk in self.workspaces.values().filter(|wk| wk.shown_in.is_none()) {
            holds(self.detached.contains(&wk.id), 1, || {
                format!("{:?} is in no window and not listed", wk.id)
            });
        }

        let mut windows = BTreeSet::new();
        for wk in self.workspaces.values() {
            if let Some(w) = wk.shown_in {
                holds(windows.insert(w), 2, || {
                    format!("{w:?} also shows {:?}", wk.id)
                });
            }
        }

        for wk in self.workspaces.values() {
            holds(wk.active_tab < wk.tabs.len(), 3, || {
                format!(
                    "{:?}: active tab {} of {}",
                    wk.id,
                    wk.active_tab,
                    wk.tabs.len()
                )
            });
        }

        for tab in self.workspaces.values().flat_map(|wk| &wk.tabs) {
            holds(tab.layout.terminals().contains(&tab.focused), 4, || {
                format!("{:?} focuses {:?}", tab.id, tab.focused)
            });
        }

        let mut held: BTreeMap<TerminalId, usize> = BTreeMap::new();
        for t in self.workspaces.values().flat_map(Workspace::terminals) {
            *held.entry(t).or_default() += 1;
        }
        for t in self.terminals.keys() {
            let n = held.get(t).copied().unwrap_or(0);
            holds(n == 1, 5, || format!("{t:?} is held {n} times"));
        }
        for t in held.keys() {
            holds(self.terminals.contains_key(t), 5, || {
                format!("{t:?} is held but not live")
            });
        }

        let mut repos = BTreeSet::new();
        for wk in self.workspaces.values() {
            if let Some(repo) = &wk.repo {
                holds(repos.insert(repo), 6, || {
                    format!("{:?} is a second workspace of {repo:?}", wk.id)
                });
            }
        }
    }
}

mod tests {
    use std::any::Any;
    use std::collections::BTreeSet;
    use std::panic::{self, AssertUnwindSafe};

    use crate::agent::{AdapterId, AgentSessionId};
    use crate::command::{MarkKind, ShellMark};
    use crate::context::{GitContext, RepoId, TerminalContext};
    use crate::ids::{SessionId, TabId, TerminalId, WindowId, WorkspaceId};
    use crate::layout::SplitDir;
    use crate::lifecycle::test_support::{ctx, two_windows, w};
    use crate::lifecycle::{Model, WorkspaceDest};
    use crate::model::{AgentInfo, Attention, Launch};
    use crate::session::SessionRecord;

    type Break = fn(&mut Model, WorkspaceId, WorkspaceId);

    fn wk(m: &mut Model, ws: WorkspaceId) -> &mut crate::model::Workspace {
        m.workspaces.get_mut(&ws).expect("a live workspace")
    }

    #[test]
    fn check_invariants_catches_each_rule() {
        let cases: [(u8, &str, Break); 12] = [
            (1, "a workspace in no window, not listed", |m, a, _| {
                wk(m, a).shown_in = None;
            }),
            (1, "a shown workspace listed as detached", |m, _, b| {
                m.detached.push(b);
            }),
            (1, "a detached workspace listed twice", |m, a, _| {
                wk(m, a).shown_in = None;
                m.detached.extend([a, a]);
            }),
            (1, "an unknown workspace listed as detached", |m, _, _| {
                m.detached.push(WorkspaceId::from(999));
            }),
            (2, "two workspaces in one window", |m, _, b| {
                wk(m, b).shown_in = Some(w(1));
            }),
            (3, "an active tab past the last", |m, a, _| {
                wk(m, a).active_tab = 2;
            }),
            (3, "a workspace with no tab", |m, a, b| {
                let tab = wk(m, b).tabs.pop().expect("b's tab");
                wk(m, a).tabs.push(tab);
            }),
            (4, "a focus outside its tab", |m, a, _| {
                let other = wk(m, a).tabs[1].focused;
                wk(m, a).tabs[0].focused = other;
            }),
            (5, "a live terminal no workspace holds", |m, _, _| {
                let mut info = m.terminals.values().next().expect("a terminal").clone();
                info.id = TerminalId::from(999);
                m.terminals.insert(info.id, info);
            }),
            (5, "a terminal held twice", |m, a, b| {
                let tab = wk(m, a).tabs[1].clone();
                wk(m, b).tabs.push(tab);
            }),
            (5, "a held terminal that is not live", |m, a, _| {
                let t = wk(m, a).tabs[1].focused;
                m.terminals.remove(&t);
            }),
            (6, "two workspaces of one repo", |m, a, b| {
                for ws in [a, b] {
                    wk(m, ws).repo = Some(RepoId::new("/r/jetty/.git".into()));
                }
            }),
        ];
        let mut missed = Vec::new();
        for (rule, what, broken) in cases {
            let (mut m, a, b) = two_windows();
            m.check_invariants();
            broken(&mut m, a, b);
            let caught = panic::catch_unwind(AssertUnwindSafe(|| m.check_invariants()));
            let message = caught.err().map_or_default(|p| message_of(&*p));
            if !message.starts_with(&format!("invariant {rule} ")) {
                missed.push(format!("rule {rule}, {what}: {message:?}"));
            }
        }
        assert!(missed.is_empty(), "not caught: {missed:#?}");
    }

    fn message_of(payload: &(dyn Any + Send)) -> String {
        payload
            .downcast_ref::<String>()
            .cloned()
            .or_else(|| payload.downcast_ref::<&str>().map(|s| (*s).to_owned()))
            .unwrap_or_default()
    }

    /// A splitmix64 stream, as `names.rs` draws workspace names: reproducible, and no dependency.
    struct Rng(u64);

    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut z = self.0;
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            z ^ (z >> 31)
        }

        fn below(&mut self, n: usize) -> usize {
            usize::try_from(self.next() % u64::try_from(n).unwrap()).unwrap()
        }

        fn one_of<T: Clone>(&mut self, xs: &[T]) -> T {
            xs[self.below(xs.len())].clone()
        }

        /// Mostly one of `near` (ids that fit the call's other arguments), else a live id, one that is gone, or
        /// one never issued.
        fn id<T: Copy>(&mut self, near: &[T], ids: &Ids<T>, unknown: T) -> T {
            match self.below(10) {
                0 => unknown,
                1 | 2 if !ids.gone.is_empty() => self.one_of(&ids.gone),
                3 if !ids.live.is_empty() => self.one_of(&ids.live),
                _ if !near.is_empty() => self.one_of(near),
                _ if !ids.live.is_empty() => self.one_of(&ids.live),
                _ => unknown,
            }
        }
    }

    /// The ids of one kind that are live now, and those seen before that are gone.
    struct Ids<T> {
        live: Vec<T>,
        gone: Vec<T>,
    }

    fn ids<T: Ord + Copy>(seen: &mut BTreeSet<T>, live: Vec<T>) -> Ids<T> {
        seen.extend(live.iter().copied());
        let gone = seen.iter().copied().filter(|x| !live.contains(x)).collect();
        Ids { live, gone }
    }

    /// Every id issued so far, by kind.
    #[derive(Default)]
    struct Seen {
        workspaces: BTreeSet<WorkspaceId>,
        terminals: BTreeSet<TerminalId>,
        tabs: BTreeSet<TabId>,
        sessions: BTreeSet<SessionId>,
    }

    /// An id no call ever issues in this test.
    const UNKNOWN: u64 = 1 << 40;

    /// The arguments one operation may use.
    #[derive(Debug)]
    struct Args {
        w: WindowId,
        ws: WorkspaceId,
        ws2: WorkspaceId,
        t: TerminalId,
        t2: TerminalId,
        tab: TabId,
        session: SessionId,
        git: GitContext,
        context: TerminalContext,
        cwd: Option<String>,
        launch: Launch,
        dir: SplitDir,
        index: usize,
        index2: usize,
        dest: WorkspaceDest,
        ratio: f32,
        attention: Attention,
        yes: bool,
        now: u64,
    }

    /// Every public mutating call but `quit_all`, which the test runs in the middle and now and then.
    const OPS: &[&str] = &[
        "attach_window",
        "attach_window_with",
        "attach_window_to",
        "attach_window_to_new",
        "detach_window",
        "new_tab",
        "new_tab_with",
        "split",
        "split_with",
        "close_terminal",
        "terminal_exited",
        "close_tab",
        "reopen_closed",
        "set_title",
        "set_detected_agent",
        "set_agent_title",
        "set_agent_session",
        "set_cwd",
        "set_context",
        "observe_cwd",
        "rename_tab",
        "set_ratio",
        "focus",
        "select_tab",
        "move_tab",
        "arm_shell_integration",
        "shell_mark",
        "end_workspace",
        "set_attention",
        "reveal",
        "reopen_closed_detached",
        "promote_pane",
        "toggle_scratch",
        "promote_scratch",
        "rename_workspace",
        "adopt_repo",
        "new_tab_in_repo",
        "reopen_closed_in_repo",
        "move_terminal_to_workspace",
        "move_tab_to",
        "move_tab_to_workspace",
        "move_tab_to_new_workspace",
        "switch_window",
        "switch_window_to_new",
    ];

    const STEPS: usize = 2_000;

    /// Draws the next operation and its arguments from the model as it is now.
    fn draw(rng: &mut Rng, m: &Model, seen: &mut Seen, step: usize) -> (&'static str, Args) {
        let workspaces = ids(
            &mut seen.workspaces,
            m.workspaces().map(|wk| wk.id).collect(),
        );
        let terminals = ids(&mut seen.terminals, m.terminals.keys().copied().collect());
        let all_tabs = m.workspaces().flat_map(|wk| wk.tabs.iter().map(|t| t.id));
        let tabs = ids(&mut seen.tabs, all_tabs.collect());
        let closed = m.recently_closed().iter().map(|r| r.id).collect();
        let sessions = ids(&mut seen.sessions, closed);

        let ws = rng.id(&[], &workspaces, WorkspaceId::from(UNKNOWN));
        let ws2 = rng.id(&[], &workspaces, WorkspaceId::from(UNKNOWN));
        let (near_tabs, near_terminals): (Vec<TabId>, Vec<TerminalId>) = m
            .workspace(ws)
            .map_or_default(|wk| (wk.tabs.iter().map(|t| t.id).collect(), wk.terminals()));
        // Terminals may enter four repos; only the first two get repo workspaces by placement, so adoption has
        // repos left to claim.
        let repos = ["/r/a", "/r/b", "/r/c", "/r/d"];
        let op = if step == STEPS / 2 || rng.below(200) == 0 {
            "quit_all"
        } else {
            rng.one_of(OPS)
        };
        let args = Args {
            w: w(1 + u64::try_from(rng.below(4)).unwrap()),
            ws,
            ws2,
            t: rng.id(&near_terminals, &terminals, TerminalId::from(UNKNOWN)),
            t2: rng.id(&near_terminals, &terminals, TerminalId::from(UNKNOWN)),
            tab: rng.id(&near_tabs, &tabs, TabId::from(UNKNOWN)),
            session: rng.id(&sessions.live, &sessions, SessionId::from(UNKNOWN)),
            git: ctx(rng.one_of(&repos[..2])).git.unwrap(),
            context: if rng.below(4) == 0 {
                TerminalContext { git: None }
            } else {
                ctx(rng.one_of(&repos))
            },
            cwd: rng.one_of(&[None, Some("/r/a".to_owned()), Some("/tmp".to_owned())]),
            launch: if rng.below(3) == 0 {
                Launch {
                    command: vec!["claude".into()],
                    profile: Some("Claude Code".into()),
                    ..Launch::default()
                }
            } else {
                Launch::default()
            },
            dir: rng.one_of(&[SplitDir::Right, SplitDir::Down]),
            index: rng.below(4),
            index2: rng.below(4),
            dest: match rng.below(3) {
                0 => WorkspaceDest::Existing(ws2),
                1 => WorkspaceDest::New,
                _ => WorkspaceDest::Repo,
            },
            ratio: rng.one_of(&[0.3, 2.0, f32::NAN]),
            attention: rng.one_of(&[Attention::Normal, Attention::Muted, Attention::Watched]),
            yes: rng.below(2) == 0,
            now: u64::try_from(step).unwrap(),
        };
        (op, args)
    }

    /// Runs `op` on `m` with `a`. Results are dropped: the model's state is what is checked.
    fn apply(m: &mut Model, op: &str, a: Args) {
        let agent = AgentInfo {
            adapter: AdapterId::claude_code(),
            name: "Claude Code".into(),
            title: None,
            session: None,
        };
        let mark = ShellMark {
            kind: MarkKind::PromptStart,
            nonce: Some("n".into()),
        };
        match op {
            "attach_window" => drop(m.attach_window(a.w, a.now)),
            "attach_window_with" => drop(m.attach_window_with(a.w, a.now, a.cwd, a.launch)),
            "attach_window_to" => drop(m.attach_window_to(a.w, a.ws)),
            "attach_window_to_new" => drop(m.attach_window_to_new(a.w, a.cwd, a.launch)),
            "detach_window" => drop(m.detach_window(a.w, a.now)),
            "new_tab" => drop(m.new_tab(a.ws, a.cwd)),
            "new_tab_with" => drop(m.new_tab_with(a.ws, a.cwd, a.launch)),
            "split" => drop(m.split(a.ws, a.t, a.dir, a.cwd)),
            "split_with" => drop(m.split_with(a.ws, a.t, a.dir, a.cwd, a.launch)),
            "close_terminal" => drop(m.close_terminal(a.t, a.now)),
            "terminal_exited" => drop(m.terminal_exited(a.t, a.now)),
            "close_tab" => drop(m.close_tab(a.ws, a.tab, a.now)),
            "quit_all" => drop(m.quit_all(a.now)),
            "reopen_closed" => drop(m.reopen_closed(a.ws, a.session, a.yes, Some(a.launch))),
            "set_title" => m.set_title(a.t, "vim".into()),
            "set_detected_agent" => m.set_detected_agent(a.t, a.yes.then_some(agent)),
            "set_agent_title" => m.set_agent_title(a.t, "fix the bug".into()),
            "set_agent_session" => m.set_agent_session(a.t, AgentSessionId::new("0f3c").unwrap()),
            "set_cwd" => drop(m.set_cwd(a.t, "/r/b".into())),
            "set_context" => drop(m.set_context(a.t, a.context)),
            "observe_cwd" => drop(m.observe_cwd(a.t, "/tmp".into())),
            "rename_tab" => drop(m.rename_tab(a.ws, a.tab, a.yes.then(|| "logs".to_owned()))),
            "set_ratio" => drop(m.set_ratio(a.ws, a.tab, a.t, a.t2, a.ratio)),
            "focus" => drop(m.focus(a.ws, a.t)),
            "select_tab" => drop(m.select_tab(a.ws, a.index)),
            "move_tab" => drop(m.move_tab(a.ws, a.index, a.index2)),
            "arm_shell_integration" => m.arm_shell_integration(a.t, "n".into()),
            "shell_mark" => m.shell_mark(a.t, mark, a.now, &mut Vec::new()),
            "end_workspace" => drop(m.end_workspace(a.ws, a.now)),
            "set_attention" => drop(m.set_attention(a.t, a.attention)),
            "reveal" => drop(m.reveal(a.t)),
            "reopen_closed_detached" => {
                drop(m.reopen_closed_detached(a.session, a.yes, None, a.now));
            }
            "promote_pane" => drop(m.promote_pane(a.ws, a.t)),
            "toggle_scratch" => drop(m.toggle_scratch(a.ws, a.cwd)),
            "promote_scratch" => drop(m.promote_scratch(a.ws)),
            "rename_workspace" => drop(m.rename_workspace(a.ws, "build".into())),
            "adopt_repo" => drop(m.adopt_repo(a.ws)),
            "new_tab_in_repo" => drop(m.new_tab_in_repo(&a.git, a.cwd, a.launch, a.now)),
            "reopen_closed_in_repo" => {
                drop(m.reopen_closed_in_repo(&a.git, a.session, a.yes, None, a.now));
            }
            "move_terminal_to_workspace" => drop(m.move_terminal_to_workspace(a.t, a.dest, a.now)),
            "move_tab_to" => drop(m.move_tab_to(a.ws, a.tab, a.dest, a.now)),
            "move_tab_to_workspace" => {
                drop(m.move_tab_to_workspace(a.ws, a.tab, a.ws2, a.yes.then_some(a.index), a.now));
            }
            "move_tab_to_new_workspace" => drop(m.move_tab_to_new_workspace(a.ws, a.tab, a.now)),
            "switch_window" => drop(m.switch_window(a.w, a.ws2, a.now)),
            "switch_window_to_new" => drop(m.switch_window_to_new(a.w, a.cwd, a.launch, a.now)),
            other => panic!("no operation {other}"),
        }
    }

    fn loaded(id: u64) -> SessionRecord {
        SessionRecord {
            id: SessionId::from(id),
            cwd: Some("/r/b".into()),
            title: "make".into(),
            closed_at_unix: id,
            last_command: Some("make test".into()),
            agent: None,
            profile: None,
        }
    }

    #[test]
    fn random_operations_keep_the_invariants() {
        for seed in [1, 2, 3, 0x5EED] {
            let mut m = Model::new((1..=3).map(loaded).collect());
            let mut rng = Rng(seed);
            let mut seen = Seen::default();
            let mut log = Vec::new();
            for step in 0..STEPS {
                let (op, args) = draw(&mut rng, &m, &mut seen, step);
                log.push(format!("{op} {args:?}"));
                let run = panic::catch_unwind(AssertUnwindSafe(|| {
                    apply(&mut m, op, args);
                    m.check_invariants();
                }));
                if let Err(p) = run {
                    let last = log[log.len().saturating_sub(6)..].join("\n");
                    panic!(
                        "seed {seed:#x}, step {step}: {}\nlast operations:\n{last}",
                        message_of(&*p)
                    );
                }
            }
        }
    }
}
