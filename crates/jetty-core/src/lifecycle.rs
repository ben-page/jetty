//! The server-side model and its lifecycle rules. Pure: every mutation
//! returns [`Effect`]s for the adapter layer to execute.

use std::collections::BTreeMap;

use crate::agent::AgentSessionId;
use crate::command::CommandState;
use crate::context::{ContextChange, RepoId, TerminalContext};
use crate::ids::{IdGen, SessionId, TabId, TerminalId, WindowId, WorkspaceId};
use crate::layout::{Layout, MAX_SPLIT_DEPTH, Removal, SplitDir};
use crate::model::{
    AgentInfo, Attention, Cwd, Launch, MAX_WORKSPACE_NAME, Tab, TerminalInfo, Workspace,
};
use crate::session::{AgentSessionRef, RECENTLY_CLOSED_CAP, RecentlyClosed, SessionRecord};
use crate::time::UnixSeconds;

/// Title given to a terminal before its program reports one (and after the
/// program resets it). Views treat it as "no program title".
pub const DEFAULT_TITLE: &str = "terminal";

/// Wraps the body of every public `Model` method that takes `&mut self`. In this crate's tests it then checks the
/// model's invariants (listed on [`Model`]) and panics naming the broken one; in every other build it is the body
/// alone. A closure, so an early `return` or `?` in the body still passes the check. The check also runs at the end
/// of a public mutator called from inside another, so an internal composition may call one only where the model
/// is valid again when that call returns.
macro_rules! checked {
    ($model:ident, $body:block) => {{
        #[allow(clippy::redundant_closure_call)]
        let out = (|| $body)();
        #[cfg(test)]
        $model.check_invariants();
        out
    }};
}

mod command;
mod end;
#[cfg(test)]
mod invariants;
mod names;
mod overview;
mod promote;
mod restore;
mod scratch;
mod windows;
mod workspaces;

use names::NameGen;
pub use workspaces::WorkspaceDest;

/// A side effect the adapter layer must carry out after a model change.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Effect {
    /// Start a terminal process.
    SpawnTerminal {
        /// The new terminal.
        id: TerminalId,
        /// Working folder to start in.
        cwd: Option<String>,
        /// What to run.
        launch: Launch,
    },
    /// Type `text` and Enter at the terminal's first prompt (re-run).
    TypeAtFirstPrompt {
        /// The terminal to type into.
        id: TerminalId,
        /// The command line.
        text: String,
    },
    /// End a terminal process.
    KillTerminal(TerminalId),
    /// Save the Recently closed list.
    PersistRecentlyClosed,
    /// Re-send the workspace view to the window showing it.
    WorkspaceChanged(WorkspaceId),
    /// Close a window (its workspace is gone).
    CloseWindow(WindowId),
    /// The last live terminal is gone; the server may exit if no clients remain.
    ServerMayExit,
}

/// All workspaces, terminals and Recently closed sessions.
///
/// Every public method keeps these invariants; each one that takes `&mut self` is checked against them in this
/// crate's tests:
///
/// 1. A workspace is detached (shows in no window) exactly when its id is in the detached list, which lists each
///    id once and only live workspaces.
/// 2. A window shows at most one workspace.
/// 3. A workspace has at least one tab, and its active tab is one of them.
/// 4. A tab's focused terminal is one of its panes.
/// 5. Every live terminal is held exactly once (a pane of a tab, or a scratch terminal) by exactly one workspace,
///    and every terminal a workspace holds is live.
/// 6. A repo has at most one workspace.
#[derive(Debug)]
pub struct Model {
    ids: IdGen,
    workspaces: BTreeMap<WorkspaceId, Workspace>,
    terminals: BTreeMap<TerminalId, TerminalInfo>,
    recently: RecentlyClosed,
    /// Detached workspaces, most recently detached last.
    detached: Vec<WorkspaceId>,
    /// Picks the names of new workspaces.
    names: NameGen,
}

fn push_unique(fx: &mut Vec<Effect>, e: Effect) {
    if !fx.contains(&e) {
        fx.push(e);
    }
}

impl Model {
    /// A model seeded with loaded Recently closed records (newest first).
    #[must_use]
    pub fn new(recent: Vec<SessionRecord>) -> Self {
        let recent = RecentlyClosed::sanitize_loaded(recent);
        let max = recent.iter().map(|r| r.id.get()).max().unwrap_or(0);
        Self {
            ids: IdGen::starting_after(max),
            workspaces: BTreeMap::new(),
            terminals: BTreeMap::new(),
            recently: RecentlyClosed::from_loaded(RECENTLY_CLOSED_CAP, recent),
            detached: Vec::new(),
            names: NameGen::new(0),
        }
    }

    /// Seeds the names of new workspaces. [`Model::new`] uses seed 0, so tests stay deterministic; the server
    /// passes a seed from the clock and process id.
    #[must_use]
    pub fn with_name_seed(mut self, seed: u64) -> Self {
        self.names = NameGen::new(seed);
        self
    }

    /// Shows a workspace in window `w`: the most recently detached one, else
    /// a new readable-named workspace (`brave-otter`) with one tab. `None`
    /// (and no change) when `w` already shows a workspace.
    #[must_use]
    pub fn attach_window(&mut self, w: WindowId) -> Option<(WorkspaceId, Vec<Effect>)> {
        checked!(self, {
            self.attach_window_with(w, None, Launch::default())
        })
    }

    /// Like [`Model::attach_window`]; `cwd` and `launch` apply only when a
    /// new workspace is created (a detached one is reattached as is). `None`
    /// (and no change) when `w` already shows a workspace.
    #[must_use]
    pub fn attach_window_with(
        &mut self,
        w: WindowId,
        cwd: Option<String>,
        launch: Launch,
    ) -> Option<(WorkspaceId, Vec<Effect>)> {
        checked!(self, {
            if self.shown_workspace(w).is_some() {
                return None;
            }
            if let Some(ws) = self.detached.pop()
                && let Some(wk) = self.workspaces.get_mut(&ws)
            {
                wk.shown_in = Some(w);
                wk.detached_at = None;
                return Some((ws, vec![Effect::WorkspaceChanged(ws)]));
            }
            self.attach_window_to_new(w, cwd, launch)
        })
    }

    /// Creates an empty workspace with a generated, unused two-word name.
    /// With no window to show it, it joins the detached list.
    fn create_workspace(
        &mut self,
        shown_in: Option<WindowId>,
        detached_at: Option<UnixSeconds>,
    ) -> WorkspaceId {
        let id: WorkspaceId = self.ids.next();
        let workspaces = &self.workspaces;
        let name = self.names.next_free(
            |n| workspaces.values().any(|w| w.name == n),
            MAX_WORKSPACE_NAME,
        );
        self.workspaces.insert(
            id,
            Workspace {
                id,
                name,
                repo: None,
                renamed: false,
                tabs: Vec::new(),
                active_tab: 0,
                shown_in,
                detached_at,
                scratch: None,
            },
        );
        if shown_in.is_none() {
            self.detached.push(id);
        }
        id
    }

    /// Removes `ws` when it has no tabs left, closing the window showing it
    /// and ending its scratch terminal (recorded in Recently closed, which is
    /// then saved). The one place that decides "this workspace is over".
    fn retire_if_empty(&mut self, ws: WorkspaceId, now_unix: UnixSeconds, fx: &mut Vec<Effect>) {
        let Some(wk) = self.workspaces.get(&ws) else {
            return;
        };
        if !wk.tabs.is_empty() {
            return;
        }
        let shown = wk.shown_in;
        let scratch = wk.scratch;
        self.workspaces.remove(&ws);
        self.detached.retain(|d| *d != ws);
        let mut recorded = false;
        if let Some(info) = scratch.and_then(|s| self.terminals.remove(&s.terminal)) {
            fx.push(Effect::KillTerminal(info.id));
            self.record_closed(info, now_unix, true);
            recorded = true;
        }
        if let Some(w) = shown {
            fx.push(Effect::CloseWindow(w));
        }
        if recorded {
            push_unique(fx, Effect::PersistRecentlyClosed);
        }
    }

    /// Adds a Recently closed record for an ended terminal. Its running
    /// command is kept only when Jetty `ended` it (close, quit, retiring a
    /// scratch terminal): a shell that exited on its own was last running
    /// whatever ended it, such as `exit`. The detected agent's session goes
    /// with it when known.
    fn record_closed(&mut self, info: TerminalInfo, now_unix: UnixSeconds, ended: bool) {
        let last_command = ended
            .then(|| info.command.rerunnable().map(str::to_owned))
            .flatten();
        let profile = info.profile;
        let agent = info.detected.and_then(|a| {
            a.session.map(|session| AgentSessionRef {
                adapter: a.adapter,
                session,
            })
        });
        self.recently.push(SessionRecord {
            id: self.ids.next(),
            cwd: info.cwd.path().map(str::to_owned),
            title: info.title,
            closed_at_unix: now_unix,
            last_command,
            agent,
            profile,
        });
    }

    /// Detaches the workspace shown in `w`; its terminals keep running.
    pub fn detach_window(&mut self, w: WindowId, now_unix: UnixSeconds) {
        checked!(self, {
            if let Some(id) = self
                .workspaces
                .values()
                .find(|wk| wk.shown_in == Some(w))
                .map(|wk| wk.id)
            {
                self.detach_workspace(id, now_unix);
            }
        });
    }

    /// Marks `id` detached: no window, `detached_at` set, scratch hidden, last in the detached list.
    fn detach_workspace(&mut self, id: WorkspaceId, now_unix: UnixSeconds) {
        let Some(wk) = self.workspaces.get_mut(&id) else {
            return;
        };
        wk.shown_in = None;
        wk.detached_at = Some(now_unix);
        if let Some(scratch) = &mut wk.scratch {
            scratch.shown = false;
        }
        self.detached.push(id);
    }

    /// Appends a tab with one terminal and makes it active.
    pub fn new_tab(&mut self, ws: WorkspaceId, cwd: Option<String>) -> Vec<Effect> {
        checked!(self, { self.new_tab_with(ws, cwd, Launch::default()) })
    }

    /// Like [`Model::new_tab`], starting `launch` instead of the shell.
    pub fn new_tab_with(
        &mut self,
        ws: WorkspaceId,
        cwd: Option<String>,
        launch: Launch,
    ) -> Vec<Effect> {
        checked!(self, {
            if !self.workspaces.contains_key(&ws) {
                return Vec::new();
            }
            let id = self.spawn_info(cwd.clone(), &launch);
            let tab = Tab {
                id: self.ids.next(),
                layout: Layout::leaf(id),
                focused: id,
                custom_title: None,
            };
            if let Some(wk) = self.workspaces.get_mut(&ws) {
                wk.tabs.push(tab);
                wk.active_tab = wk.tabs.len() - 1;
            }
            vec![
                Effect::SpawnTerminal { id, cwd, launch },
                Effect::WorkspaceChanged(ws),
            ]
        })
    }

    fn spawn_info(&mut self, cwd: Option<String>, launch: &Launch) -> TerminalId {
        let id: TerminalId = self.ids.next();
        self.terminals.insert(
            id,
            TerminalInfo {
                id,
                title: DEFAULT_TITLE.to_owned(),
                cwd: cwd.map_or(Cwd::Unknown, Cwd::Observed),
                command: CommandState::default(),
                profile: launch.profile.clone(),
                agent: launch.agent.clone(),
                launched: launch.command.clone(),
                held: None,
                context: None,
                detected: None,
                attention: Attention::default(),
            },
        );
        id
    }

    /// The folder a terminal started from `from` gets: the one the shell
    /// reported for `from`, else `live_cwd` (the folder the OS reports now,
    /// passed by the adapter), else the one last observed for `from`.
    fn inherited_cwd(&self, from: TerminalId, live_cwd: Option<String>) -> Option<String> {
        match self.terminals.get(&from).map(|t| &t.cwd) {
            Some(Cwd::Reported(p)) => Some(p.clone()),
            Some(Cwd::Observed(p)) => live_cwd.or_else(|| Some(p.clone())),
            _ => live_cwd,
        }
    }

    /// Splits `target`; the new terminal takes focus and starts in the folder
    /// the shell reported for `target`, else `live_cwd` (the folder the OS
    /// reports now, passed by the adapter), else the folder last observed for
    /// `target`. Refused (no effects,
    /// layout unchanged) when the new panes would sit deeper than
    /// [`MAX_SPLIT_DEPTH`].
    pub fn split(
        &mut self,
        ws: WorkspaceId,
        target: TerminalId,
        dir: SplitDir,
        live_cwd: Option<String>,
    ) -> Vec<Effect> {
        checked!(self, {
            let cwd = self.inherited_cwd(target, live_cwd);
            self.split_with(ws, target, dir, cwd, Launch::default())
        })
    }

    /// Like [`Model::split`] with `cwd` used exactly as given and `launch`
    /// started instead of the shell.
    pub fn split_with(
        &mut self,
        ws: WorkspaceId,
        target: TerminalId,
        dir: SplitDir,
        cwd: Option<String>,
        launch: Launch,
    ) -> Vec<Effect> {
        checked!(self, {
            let depth = self
                .workspaces
                .get(&ws)
                .and_then(|wk| wk.tabs.iter().find_map(|t| t.layout.depth_of(target)));
            if depth.is_none_or(|d| d >= MAX_SPLIT_DEPTH) {
                return Vec::new();
            }
            let id = self.spawn_info(cwd.clone(), &launch);
            if let Some(wk) = self.workspaces.get_mut(&ws) {
                for tab in &mut wk.tabs {
                    if tab.layout.split(target, dir, id) {
                        tab.focused = id;
                        break;
                    }
                }
            }
            vec![
                Effect::SpawnTerminal { id, cwd, launch },
                Effect::WorkspaceChanged(ws),
            ]
        })
    }

    /// Closes a terminal: kills it and records its session.
    pub fn close_terminal(&mut self, t: TerminalId, now_unix: UnixSeconds) -> Vec<Effect> {
        checked!(self, { self.end_terminals(&[t], now_unix, true) })
    }

    /// A terminal's process ended on its own: like closing, without a kill.
    pub fn terminal_exited(&mut self, t: TerminalId, now_unix: UnixSeconds) -> Vec<Effect> {
        checked!(self, { self.end_terminals(&[t], now_unix, false) })
    }

    /// Closes a tab and every terminal in it.
    pub fn close_tab(&mut self, ws: WorkspaceId, tab: TabId, now_unix: UnixSeconds) -> Vec<Effect> {
        checked!(self, {
            let ts = self
                .workspaces
                .get(&ws)
                .and_then(|wk| wk.tabs.iter().find(|t| t.id == tab))
                .map_or_default(|t| t.layout.terminals());
            self.end_terminals(&ts, now_unix, true)
        })
    }

    fn end_terminals(
        &mut self,
        ts: &[TerminalId],
        now_unix: UnixSeconds,
        kill: bool,
    ) -> Vec<Effect> {
        let mut fx = Vec::new();
        let mut recorded = false;
        for &t in ts {
            recorded |= self.end_one(t, now_unix, kill, &mut fx);
        }
        if recorded {
            push_unique(&mut fx, Effect::PersistRecentlyClosed);
            if self.terminals.is_empty() {
                fx.push(Effect::ServerMayExit);
            }
        }
        fx
    }

    /// Ends one terminal; returns whether it existed.
    fn end_one(
        &mut self,
        t: TerminalId,
        now_unix: UnixSeconds,
        kill: bool,
        fx: &mut Vec<Effect>,
    ) -> bool {
        let Some(info) = self.terminals.remove(&t) else {
            return false;
        };
        self.record_closed(info, now_unix, kill);
        if kill {
            fx.push(Effect::KillTerminal(t));
        }
        let Some(ws) = self
            .workspaces
            .values()
            .find(|wk| wk.terminals().contains(&t))
            .map(|wk| wk.id)
        else {
            return true;
        };
        if let Some(wk) = self.workspaces.get_mut(&ws)
            && wk.scratch.is_some_and(|s| s.terminal == t)
        {
            wk.scratch = None;
            push_unique(fx, Effect::WorkspaceChanged(ws));
            return true;
        }
        self.remove_from_layout(ws, t);
        self.retire_if_empty(ws, now_unix, fx);
        if self.workspaces.contains_key(&ws) {
            push_unique(fx, Effect::WorkspaceChanged(ws));
        }
        true
    }

    fn remove_from_layout(&mut self, ws: WorkspaceId, t: TerminalId) {
        let Some(wk) = self.workspaces.get_mut(&ws) else {
            return;
        };
        let Some(idx) = wk
            .tabs
            .iter()
            .position(|tab| tab.layout.terminals().contains(&t))
        else {
            return;
        };
        let tab = &mut wk.tabs[idx];
        let order = tab.layout.terminals();
        match tab.layout.remove(t) {
            Removal::Removed => {
                if tab.focused == t {
                    let pos = order.iter().position(|x| *x == t).unwrap_or(0);
                    tab.focused = if pos > 0 {
                        order[pos - 1]
                    } else {
                        tab.layout.terminals()[0]
                    };
                }
            }
            Removal::WasLast => {
                wk.tabs.remove(idx);
                if idx < wk.active_tab {
                    wk.active_tab -= 1;
                }
                wk.active_tab = wk.active_tab.min(wk.tabs.len().saturating_sub(1));
            }
            Removal::NotFound => {}
        }
    }

    /// Ends every terminal, closes every shown window and records the sessions.
    pub fn quit_all(&mut self, now_unix: UnixSeconds) -> Vec<Effect> {
        checked!(self, {
            let mut fx = Vec::new();
            let ids: Vec<TerminalId> = self.terminals.keys().copied().collect();
            for t in &ids {
                if let Some(info) = self.terminals.remove(t) {
                    self.record_closed(info, now_unix, true);
                    fx.push(Effect::KillTerminal(*t));
                }
            }
            if !ids.is_empty() {
                fx.push(Effect::PersistRecentlyClosed);
            }
            fx.extend(
                self.workspaces
                    .values()
                    .filter_map(|wk| wk.shown_in)
                    .map(Effect::CloseWindow),
            );
            self.workspaces.clear();
            self.detached.clear();
            fx.push(Effect::ServerMayExit);
            fx
        })
    }

    /// Starts a new tab in a closed session's folder and forgets the record.
    /// With a `launch` (the client's resolved profile) it starts that in the
    /// record's folder, not the profile's; without, the shell. With `rerun`
    /// and a recorded command, also types it at the first prompt, but only
    /// when the launch runs a shell: a profile command records no command
    /// and runs no integration.
    pub fn reopen_closed(
        &mut self,
        ws: WorkspaceId,
        session: SessionId,
        rerun: bool,
        launch: Option<Launch>,
    ) -> Vec<Effect> {
        checked!(self, {
            if !self.workspaces.contains_key(&ws) {
                return Vec::new();
            }
            let Some(rec) = self.recently.take(session) else {
                return Vec::new();
            };
            let launch = launch.unwrap_or_default();
            let runs_shell = launch.command.is_empty();
            let mut fx = self.new_tab_with(ws, rec.cwd, launch);
            if rerun
                && runs_shell
                && let Some(text) = rec.last_command
                && let Some(id) = fx.iter().find_map(|e| match e {
                    Effect::SpawnTerminal { id, .. } => Some(*id),
                    _ => None,
                })
            {
                fx.push(Effect::TypeAtFirstPrompt { id, text });
            }
            fx.push(Effect::PersistRecentlyClosed);
            fx
        })
    }

    /// Sets a terminal's title; unknown terminals are ignored.
    pub fn set_title(&mut self, t: TerminalId, title: String) {
        checked!(self, {
            if let Some(info) = self.terminals.get_mut(&t) {
                info.title = title;
            }
        });
    }

    /// Sets (or, with `None`, clears) the agent detected in terminal `t`;
    /// unknown terminals are ignored.
    pub fn set_detected_agent(&mut self, t: TerminalId, agent: Option<AgentInfo>) {
        checked!(self, {
            if let Some(info) = self.terminals.get_mut(&t) {
                info.detected = agent;
            }
        });
    }

    /// Sets the detected agent's own title for terminal `t`; ignored when no
    /// agent is detected there.
    pub fn set_agent_title(&mut self, t: TerminalId, title: String) {
        checked!(self, {
            if let Some(a) = self.terminals.get_mut(&t).and_then(|i| i.detected.as_mut()) {
                a.title = Some(title);
            }
        });
    }

    /// Sets the detected agent's session id for terminal `t`; ignored when no
    /// agent is detected there.
    pub fn set_agent_session(&mut self, t: TerminalId, session: AgentSessionId) {
        checked!(self, {
            if let Some(a) = self.terminals.get_mut(&t).and_then(|i| i.detected.as_mut()) {
                a.session = Some(session);
            }
        });
    }

    /// Sets a terminal's working folder as reported by its shell (OSC 7);
    /// unknown terminals are ignored. Returns whether the folder changed
    /// (the same reported path again is `false`).
    pub fn set_cwd(&mut self, t: TerminalId, cwd: String) -> bool {
        checked!(self, {
            let Some(info) = self.terminals.get_mut(&t) else {
                return false;
            };
            let changed = !matches!(&info.cwd, Cwd::Reported(p) if *p == cwd);
            info.cwd = Cwd::Reported(cwd);
            changed
        })
    }

    /// Stores a terminal's resolved context. `None` for an unknown terminal or an unchanged context.
    ///
    /// The change is `first` when there was no previous context and `repo_changed` when the repo differs. It
    /// carries an `offer` (the new git context) only when the terminal moved into another repo, is not a
    /// workspace's scratch terminal, is not alone in its workspace (a move it could not make is never offered;
    /// see [`Model::move_terminal_to_workspace`]), and its workspace is not already that repo's.
    pub fn set_context(&mut self, t: TerminalId, ctx: TerminalContext) -> Option<ContextChange> {
        checked!(self, {
            let info = self.terminals.get_mut(&t)?;
            if info.context.as_ref() == Some(&ctx) {
                return None;
            }
            let first = info.context.is_none();
            let old_repo = info
                .context
                .as_ref()
                .and_then(|p| p.git.as_ref())
                .map(|g| &g.repo);
            let new_repo = ctx.git.as_ref().map(|g| &g.repo);
            let repo_changed = old_repo != new_repo;
            // A scratch terminal is in no tab, so it has no holder and is never offered a move.
            let holder = self.workspaces.values().find(|wk| {
                wk.tabs
                    .iter()
                    .any(|tab| tab.layout.terminals().contains(&t))
            });
            let movable = holder.is_some_and(|wk| !workspaces::alone_in(wk, t));
            let holder_repo: Option<&RepoId> = holder.and_then(|wk| wk.repo.as_ref());
            let offer = match &ctx.git {
                Some(git)
                    if !first && repo_changed && movable && holder_repo != Some(&git.repo) =>
                {
                    Some(git.clone())
                }
                _ => None,
            };
            info.context = Some(ctx);
            Some(ContextChange {
                first,
                repo_changed,
                offer,
            })
        })
    }

    /// Records a folder seen from outside the shell, unless the shell has
    /// reported one. Returns whether the terminal's folder changed.
    pub fn observe_cwd(&mut self, t: TerminalId, cwd: String) -> bool {
        checked!(self, {
            let Some(info) = self.terminals.get_mut(&t) else {
                return false;
            };
            if info.cwd.is_reported() || info.cwd.path() == Some(cwd.as_str()) {
                return false;
            }
            info.cwd = Cwd::Observed(cwd);
            true
        })
    }

    /// Sets or clears a tab's custom title.
    pub fn rename_tab(
        &mut self,
        ws: WorkspaceId,
        tab: TabId,
        title: Option<String>,
    ) -> Vec<Effect> {
        checked!(self, {
            let Some(tab) = self
                .workspaces
                .get_mut(&ws)
                .and_then(|wk| wk.tabs.iter_mut().find(|t| t.id == tab))
            else {
                return Vec::new();
            };
            tab.custom_title = title;
            vec![Effect::WorkspaceChanged(ws)]
        })
    }

    /// Sets the ratio of the split separating terminals `a` and `b` in tab
    /// `tab` (their lowest common split), clamped to 0.05..=0.95. Unknown
    /// ids, `a == b`, terminals outside the tab, or a NaN ratio change
    /// nothing.
    pub fn set_ratio(
        &mut self,
        ws: WorkspaceId,
        tab: TabId,
        a: TerminalId,
        b: TerminalId,
        ratio: f32,
    ) -> Vec<Effect> {
        checked!(self, {
            if ratio.is_nan() || a == b {
                return Vec::new();
            }
            let Some(tab) = self
                .workspaces
                .get_mut(&ws)
                .and_then(|wk| wk.tabs.iter_mut().find(|t| t.id == tab))
            else {
                return Vec::new();
            };
            let terms = tab.layout.terminals();
            if !terms.contains(&a) || !terms.contains(&b) {
                return Vec::new();
            }
            tab.layout.set_ratio_at(a, b, ratio);
            vec![Effect::WorkspaceChanged(ws)]
        })
    }

    /// Focuses terminal `t`, activating its tab.
    pub fn focus(&mut self, ws: WorkspaceId, t: TerminalId) -> Vec<Effect> {
        checked!(self, {
            let Some(wk) = self.workspaces.get_mut(&ws) else {
                return Vec::new();
            };
            let Some(idx) = wk
                .tabs
                .iter()
                .position(|tab| tab.layout.terminals().contains(&t))
            else {
                return Vec::new();
            };
            wk.tabs[idx].focused = t;
            wk.active_tab = idx;
            vec![Effect::WorkspaceChanged(ws)]
        })
    }

    /// Activates the tab at `index`; out of range is a no-op.
    pub fn select_tab(&mut self, ws: WorkspaceId, index: usize) -> Vec<Effect> {
        checked!(self, {
            match self.workspaces.get_mut(&ws) {
                Some(wk) if index < wk.tabs.len() => {
                    wk.active_tab = index;
                    vec![Effect::WorkspaceChanged(ws)]
                }
                _ => Vec::new(),
            }
        })
    }

    /// Moves a tab; the active tab stays the same tab. Out of range is a no-op.
    pub fn move_tab(&mut self, ws: WorkspaceId, from: usize, to: usize) -> Vec<Effect> {
        checked!(self, {
            let Some(wk) = self.workspaces.get_mut(&ws) else {
                return Vec::new();
            };
            if from >= wk.tabs.len() || to >= wk.tabs.len() {
                return Vec::new();
            }
            let active = wk.tabs[wk.active_tab].id;
            let tab = wk.tabs.remove(from);
            wk.tabs.insert(to, tab);
            wk.active_tab = wk.tabs.iter().position(|t| t.id == active).unwrap_or(0);
            vec![Effect::WorkspaceChanged(ws)]
        })
    }

    /// How many workspaces are detached (shown in no window).
    #[must_use]
    pub fn detached_count(&self) -> usize {
        self.detached.len()
    }

    /// Whether the server may exit: no live terminals and no clients.
    #[must_use]
    pub fn should_exit(&self, connected_clients: usize) -> bool {
        self.terminals.is_empty() && connected_clients == 0
    }

    /// A workspace by id.
    #[must_use]
    pub fn workspace(&self, id: WorkspaceId) -> Option<&Workspace> {
        self.workspaces.get(&id)
    }

    /// A terminal by id.
    #[must_use]
    pub fn terminal(&self, id: TerminalId) -> Option<&TerminalInfo> {
        self.terminals.get(&id)
    }

    /// Recently closed sessions, newest first.
    #[must_use]
    pub fn recently_closed(&self) -> &[SessionRecord] {
        self.recently.items()
    }
}

#[cfg(test)]
pub(super) mod test_support {
    use super::*;
    use crate::command::{MarkKind, ShellMark};
    use crate::context::{Branch, GitContext};

    pub fn w(n: u64) -> WindowId {
        WindowId::from(n)
    }

    pub fn spawned(fx: &[Effect]) -> Vec<TerminalId> {
        fx.iter()
            .filter_map(|e| match e {
                Effect::SpawnTerminal { id, .. } => Some(*id),
                _ => None,
            })
            .collect()
    }

    /// Two windows (two workspaces); the first gets a second tab.
    pub fn two_windows() -> (Model, WorkspaceId, WorkspaceId) {
        let mut m = Model::new(vec![]);
        let (a, _) = m.attach_window(w(1)).unwrap();
        let (b, _) = m.attach_window(w(2)).unwrap();
        m.new_tab(a, None);
        (m, a, b)
    }

    /// A context in the git repo at `repo` (its id is `<repo>/.git`, its name the last path segment).
    pub fn ctx(repo: &str) -> TerminalContext {
        TerminalContext {
            git: Some(GitContext {
                repo: RepoId::new(format!("{repo}/.git")),
                repo_name: repo.rsplit('/').next().unwrap_or(repo).to_owned(),
                worktree: Some(repo.to_owned()),
                branch: Branch::Named("main".to_owned()),
            }),
        }
    }

    pub fn first_terminal(m: &Model, ws: WorkspaceId) -> TerminalId {
        m.workspace(ws).unwrap().tabs[0].layout.terminals()[0]
    }

    /// Arms `t` with nonce `n` and starts `text` running (trusted).
    pub fn run_command(m: &mut Model, t: TerminalId, text: &str) {
        m.arm_shell_integration(t, "n".into());
        let mut out = Vec::new();
        for kind in [
            MarkKind::PromptStart,
            MarkKind::CommandLine(text.into()),
            MarkKind::CommandStart,
        ] {
            let mark = ShellMark {
                kind,
                nonce: Some("n".into()),
            };
            m.shell_mark(t, mark, &mut out);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::test_support::{first_terminal, spawned, w};
    use super::*;
    use crate::layout::SplitDir;

    const NONE: [Effect; 0] = [];

    #[test]
    fn first_attach_creates_workspace_1_with_one_tab() {
        let mut m = Model::new(vec![]);
        let (ws, fx) = m.attach_window(w(1)).unwrap();
        assert_eq!(spawned(&fx).len(), 1);
        let wk = m.workspace(ws).unwrap();
        assert!(wk.name.contains('-'), "{}", wk.name);
        assert_eq!(wk.tabs.len(), 1);
        assert_eq!(wk.shown_in, Some(w(1)));
        assert!(fx.contains(&Effect::WorkspaceChanged(ws)));
    }

    #[test]
    fn detach_then_attach_reuses_workspace() {
        let mut m = Model::new(vec![]);
        let (ws, _) = m.attach_window(w(1)).unwrap();
        m.detach_window(w(1), UnixSeconds(110));
        assert_eq!(m.workspace(ws).unwrap().shown_in, None);
        assert_eq!(m.workspace(ws).unwrap().detached_at, Some(UnixSeconds(110)));
        let (again, fx) = m.attach_window(w(2)).unwrap();
        assert_eq!(again, ws);
        assert_eq!(spawned(&fx).len(), 0);
        assert_eq!(m.workspace(ws).unwrap().shown_in, Some(w(2)));
        assert_eq!(m.workspace(ws).unwrap().detached_at, None);
    }

    #[test]
    fn two_attaches_never_share_a_workspace() {
        let mut m = Model::new(vec![]);
        let (a, _) = m.attach_window(w(1)).unwrap();
        let (b, _) = m.attach_window(w(2)).unwrap();
        assert_ne!(a, b);
        assert_eq!(m.workspace(a).unwrap().shown_in, Some(w(1)));
        assert_eq!(m.workspace(b).unwrap().shown_in, Some(w(2)));
        assert_ne!(m.workspace(a).unwrap().name, m.workspace(b).unwrap().name);
    }

    #[test]
    fn attach_prefers_most_recently_detached() {
        let mut m = Model::new(vec![]);
        let (a, _) = m.attach_window(w(1)).unwrap();
        let (b, _) = m.attach_window(w(2)).unwrap();
        m.detach_window(w(2), UnixSeconds(50));
        m.detach_window(w(1), UnixSeconds(50)); // same second: later detach wins
        assert_eq!(m.attach_window(w(3)).unwrap().0, a);
        assert_eq!(m.attach_window(w(4)).unwrap().0, b);
    }

    #[test]
    fn new_workspaces_get_generated_unique_names() {
        let mut m = Model::new(vec![]);
        let names: Vec<String> = (1..=3)
            .map(|i| {
                let (ws, _) = m.attach_window(w(i)).unwrap();
                m.workspace(ws).unwrap().name.clone()
            })
            .collect();
        for n in &names {
            let (adj, noun) = n.split_once('-').expect("two words");
            assert!(
                adj.bytes()
                    .chain(noun.bytes())
                    .all(|b| b.is_ascii_lowercase()),
                "{n}"
            );
        }
        assert_ne!(names[0], names[1]);
        assert_ne!(names[1], names[2]);
        assert_ne!(names[0], names[2]);
    }

    #[test]
    fn close_terminal_records_session_and_persists() {
        let mut m = Model::new(vec![]);
        let (ws, _) = m.attach_window(w(1)).unwrap();
        m.new_tab(ws, Some("/home/x".into()));
        let t = m.workspace(ws).unwrap().tabs[1].layout.terminals()[0];
        m.set_title(t, "vim".into());
        let fx = m.close_terminal(t, UnixSeconds(77));
        assert!(fx.contains(&Effect::KillTerminal(t)));
        assert!(fx.contains(&Effect::PersistRecentlyClosed));
        let r = &m.recently_closed()[0];
        assert_eq!(r.cwd.as_deref(), Some("/home/x"));
        assert_eq!(r.title, "vim");
        assert_eq!(r.closed_at_unix, UnixSeconds(77));
        assert!(m.terminal(t).is_none());
        assert_eq!(m.workspace(ws).unwrap().tabs.len(), 1);
    }

    #[test]
    fn closing_last_terminal_closes_window_and_removes_workspace() {
        let mut m = Model::new(vec![]);
        let (ws, _) = m.attach_window(w(1)).unwrap();
        let t = first_terminal(&m, ws);
        let fx = m.close_terminal(t, UnixSeconds(2));
        assert!(fx.contains(&Effect::CloseWindow(w(1))));
        assert!(fx.contains(&Effect::ServerMayExit));
        assert!(m.workspace(ws).is_none());
    }

    #[test]
    fn closing_terminal_in_detached_workspace_does_not_close_a_window() {
        let mut m = Model::new(vec![]);
        let (ws, _) = m.attach_window(w(1)).unwrap();
        m.detach_window(w(1), UnixSeconds(2));
        let t = first_terminal(&m, ws);
        let fx = m.terminal_exited(t, UnixSeconds(3));
        assert!(!fx.iter().any(|e| matches!(e, Effect::CloseWindow(_))));
        assert!(!fx.iter().any(|e| matches!(e, Effect::KillTerminal(_))));
        assert!(m.workspace(ws).is_none());
        assert_ne!(m.attach_window(w(2)).unwrap().0, ws);
    }

    #[test]
    fn split_uses_the_fallback_only_when_the_target_has_no_cwd() {
        let mut m = Model::new(vec![]);
        let (ws, _) = m.attach_window(w(1)).unwrap();
        let t = first_terminal(&m, ws);
        let fx = m.split(ws, t, SplitDir::Right, Some("/proc-says".into()));
        assert!(matches!(
            &fx[0],
            Effect::SpawnTerminal { cwd: Some(c), .. } if c == "/proc-says"
        ));
        m.set_cwd(t, "/srv".into());
        let fx = m.split(ws, t, SplitDir::Down, Some("/proc-says".into()));
        assert!(matches!(
            &fx[0],
            Effect::SpawnTerminal { cwd: Some(c), .. } if c == "/srv"
        ));
    }

    #[test]
    fn observed_cwd_never_replaces_a_reported_one() {
        let mut m = Model::new(vec![]);
        let (ws, _) = m.attach_window(w(1)).unwrap();
        let t = first_terminal(&m, ws);
        assert!(m.observe_cwd(t, "/a".into()));
        assert!(!m.observe_cwd(t, "/a".into()));
        m.set_cwd(t, "/srv".into());
        assert!(!m.observe_cwd(t, "/b".into()));
        assert_eq!(m.terminal(t).unwrap().cwd, Cwd::Reported("/srv".into()));
    }

    #[test]
    fn split_prefers_reported_then_live_then_spawn_folder() {
        let spawn_cwd = |m: &mut Model, ws, cwd: Option<String>| spawned(&m.new_tab(ws, cwd))[0];
        let mut m = Model::new(vec![]);
        let (ws, _) = m.attach_window(w(1)).unwrap();
        let split_cwd = |m: &mut Model, t, live: Option<&str>| {
            let fx = m.split(ws, t, SplitDir::Right, live.map(str::to_owned));
            match &fx[0] {
                Effect::SpawnTerminal { cwd, .. } => cwd.clone(),
                other => panic!("unexpected {other:?}"),
            }
        };
        let reported = spawn_cwd(&mut m, ws, Some("/spawn".into()));
        m.set_cwd(reported, "/reported".into());
        assert_eq!(
            split_cwd(&mut m, reported, Some("/live")).as_deref(),
            Some("/reported")
        );
        let observed = spawn_cwd(&mut m, ws, Some("/spawn".into()));
        assert_eq!(
            split_cwd(&mut m, observed, Some("/live")).as_deref(),
            Some("/live")
        );
        let stale = spawn_cwd(&mut m, ws, Some("/spawn".into()));
        assert_eq!(split_cwd(&mut m, stale, None).as_deref(), Some("/spawn"));
    }

    #[test]
    fn closed_record_keeps_the_last_observed_cwd() {
        let mut m = Model::new(vec![]);
        let (ws, _) = m.attach_window(w(1)).unwrap();
        let t = spawned(&m.new_tab(ws, Some("/a".into())))[0];
        assert!(m.observe_cwd(t, "/b".into()));
        m.terminal_exited(t, UnixSeconds(5));
        assert_eq!(m.recently_closed()[0].cwd.as_deref(), Some("/b"));
    }

    #[test]
    fn split_refuses_beyond_max_depth() {
        let mut m = Model::new(vec![]);
        let (ws, _) = m.attach_window(w(1)).unwrap();
        let mut t = first_terminal(&m, ws);
        // Always splitting the newest pane nests one level deeper each time.
        for _ in 0..MAX_SPLIT_DEPTH {
            t = spawned(&m.split(ws, t, SplitDir::Down, None))[0];
        }
        let before = m.workspace(ws).unwrap().tabs[0].layout.clone();
        assert_eq!(m.split(ws, t, SplitDir::Right, None), NONE);
        assert_eq!(m.workspace(ws).unwrap().tabs[0].layout, before);
        // A shallower pane can still be split.
        let root = first_terminal(&m, ws);
        assert_eq!(spawned(&m.split(ws, root, SplitDir::Right, None)).len(), 1);
    }

    #[test]
    fn split_inherits_cwd() {
        let mut m = Model::new(vec![]);
        let (ws, _) = m.attach_window(w(1)).unwrap();
        let t = first_terminal(&m, ws);
        m.set_cwd(t, "/srv".into());
        let fx = m.split(ws, t, SplitDir::Right, None);
        let new = spawned(&fx)[0];
        assert!(matches!(
            &fx[0],
            Effect::SpawnTerminal { cwd: Some(c), .. } if c == "/srv"
        ));
        assert_eq!(m.terminal(new).unwrap().cwd.path(), Some("/srv"));
        let tab = &m.workspace(ws).unwrap().tabs[0];
        assert_eq!(tab.layout.terminals(), [t, new]);
        assert_eq!(tab.focused, new);
    }

    #[test]
    fn split_unknown_target_is_noop() {
        let mut m = Model::new(vec![]);
        let (ws, _) = m.attach_window(w(1)).unwrap();
        assert_eq!(
            m.split(ws, TerminalId::from(999), SplitDir::Down, None),
            NONE
        );
    }

    #[test]
    fn focus_after_close_goes_to_previous_in_reading_order() {
        let mut m = Model::new(vec![]);
        let (ws, _) = m.attach_window(w(1)).unwrap();
        let a = first_terminal(&m, ws);
        let b = spawned(&m.split(ws, a, SplitDir::Right, None))[0];
        let c = spawned(&m.split(ws, b, SplitDir::Right, None))[0];
        m.close_terminal(c, UnixSeconds(2));
        assert_eq!(m.workspace(ws).unwrap().tabs[0].focused, b);
        m.focus(ws, a);
        m.close_terminal(a, UnixSeconds(3));
        assert_eq!(
            m.workspace(ws).unwrap().tabs[0].focused,
            b,
            "first when none before"
        );
    }

    #[test]
    fn closing_unfocused_terminal_keeps_focus() {
        let mut m = Model::new(vec![]);
        let (ws, _) = m.attach_window(w(1)).unwrap();
        let a = first_terminal(&m, ws);
        let b = spawned(&m.split(ws, a, SplitDir::Right, None))[0];
        m.close_terminal(a, UnixSeconds(2));
        assert_eq!(m.workspace(ws).unwrap().tabs[0].focused, b);
    }

    #[test]
    fn closing_tab_adjusts_active_tab() {
        let mut m = Model::new(vec![]);
        let (ws, _) = m.attach_window(w(1)).unwrap();
        m.new_tab(ws, None);
        m.new_tab(ws, None);
        assert_eq!(m.workspace(ws).unwrap().active_tab, 2);
        let tab = m.workspace(ws).unwrap().tabs[2].id;
        let fx = m.close_tab(ws, tab, UnixSeconds(5));
        assert!(fx.contains(&Effect::WorkspaceChanged(ws)));
        assert_eq!(m.workspace(ws).unwrap().active_tab, 1);
        let first = m.workspace(ws).unwrap().tabs[0].id;
        let keep = m.workspace(ws).unwrap().tabs[1].id;
        m.close_tab(ws, first, UnixSeconds(6));
        assert_eq!(
            m.workspace(ws).unwrap().tabs[m.workspace(ws).unwrap().active_tab].id,
            keep
        );
    }

    #[test]
    fn close_tab_closes_every_terminal_in_it() {
        let mut m = Model::new(vec![]);
        let (ws, _) = m.attach_window(w(1)).unwrap();
        m.new_tab(ws, None);
        let tab = m.workspace(ws).unwrap().tabs[1].clone();
        let t = tab.layout.terminals()[0];
        let n = spawned(&m.split(ws, t, SplitDir::Down, None))[0];
        let fx = m.close_tab(ws, tab.id, UnixSeconds(9));
        assert!(fx.contains(&Effect::KillTerminal(t)));
        assert!(fx.contains(&Effect::KillTerminal(n)));
        assert_eq!(
            fx.iter()
                .filter(|e| **e == Effect::PersistRecentlyClosed)
                .count(),
            1
        );
        assert_eq!(m.recently_closed().len(), 2);
        assert_eq!(m.workspace(ws).unwrap().tabs.len(), 1);
    }

    #[test]
    fn quit_all_kills_every_terminal_and_records_sessions() {
        let mut m = Model::new(vec![]);
        let (ws, _) = m.attach_window(w(1)).unwrap();
        m.new_tab(ws, None);
        let (_ws2, _) = m.attach_window(w(2)).unwrap();
        let fx = m.quit_all(UnixSeconds(50));
        let kills = fx
            .iter()
            .filter(|e| matches!(e, Effect::KillTerminal(_)))
            .count();
        assert_eq!(kills, 3);
        assert_eq!(m.recently_closed().len(), 3);
        assert_eq!(
            fx.iter()
                .filter(|e| **e == Effect::PersistRecentlyClosed)
                .count(),
            1
        );
        assert!(fx.contains(&Effect::CloseWindow(w(1))));
        assert!(fx.contains(&Effect::CloseWindow(w(2))));
        assert_eq!(fx.last(), Some(&Effect::ServerMayExit));
        assert!(m.should_exit(0));
    }

    #[test]
    fn reopen_closed_spawns_in_cwd_and_removes_record() {
        let mut m = Model::new(vec![]);
        let (ws, _) = m.attach_window(w(1)).unwrap();
        m.new_tab(ws, Some("/proj".into()));
        let t = m.workspace(ws).unwrap().tabs[1].layout.terminals()[0];
        m.close_terminal(t, UnixSeconds(2));
        let sid = m.recently_closed()[0].id;
        let fx = m.reopen_closed(ws, sid, false, None);
        assert!(matches!(
            &fx[0],
            Effect::SpawnTerminal { cwd: Some(c), .. } if c == "/proj"
        ));
        assert!(fx.contains(&Effect::PersistRecentlyClosed));
        assert_eq!(m.recently_closed().len(), 0);
        assert_eq!(m.workspace(ws).unwrap().tabs.len(), 2);
        assert_eq!(m.reopen_closed(ws, sid, false, None), NONE);
    }

    #[test]
    fn recently_closed_caps_at_50() {
        let mut m = Model::new(vec![]);
        let (ws, _) = m.attach_window(w(1)).unwrap();
        for i in 0..60 {
            m.new_tab(ws, None);
            let t = m.workspace(ws).unwrap().tabs[1].layout.terminals()[0];
            m.close_terminal(t, UnixSeconds(i));
        }
        assert_eq!(m.recently_closed().len(), 50);
        assert_eq!(m.recently_closed()[0].closed_at_unix, UnixSeconds(59));
    }

    #[test]
    fn new_ids_start_past_loaded_sessions() {
        let loaded = SessionRecord {
            id: SessionId::from(7),
            cwd: None,
            title: String::new(),
            closed_at_unix: UnixSeconds(0),
            last_command: None,
            agent: None,
            profile: None,
        };
        let mut m = Model::new(vec![loaded]);
        let (ws, _) = m.attach_window(w(1)).unwrap();
        m.new_tab(ws, None);
        let t = m.workspace(ws).unwrap().tabs[1].layout.terminals()[0];
        m.close_terminal(t, UnixSeconds(2));
        let ids: Vec<u64> = m.recently_closed().iter().map(|r| r.id.get()).collect();
        assert_eq!(ids.len(), 2);
        assert!(ids[0] > 7, "{ids:?}");
    }

    fn loaded(id: u64, closed_at_unix: u64) -> SessionRecord {
        SessionRecord {
            id: SessionId::from(id),
            cwd: None,
            title: String::new(),
            closed_at_unix: UnixSeconds(closed_at_unix),
            last_command: None,
            agent: None,
            profile: None,
        }
    }

    #[test]
    fn a_loaded_id_at_the_limit_is_dropped_and_ids_stay_unique() {
        use crate::ids::ID_LIMIT;
        let bad = [u64::MAX, u64::MAX - 1, ID_LIMIT + 1, ID_LIMIT];
        let mut recs: Vec<SessionRecord> = bad.iter().map(|&i| loaded(i, 5)).collect();
        recs.push(loaded(ID_LIMIT - 1, 4));
        let mut m = Model::new(recs);
        let ids: Vec<u64> = m.recently_closed().iter().map(|r| r.id.get()).collect();
        assert_eq!(ids, [ID_LIMIT - 1]);
        let (ws, _) = m.attach_window(w(1)).unwrap();
        m.new_tab(ws, None);
        let t = m.workspace(ws).unwrap().tabs[1].layout.terminals()[0];
        m.close_terminal(t, UnixSeconds(2));
        let ids: Vec<u64> = m.recently_closed().iter().map(|r| r.id.get()).collect();
        assert_eq!(ids.len(), 2);
        assert!(ids[0] >= ID_LIMIT, "{ids:?}");
        assert!(!ids[1..].contains(&ids[0]), "{ids:?}");
    }

    #[test]
    fn duplicate_loaded_ids_keep_the_newest() {
        let mut recs = vec![loaded(9, 100), loaded(9, 50)];
        recs.extend((1..=50).map(|i| loaded(i, 40)));
        let mut m = Model::new(recs);
        let kept = m.recently_closed();
        assert_eq!(kept.len(), 50, "duplicate dropped before the cap cut");
        assert_eq!(
            (kept[0].id.get(), kept[0].closed_at_unix),
            (9, UnixSeconds(100))
        );
        assert_eq!(kept.iter().filter(|r| r.id.get() == 9).count(), 1);
        let (ws, _) = m.attach_window(w(1)).unwrap();
        m.new_tab(ws, None);
        let t = m.workspace(ws).unwrap().tabs[1].layout.terminals()[0];
        m.close_terminal(t, UnixSeconds(2));
        let ids: Vec<u64> = m.recently_closed().iter().map(|r| r.id.get()).collect();
        let fresh = ids[0];
        assert!(fresh > 50, "{fresh}");
        assert_eq!(ids.iter().filter(|&&i| i == fresh).count(), 1);
    }

    #[test]
    fn detached_count_follows_detach_and_reattach() {
        let mut m = Model::new(vec![]);
        let (a, _) = m.attach_window(w(1)).unwrap();
        let (b, _) = m.attach_window(w(2)).unwrap();
        assert_eq!(m.detached_count(), 0);
        m.detach_window(w(1), UnixSeconds(2));
        m.detach_window(w(2), UnixSeconds(3));
        assert_eq!(m.detached_count(), 2);
        let (again, _) = m.attach_window(w(3)).unwrap();
        assert_eq!(again, b, "the most recently detached");
        assert_eq!(m.detached_count(), 1);
        assert_ne!(a, b);
    }

    #[test]
    fn should_exit_only_when_no_terminals_and_no_clients() {
        let mut m = Model::new(vec![]);
        assert!(m.should_exit(0));
        assert!(!m.should_exit(1));
        let (ws, _) = m.attach_window(w(1)).unwrap();
        assert!(!m.should_exit(0));
        let t = first_terminal(&m, ws);
        m.close_terminal(t, UnixSeconds(2));
        assert!(m.should_exit(0));
        assert!(!m.should_exit(2));
    }

    #[test]
    fn rename_tab_sets_custom_title() {
        let mut m = Model::new(vec![]);
        let (ws, _) = m.attach_window(w(1)).unwrap();
        let tab = m.workspace(ws).unwrap().tabs[0].id;
        let fx = m.rename_tab(ws, tab, Some("build".into()));
        assert_eq!(fx, [Effect::WorkspaceChanged(ws)]);
        assert_eq!(
            m.workspace(ws).unwrap().tabs[0].custom_title.as_deref(),
            Some("build")
        );
        m.rename_tab(ws, tab, None);
        assert_eq!(m.workspace(ws).unwrap().tabs[0].custom_title, None);
        assert_eq!(m.rename_tab(ws, TabId::from(999), None), NONE);
    }

    fn root_ratio(m: &Model, ws: WorkspaceId) -> f32 {
        match &m.workspace(ws).unwrap().tabs[0].layout {
            Layout::Split { ratio, .. } => *ratio,
            Layout::Leaf(_) => panic!("expected a split"),
        }
    }

    #[test]
    fn set_ratio_updates_layout_and_emits_change() {
        let mut m = Model::new(vec![]);
        let (ws, _) = m.attach_window(w(1)).unwrap();
        let t1 = first_terminal(&m, ws);
        let t2 = spawned(&m.split(ws, t1, SplitDir::Right, None))[0];
        let tab = m.workspace(ws).unwrap().tabs[0].id;

        let fx = m.set_ratio(ws, tab, t1, t2, 0.3);
        assert_eq!(fx, [Effect::WorkspaceChanged(ws)]);
        assert!((root_ratio(&m, ws) - 0.3).abs() < 1e-6);
        // Clamped like every split ratio.
        m.set_ratio(ws, tab, t2, t1, 2.0);
        assert!((root_ratio(&m, ws) - 0.95).abs() < 1e-6);

        // Nothing changes for bad input.
        assert_eq!(m.set_ratio(ws, tab, t1, t2, f32::NAN), NONE);
        assert_eq!(m.set_ratio(ws, tab, t1, t1, 0.5), NONE);
        assert_eq!(m.set_ratio(ws, TabId::from(999), t1, t2, 0.5), NONE);
        assert_eq!(m.set_ratio(WorkspaceId::from(999), tab, t1, t2, 0.5), NONE);
        assert_eq!(m.set_ratio(ws, tab, t1, TerminalId::from(999), 0.5), NONE);
        assert!((root_ratio(&m, ws) - 0.95).abs() < 1e-6);
    }

    #[test]
    fn select_tab_and_move_tab_respect_bounds() {
        let mut m = Model::new(vec![]);
        let (ws, _) = m.attach_window(w(1)).unwrap();
        m.new_tab(ws, None);
        m.new_tab(ws, None);
        let ids: Vec<TabId> = m.workspace(ws).unwrap().tabs.iter().map(|t| t.id).collect();
        assert_eq!(m.select_tab(ws, 3), NONE);
        assert_eq!(m.select_tab(ws, 0), [Effect::WorkspaceChanged(ws)]);
        assert_eq!(m.workspace(ws).unwrap().active_tab, 0);
        assert_eq!(m.move_tab(ws, 0, 3), NONE);
        assert_eq!(m.move_tab(ws, 5, 0), NONE);
        assert_eq!(m.move_tab(ws, 0, 2), [Effect::WorkspaceChanged(ws)]);
        let now: Vec<TabId> = m.workspace(ws).unwrap().tabs.iter().map(|t| t.id).collect();
        assert_eq!(now, [ids[1], ids[2], ids[0]]);
        assert_eq!(
            m.workspace(ws).unwrap().active_tab,
            2,
            "active tab moves with it"
        );
    }

    #[test]
    fn focus_selects_tab_and_terminal() {
        let mut m = Model::new(vec![]);
        let (ws, _) = m.attach_window(w(1)).unwrap();
        let a = first_terminal(&m, ws);
        m.new_tab(ws, None);
        assert_eq!(m.focus(ws, a), [Effect::WorkspaceChanged(ws)]);
        assert_eq!(m.workspace(ws).unwrap().active_tab, 0);
        assert_eq!(m.focus(ws, TerminalId::from(999)), NONE);
    }

    #[test]
    fn unknown_ids_produce_no_effects() {
        let mut m = Model::new(vec![]);
        let ghost = WorkspaceId::from(99);
        assert_eq!(m.new_tab(ghost, None), NONE);
        assert_eq!(m.close_terminal(TerminalId::from(5), UnixSeconds(1)), NONE);
        assert_eq!(m.close_tab(ghost, TabId::from(1), UnixSeconds(1)), NONE);
        let (_, _) = m.attach_window(w(1)).unwrap();
        let before = format!("{m:?}");
        m.detach_window(w(9), UnixSeconds(1));
        assert_eq!(format!("{m:?}"), before);
    }

    #[test]
    fn new_tab_with_carries_the_launch() {
        let mut m = Model::new(vec![]);
        let (ws, _) = m.attach_window(w(1)).unwrap();
        let launch = Launch {
            command: vec!["claude".into()],
            agent: Some(crate::agent::AdapterId::new("claude-code").expect("adapter id")),
            ..Launch::default()
        };
        let fx = m.new_tab_with(ws, None, launch.clone());
        let id = spawned(&fx)[0];
        assert!(matches!(
            &fx[0],
            Effect::SpawnTerminal { launch: l, .. } if *l == launch
        ));
        assert_eq!(
            m.terminal(id)
                .unwrap()
                .agent
                .as_ref()
                .map(crate::agent::AdapterId::as_str),
            Some("claude-code")
        );
    }

    #[test]
    fn split_with_uses_the_given_cwd() {
        let mut m = Model::new(vec![]);
        let (ws, _) = m.attach_window(w(1)).unwrap();
        let t = first_terminal(&m, ws);
        m.set_cwd(t, "/srv".into());
        let fx = m.split_with(
            ws,
            t,
            SplitDir::Right,
            Some("/fixed".into()),
            Launch::default(),
        );
        assert!(matches!(
            &fx[0],
            Effect::SpawnTerminal { cwd: Some(c), .. } if c == "/fixed"
        ));
    }

    fn git(repo: &str, worktree: &str, branch: &str) -> TerminalContext {
        use crate::context::{Branch, GitContext, RepoId};
        TerminalContext {
            git: Some(GitContext {
                repo: RepoId::new(format!("{repo}/.git")),
                repo_name: repo.rsplit('/').next().unwrap_or(repo).to_owned(),
                worktree: Some(worktree.to_owned()),
                branch: Branch::Named(branch.to_owned()),
            }),
        }
    }

    fn one_terminal() -> (Model, TerminalId) {
        let mut m = Model::new(vec![]);
        let (ws, _) = m.attach_window(w(1)).unwrap();
        let t = first_terminal(&m, ws);
        (m, t)
    }

    #[test]
    fn set_cwd_reports_change() {
        let (mut m, t) = one_terminal();
        assert!(m.set_cwd(t, "/a".into()));
        assert!(!m.set_cwd(t, "/a".into()));
        assert!(m.set_cwd(t, "/b".into()));
        assert!(!m.set_cwd(TerminalId::from(999), "/b".into()));
    }

    #[test]
    fn first_context_is_first_and_never_offers() {
        let (mut m, t) = one_terminal();
        let ch = m.set_context(t, git("/r/a", "/r/a", "main"));
        assert!(matches!(
            ch,
            Some(ContextChange {
                first: true,
                offer: None,
                ..
            })
        ));
        assert_eq!(
            m.terminal(t).unwrap().context,
            Some(git("/r/a", "/r/a", "main"))
        );
    }

    #[test]
    fn same_context_again_is_no_change() {
        let (mut m, t) = one_terminal();
        m.set_context(t, git("/r/a", "/r/a", "main"));
        assert_eq!(m.set_context(t, git("/r/a", "/r/a", "main")), None);
    }

    #[test]
    fn branch_change_is_a_change_without_offer() {
        let (mut m, t) = one_terminal();
        m.set_context(t, git("/r/a", "/r/a", "main"));
        let ch = m.set_context(t, git("/r/a", "/r/a", "dev")).unwrap();
        assert!(!ch.first && !ch.repo_changed);
        assert_eq!(ch.offer, None);
    }

    #[test]
    fn worktree_change_in_same_repo_never_offers() {
        let (mut m, t) = one_terminal();
        m.set_context(t, git("/r/a", "/r/a", "main"));
        let ch = m.set_context(t, git("/r/a", "/r/a-wt", "main")).unwrap();
        assert!(!ch.repo_changed);
        assert_eq!(ch.offer, None);
    }

    /// [`one_terminal`] with that terminal split, so it can move out.
    fn split_terminal() -> (Model, TerminalId) {
        let (mut m, t) = one_terminal();
        let ws = m.workspaces.keys().copied().next().unwrap();
        m.split(ws, t, SplitDir::Down, None);
        (m, t)
    }

    #[test]
    fn cd_into_another_repo_offers_once() {
        let (mut m, t) = split_terminal();
        m.set_context(t, git("/r/a", "/r/a", "main"));
        let ch = m.set_context(t, git("/r/b", "/r/b", "main")).unwrap();
        assert!(ch.repo_changed);
        assert_eq!(ch.offer, git("/r/b", "/r/b", "main").git);
        let ch = m.set_context(t, git("/r/b", "/r/b", "dev")).unwrap();
        assert_eq!(ch.offer, None);
        let ch = m.set_context(t, git("/r/a", "/r/a", "main")).unwrap();
        assert_eq!(ch.offer, git("/r/a", "/r/a", "main").git);
    }

    #[test]
    fn a_terminal_alone_in_its_workspace_never_gets_an_offer() {
        // Its move would be refused: it is its workspace's only terminal.
        let (mut m, t) = one_terminal();
        let ws = m.workspaces.keys().copied().next().unwrap();
        m.set_context(t, git("/r/a", "/r/a", "main"));
        let ch = m.set_context(t, git("/r/b", "/r/b", "main")).unwrap();
        assert!(ch.repo_changed);
        assert_eq!(ch.offer, None);
        // A scratch terminal does not count: the terminal is still alone.
        m.toggle_scratch(ws, None);
        let ch = m.set_context(t, git("/r/c", "/r/c", "main")).unwrap();
        assert_eq!(ch.offer, None);
        assert!(
            m.move_terminal_to_workspace(t, WorkspaceDest::New, UnixSeconds(1))
                .is_none()
        );
        // Alone in its tab beside another tab: it can move, so it is offered.
        m.new_tab(ws, None);
        let ch = m.set_context(t, git("/r/a", "/r/a", "main")).unwrap();
        assert_eq!(ch.offer, git("/r/a", "/r/a", "main").git);
    }

    #[test]
    fn leaving_a_repo_does_not_offer() {
        let (mut m, t) = one_terminal();
        m.set_context(t, git("/r/a", "/r/a", "main"));
        let ch = m.set_context(t, TerminalContext::default()).unwrap();
        assert!(ch.repo_changed);
        assert_eq!(ch.offer, None);
    }

    #[test]
    fn scratch_terminals_never_get_offers() {
        let (mut m, t) = one_terminal();
        let ws = m.workspaces.keys().copied().next().unwrap();
        let _ = t;
        let fx = m.toggle_scratch(ws, None);
        let s = spawned(&fx)[0];
        m.set_context(s, git("/r/a", "/r/a", "main"));
        let ch = m.set_context(s, git("/r/b", "/r/b", "main")).unwrap();
        assert!(ch.repo_changed);
        assert_eq!(ch.offer, None);
    }

    #[test]
    fn unknown_terminal_is_ignored() {
        let mut m = Model::new(vec![]);
        assert_eq!(
            m.set_context(TerminalId::from(42), git("/r/a", "/r/a", "main")),
            None
        );
    }
}
