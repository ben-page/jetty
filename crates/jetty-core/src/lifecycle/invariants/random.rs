//! The random operations `random_operations_keep_the_invariants` applies: a seeded generator, the ids it draws
//! from, and one call per public mutating `Model` method.

use crate::time::UnixSeconds;
use std::collections::BTreeSet;

use crate::agent::{AdapterId, AgentSessionId};
use crate::command::{MarkKind, ShellMark};
use crate::context::{GitContext, TerminalContext};
use crate::ids::{SessionId, TabId, TerminalId, WindowId, WorkspaceId};
use crate::layout::SplitDir;
use crate::lifecycle::test_support::{ctx, w};
use crate::lifecycle::{Model, WorkspaceDest};
use crate::model::{AgentInfo, Attention, Launch};
use crate::session::SessionRecord;

/// A splitmix64 stream, as `names.rs` draws workspace names: reproducible, and no dependency.
pub(super) struct Rng(pub(super) u64);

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
pub(super) struct Seen {
    workspaces: BTreeSet<WorkspaceId>,
    terminals: BTreeSet<TerminalId>,
    tabs: BTreeSet<TabId>,
    sessions: BTreeSet<SessionId>,
}

/// An id no call ever issues in this test.
const UNKNOWN: u64 = 1 << 40;

/// The arguments one operation may use.
#[derive(Debug)]
pub(super) struct Args {
    w: WindowId,
    ws: WorkspaceId,
    ws2: WorkspaceId,
    t: TerminalId,
    /// Two terminals of `tab`, so `set_ratio` can name a real split.
    ta: TerminalId,
    tb: TerminalId,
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
    now: UnixSeconds,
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
    "switch_window",
    "switch_window_to_new",
];

pub(super) const STEPS: usize = 2_000;

/// Draws the next operation and its arguments from the model as it is now.
pub(super) fn draw(rng: &mut Rng, m: &Model, seen: &mut Seen, step: usize) -> (&'static str, Args) {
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
    let tab = rng.id(&near_tabs, &tabs, TabId::from(UNKNOWN));
    let tab_terminals: Vec<TerminalId> = m
        .workspace(ws)
        .and_then(|wk| wk.tabs.iter().find(|t| t.id == tab))
        .map_or_default(|t| t.layout.terminals());
    // The ratio's two terminals: usually two of the tab, so a split really changes.
    let ta = rng.id(&tab_terminals, &terminals, TerminalId::from(UNKNOWN));
    let others: Vec<TerminalId> = tab_terminals.iter().copied().filter(|t| *t != ta).collect();
    let tb = if others.is_empty() || rng.below(10) == 0 {
        rng.id(&tab_terminals, &terminals, TerminalId::from(UNKNOWN))
    } else {
        rng.one_of(&others)
    };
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
        ta,
        tb,
        tab,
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
        now: UnixSeconds(u64::try_from(step).unwrap()),
    };
    (op, args)
}

/// Runs `op` on `m` with `a`. Results are dropped: the model's state is what is checked.
pub(super) fn apply(m: &mut Model, op: &str, a: Args) {
    let agent = AgentInfo {
        adapter: AdapterId::new("claude-code").expect("adapter id"),
        name: "Claude Code".into(),
        title: None,
        session: None,
    };
    let mark = ShellMark {
        kind: MarkKind::PromptStart,
        nonce: Some("n".into()),
    };
    match op {
        "attach_window" => drop(m.attach_window(a.w)),
        "attach_window_with" => drop(m.attach_window_with(a.w, a.cwd, a.launch)),
        "attach_window_to" => drop(m.attach_window_to(a.w, a.ws)),
        "attach_window_to_new" => drop(m.attach_window_to_new(a.w, a.cwd, a.launch)),
        "detach_window" => m.detach_window(a.w, a.now),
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
        "set_ratio" => drop(m.set_ratio(a.ws, a.tab, a.ta, a.tb, a.ratio)),
        "focus" => drop(m.focus(a.ws, a.t)),
        "select_tab" => drop(m.select_tab(a.ws, a.index)),
        "move_tab" => drop(m.move_tab(a.ws, a.index, a.index2)),
        "arm_shell_integration" => m.arm_shell_integration(a.t, "n".into()),
        "shell_mark" => m.shell_mark(a.t, mark, &mut Vec::new()),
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
        "switch_window" => drop(m.switch_window(a.w, a.ws2, a.now)),
        "switch_window_to_new" => drop(m.switch_window_to_new(a.w, a.cwd, a.launch, a.now)),
        other => panic!("no operation {other}"),
    }
}

pub(super) fn loaded(id: u64) -> SessionRecord {
    SessionRecord {
        id: SessionId::from(id),
        cwd: Some("/r/b".into()),
        title: "make".into(),
        closed_at_unix: UnixSeconds(id),
        last_command: Some("make test".into()),
        agent: None,
        profile: None,
    }
}
