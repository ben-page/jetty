//! Launches and command tracking: profile launches from clients, what a new
//! terminal runs (the shell with integration, or a profile's command), shell
//! marks turned into command events (a prompt readies a pending re-run,
//! `rerun.rs`), and the notice for a launched command that fails at once.

use std::sync::Arc;
use std::time::{Duration, Instant};

use jetty_core::{
    AdapterId, CommandEvent, Effect, Launch, ShellMark, StatusInput, TerminalContext, TerminalId,
    WindowId, WorkspaceId,
};
use jetty_protocol::{LaunchCwd, LaunchPlace, LaunchSpec, ServerMsg};
use jetty_pty::{PtyError, SpawnSpec, TerminalIo, prepare_shell, wrap_in_shell};

use super::rerun::RerunStep;
use super::workspaces::PendingWhat;
use super::{INITIAL_SIZE, Router};

/// A launched command that exits non-zero sooner than this gets a notice.
const QUICK_EXIT: Duration = Duration::from_secs(2);

/// The model's launch for a client's resolved profile. The folder is chosen
/// separately ([`Router::launch_cwd`]).
pub(super) fn launch_of(spec: &LaunchSpec) -> Launch {
    Launch {
        command: spec.command.clone(),
        env: spec.env.clone(),
        shell_integration: Some(spec.shell_integration),
        profile: Some(spec.profile.clone()).filter(|p| !p.is_empty()),
        agent: spec.agent.as_deref().and_then(|a| {
            AdapterId::new(a)
                .inspect_err(|_| {
                    // No terminal exists yet and the window is not in hand: the profile names the
                    // launch. It is client text, so it is capped (as a title is) before it is logged.
                    tracing::debug!(
                        profile = crate::view::wire_name(&spec.profile),
                        "launch names an invalid agent id; no launch plan"
                    );
                })
                .ok()
        }),
    }
}

/// The folder a launch on `Attach` names: only a path. `FromTerminal` is
/// ignored there (`NewWorkspace.cwd_from` says the folder) and `Default`
/// leaves the choice to it.
pub(super) fn path_of(spec: &LaunchSpec) -> Option<String> {
    match &spec.cwd {
        LaunchCwd::Path(p) => Some(p.clone()),
        _ => None,
    }
}

impl Router {
    /// Starts terminal `id`: `launch.command` if it has one, else the shell
    /// with a fresh integration nonce. If the shell cannot be started, the
    /// fallback shells are tried in order; the first that starts becomes the
    /// shell until the next settings reload, and every client gets a notice
    /// naming the `shell` setting.
    pub(super) fn spawn(
        &mut self,
        id: TerminalId,
        cwd: Option<&str>,
        launch: &Launch,
    ) -> Result<(), PtyError> {
        if !launch.command.is_empty() {
            return self.spawn_command(id, cwd, launch);
        }
        let nonce = jetty_platform::random_nonce()
            .inspect_err(|e| tracing::warn!(error = %e, "no integration nonce"))
            .ok();
        let spec = self.shell_spec(id, &self.shell, cwd, launch, nonce.as_deref());
        let first = match self.spawn_with(id, spec) {
            Ok(handle) => {
                self.terms.insert(id, handle);
                self.arm(id, nonce);
                return Ok(());
            }
            Err(e) => e,
        };
        while let Some(shell) = self.fallback_shells.pop_front() {
            let spec = self.shell_spec(id, &shell, cwd, launch, nonce.as_deref());
            match self.spawn_with(id, spec) {
                Ok(handle) => {
                    tracing::warn!(bad = ?self.shell, using = ?shell, error = %first, "shell fell back");
                    let text = format!(
                        "Could not start the shell {} ({first}); using {} instead. \
                         Check the `shell` setting in config.toml.",
                        self.shell.join(" "),
                        shell.join(" "),
                    );
                    self.shell = shell;
                    self.broadcast(&ServerMsg::Notice { text });
                    self.terms.insert(id, handle);
                    self.arm(id, nonce);
                    return Ok(());
                }
                Err(e) => tracing::debug!(shell = ?shell, error = %e, "fallback shell failed"),
            }
        }
        Err(first)
    }

    /// A spec running `shell` in `cwd` at the initial size.
    fn base_spec(&self, shell: Vec<String>, cwd: Option<&str>) -> SpawnSpec {
        SpawnSpec {
            shell,
            cwd: cwd.map(str::to_owned),
            cols: INITIAL_SIZE.0,
            rows: INITIAL_SIZE.1,
            scrollback: self.scrollback,
            kitty_keyboard: self.kitty_keyboard,
            ..SpawnSpec::default()
        }
    }

    /// Starts `spec` for terminal `id`; if a remembered folder is gone,
    /// starts it with no folder instead, which is the home folder.
    fn spawn_with(&self, id: TerminalId, spec: SpawnSpec) -> Result<Box<dyn TerminalIo>, PtyError> {
        let retry = spec.cwd.is_some().then(|| SpawnSpec {
            cwd: None,
            ..spec.clone()
        });
        match (self.spawner.spawn(id, spec, Arc::clone(&self.sink)), retry) {
            (Err(e), Some(retry)) => {
                tracing::debug!(terminal = id.get(), error = %e, "retrying without cwd");
                self.spawner.spawn(id, retry, Arc::clone(&self.sink))
            }
            (r, _) => r,
        }
    }

    /// `ClientMsg::Launch` from client `w` (showing `ws`): a new tab (with
    /// auto workspace per repo on, placed by its folder's repo), or a split
    /// of a terminal `w` owns.
    pub(super) fn launch(
        &mut self,
        w: WindowId,
        ws: WorkspaceId,
        spec: &LaunchSpec,
        place: &LaunchPlace,
    ) -> Vec<Effect> {
        let cwd = self.launch_cwd(&spec.cwd);
        let launch = launch_of(spec);
        match place {
            LaunchPlace::NewTab if self.auto_on(w) => {
                let known = self.known_context(&spec.cwd, cwd.as_deref());
                self.request_tab(w, ws, cwd, PendingWhat::Launch(launch), known);
                Vec::new()
            }
            LaunchPlace::NewTab => self.model.new_tab_with(ws, cwd, launch),
            LaunchPlace::Split { term, dir } => {
                let t = (*term).into();
                if self.owned(w, t).is_none() {
                    return Vec::new();
                }
                self.model.split_with(ws, t, (*dir).into(), cwd, launch)
            }
            // A place from a newer protocol.
            _ => Vec::new(),
        }
    }

    /// The folder of a new workspace's first tab (`AttachTo::NewWorkspace`,
    /// on `Attach` or `SwitchWorkspace`): the profile's path, else like New
    /// Tab, `cwd_from`'s folder (any terminal's folder may be read, even
    /// another window's).
    pub(super) fn new_workspace_cwd(
        &self,
        launch: Option<&LaunchSpec>,
        cwd_from: Option<jetty_protocol::TerminalId>,
    ) -> Option<String> {
        launch
            .and_then(path_of)
            .or_else(|| cwd_from.and_then(|t| self.known_cwd(t.into())))
    }

    /// Shows a new workspace in `w` for `AttachTo::NewWorkspace` (`create`
    /// asks the model for it), then names it `name` as a rename would
    /// (trimmed and cut; blank or `None` keeps the generated name), in the
    /// same step: no view goes out with the generated name. The model's
    /// answer, with the rename's effects added.
    pub(super) fn new_named_workspace(
        &mut self,
        name: Option<&str>,
        create: impl FnOnce(&mut jetty_core::Model) -> Option<(WorkspaceId, Vec<Effect>)>,
    ) -> Option<(WorkspaceId, Vec<Effect>)> {
        let (ws, mut fx) = create(&mut self.model)?;
        if let Some(name) = name {
            for e in self.model.rename_workspace(ws, name.to_owned()) {
                if !fx.contains(&e) {
                    fx.push(e);
                }
            }
        }
        Some((ws, fx))
    }

    /// The context a launch's folder is known to have: that of the terminal
    /// it takes its folder from (`cwd` is that terminal's known folder,
    /// [`launch_cwd`](Self::launch_cwd)), when it has a folder and a context.
    fn known_context(&self, from: &LaunchCwd, cwd: Option<&str>) -> Option<TerminalContext> {
        let LaunchCwd::FromTerminal(src) = from else {
            return None;
        };
        cwd?;
        self.model
            .terminal((*src).into())
            .and_then(|i| i.context.clone())
    }

    /// The folder a launch starts in: another terminal's (any window's;
    /// only its folder is read), a path the client resolved, or the default.
    fn launch_cwd(&self, cwd: &LaunchCwd) -> Option<String> {
        match cwd {
            LaunchCwd::FromTerminal(t) => self.known_cwd((*t).into()),
            LaunchCwd::Path(p) => Some(p.clone()),
            _ => None,
        }
    }

    /// The spec that starts `shell` for terminal `id`'s `launch`: the
    /// profile's environment first, then the terminal's own variables
    /// ([`terminal_env`](Self::terminal_env)) and the integration variables
    /// (and, with `inject`, the argv or environment rewrite that loads the
    /// script), so a profile cannot override them; `TERM`/`COLORTERM` come
    /// last, in the spawner. A shell gets no agent launch plan.
    pub(super) fn shell_spec(
        &self,
        id: TerminalId,
        shell: &[String],
        cwd: Option<&str>,
        launch: &Launch,
        nonce: Option<&str>,
    ) -> SpawnSpec {
        let mut spec = self.base_spec(shell.to_vec(), cwd);
        spec.env.clone_from(&launch.env);
        self.terminal_env(id, &mut spec.env);
        let inject = launch.shell_integration.unwrap_or(self.shell_integration);
        prepare_shell(
            &mut spec,
            self.integration_dir.as_ref(),
            nonce,
            inject,
            &|k| std::env::var(k).ok(),
        );
        spec
    }

    /// Starts `launch.command` for terminal `id`, through the user's shell
    /// as a login shell (so its `PATH` applies), with no integration. The
    /// command first gets the launch plan of the agent the launch names
    /// ([`agent_launch`](Self::agent_launch)), before the wrap; the
    /// environment is the profile's, then the plan's, then the terminal's own
    /// variables. Remembered for the quick-exit notice, and as a program in
    /// the foreground for its status and busy flag whatever its pid.
    pub(super) fn spawn_command(
        &mut self,
        id: TerminalId,
        cwd: Option<&str>,
        launch: &Launch,
    ) -> Result<(), PtyError> {
        let mut argv = launch.command.clone();
        let mut env = launch.env.clone();
        self.agent_launch(id, launch.agent.as_ref(), &mut argv, &mut env);
        self.terminal_env(id, &mut env);
        let mut spec = self.base_spec(wrap_in_shell(&self.shell, &argv), cwd);
        spec.env = env;
        let handle = self.spawn_with(id, spec)?;
        self.terms.insert(id, handle);
        self.status.mark_command(id);
        let command = launch.command.join(" ");
        let label = match &launch.profile {
            Some(p) => format!("`{command}` (profile {p})"),
            None => format!("`{command}`"),
        };
        self.started.insert(id, (Instant::now(), label));
        Ok(())
    }

    /// Arms terminal `id`'s command tracking with the nonce its shell got.
    pub(super) fn arm(&mut self, id: TerminalId, nonce: Option<String>) {
        if let Some(n) = nonce {
            self.model.arm_shell_integration(id, n);
        }
    }

    /// A shell mark from terminal `t`, through the model to
    /// [`on_command_event`](Self::on_command_event).
    pub(super) fn shell_mark(&mut self, t: TerminalId, mark: ShellMark) {
        let mut events = Vec::new();
        self.model.shell_mark(t, mark, &mut events);
        for ev in &events {
            self.on_command_event(t, ev);
        }
    }

    /// The single place command events land. Every event feeds `t`'s status
    /// (trusted or not: a status only labels, it never runs anything); a
    /// prompt asks for the terminal's context again (a command may have
    /// switched branches) and readies a pending re-run.
    pub(super) fn on_command_event(&mut self, t: TerminalId, ev: &CommandEvent) {
        self.status_input(t, StatusInput::Command(ev.clone()));
        let CommandEvent::Prompt = ev else {
            return;
        };
        self.context.refresh(t);
        let Some(p) = self.pending_input.get_mut(&t) else {
            return;
        };
        match p.prompt(Instant::now()) {
            RerunStep::Drop => self.drop_rerun(t),
            _ => self.service_reruns(),
        }
    }

    /// Terminal `t` ended with `code`: a launched command that failed right
    /// after starting is reported to the window holding it, which keeps a
    /// shell if `t` was its workspace's last tab terminal; any pending
    /// re-run is dropped. Call before the model forgets `t`.
    pub(super) fn terminal_ended(&mut self, t: TerminalId, code: Option<i32>) {
        self.pending_input.remove(&t);
        self.links.forget(t);
        self.untrack_status(t);
        self.agent_terminal_gone(t);
        let Some((at, label)) = self.started.remove(&t) else {
            return;
        };
        if code == Some(0) || at.elapsed() >= QUICK_EXIT {
            return;
        }
        let status = code.map_or_else(
            || "unknown (killed by a signal)".to_owned(),
            |c| c.to_string(),
        );
        let text = format!(
            "{label} exited with status {status} right after starting. \
             Check its command in config.toml."
        );
        self.notify_holder(t, text);
        self.keep_workspace_open(t);
    }

    /// When `t` is the only terminal left in the tabs of the workspace a
    /// window shows, opens a shell tab in `t`'s folder first, so ending `t`
    /// does not retire the workspace and close the window that was just told
    /// why.
    fn keep_workspace_open(&mut self, t: TerminalId) {
        let Some(ws) = self
            .holder_of(t)
            .and_then(|w| self.clients.get(&w))
            .map(|c| c.workspace)
            .filter(|ws| {
                self.model.workspace(*ws).is_some_and(|wk| {
                    wk.tabs
                        .iter()
                        .flat_map(|tab| tab.layout.terminals())
                        .eq([t])
                })
            })
        else {
            return;
        };
        // Its folder as the shell reported it, else as last observed (the
        // process has ended, so the OS has none to report now).
        let cwd = self.known_cwd(t);
        let fx = self.model.new_tab(ws, cwd);
        self.apply(fx);
    }

    /// Terminal `t` is being closed on purpose: nothing about it is
    /// reported later.
    pub(super) fn forget_terminal(&mut self, t: TerminalId) {
        self.pending_input.remove(&t);
        self.links.forget(t);
        self.untrack_status(t);
        self.agent_terminal_gone(t);
        self.started.remove(&t);
    }

    /// Sends a notice to the window whose workspace holds terminal `t`
    /// (each window is its own client process), through
    /// [`send`](Self::send) so a client over its queue budget is dropped.
    pub(super) fn notify_holder(&mut self, t: TerminalId, text: String) {
        if let Some(w) = self.holder_of(t) {
            self.send(w, ServerMsg::Notice { text });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn launch_of_maps_the_spec() {
        let mut spec = LaunchSpec::default();
        spec.command = vec!["claude".into()];
        spec.env = vec![("A".into(), "1".into())];
        spec.agent = Some("claude-code".into());
        spec.shell_integration = false;
        let l = launch_of(&spec);
        assert_eq!(l.command, ["claude"]);
        assert_eq!(l.env, [("A".to_owned(), "1".to_owned())]);
        assert_eq!(l.agent.as_ref().map(AdapterId::as_str), Some("claude-code"));
        assert_eq!(l.shell_integration, Some(false));
        assert_eq!(l.profile, None, "an empty profile name is none");
        spec.profile = "Shell".into();
        assert_eq!(launch_of(&spec).profile.as_deref(), Some("Shell"));
    }

    #[test]
    fn launch_of_drops_an_agent_id_core_rejects() {
        let launch_for = |agent: &str| {
            let mut spec = LaunchSpec::default();
            spec.command = vec!["claude".into()];
            spec.agent = Some(agent.to_owned());
            launch_of(&spec)
        };
        for bad in ["", "Claude-Code", &"a".repeat(65), "claude code"] {
            let l = launch_for(bad);
            assert_eq!(l.agent, None, "{bad:?} is no agent id");
            assert_eq!(l.command, ["claude"], "the launch itself is kept");
        }
        let kept = launch_for("no-adapter-answers-to-this");
        assert_eq!(
            kept.agent.as_ref().map(AdapterId::as_str),
            Some("no-adapter-answers-to-this")
        );
        assert_eq!(launch_of(&LaunchSpec::default()).agent, None);
    }
}
