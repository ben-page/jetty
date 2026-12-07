//! Launches and command tracking: profile launches from clients, what a new
//! terminal runs (the shell with integration, or a profile's command), shell
//! marks turned into command events, re-run at a reopened shell's first
//! prompt, and the notice for a launched command that fails at once.

use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use jetty_core::{CommandEvent, Effect, Launch, ShellMark, TerminalId, WindowId, WorkspaceId};
use jetty_protocol::{LaunchCwd, LaunchPlace, LaunchSpec, ServerMsg};
use jetty_pty::{PtyError, SpawnSpec, prepare_shell, wrap_in_shell};

use super::Router;

/// A launched command that exits non-zero sooner than this gets a notice.
const QUICK_EXIT: Duration = Duration::from_secs(2);

/// A command to type at a reopened shell's first prompt.
pub(super) struct PendingInput {
    text: String,
    deadline: Instant,
}

/// Unix time in milliseconds.
fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

/// The model's launch for a client's resolved profile. The folder is chosen
/// separately ([`Router::launch_cwd`]).
pub(super) fn launch_of(spec: &LaunchSpec) -> Launch {
    Launch {
        command: spec.command.clone(),
        env: spec.env.clone(),
        shell_integration: Some(spec.shell_integration),
        profile: Some(spec.profile.clone()).filter(|p| !p.is_empty()),
        agent: spec.agent.clone(),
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

/// `d` for people: whole seconds as `5 s`, anything else as `200 ms`.
fn human(d: Duration) -> String {
    if d.subsec_millis() == 0 && d.as_secs() > 0 {
        format!("{} s", d.as_secs())
    } else {
        format!("{} ms", d.as_millis())
    }
}

impl Router {
    /// `ClientMsg::Launch` from client `w` (showing `ws`): a new tab, or a
    /// split of a terminal `w` owns.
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

    /// The folder a launch starts in: another terminal's (any window's;
    /// only its folder is read), a path the client resolved, or the default.
    fn launch_cwd(&self, cwd: &LaunchCwd) -> Option<String> {
        match cwd {
            LaunchCwd::FromTerminal(t) => self.known_cwd((*t).into()),
            LaunchCwd::Path(p) => Some(p.clone()),
            _ => None,
        }
    }

    /// The spec that starts `shell` for `launch`: the profile's environment
    /// first, then the integration variables (and, with `inject`, the argv
    /// or environment rewrite that loads the script), so a profile cannot
    /// override them; `TERM`/`COLORTERM` come last, in the spawner.
    pub(super) fn shell_spec(
        &self,
        shell: &[String],
        cwd: Option<&str>,
        launch: &Launch,
        nonce: Option<&str>,
    ) -> SpawnSpec {
        let mut spec = self.base_spec(shell.to_vec(), cwd);
        spec.env.clone_from(&launch.env);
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
    /// as a login shell (so its `PATH` applies), with the profile's
    /// environment and no integration. Remembered for the quick-exit notice.
    pub(super) fn spawn_command(
        &mut self,
        id: TerminalId,
        cwd: Option<&str>,
        launch: &Launch,
    ) -> Result<(), PtyError> {
        let mut spec = self.base_spec(wrap_in_shell(&self.shell, &launch.command), cwd);
        spec.env.clone_from(&launch.env);
        let handle = self.spawn_with(id, spec)?;
        self.terms.insert(id, handle);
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
        self.model.shell_mark(t, mark, now_ms(), &mut events);
        for ev in &events {
            self.on_command_event(t, ev);
        }
    }

    /// The single place command events land. The agent plan hooks its
    /// status engine here. For now a prompt fires a pending re-run.
    pub(super) fn on_command_event(&mut self, t: TerminalId, ev: &CommandEvent) {
        if let CommandEvent::Prompt { .. } = ev
            && let Some(p) = self.pending_input.remove(&t)
            && Instant::now() < p.deadline
            && let Some(h) = self.terms.get(&t)
        {
            let bracketed = h.state().lock().modes().bracketed_paste;
            h.write(jetty_core::rerun_input(&p.text, bracketed));
        }
    }

    /// `Effect::TypeAtFirstPrompt`: waits for terminal `id`'s first prompt.
    /// Nothing waits for a terminal that failed to start.
    pub(super) fn type_at_first_prompt(&mut self, id: TerminalId, text: String) {
        if !self.terms.contains_key(&id) {
            return;
        }
        let deadline = Instant::now() + self.rerun_prompt_timeout;
        self.pending_input
            .insert(id, PendingInput { text, deadline });
    }

    /// The earliest re-run deadline, if any.
    pub(super) fn next_rerun_deadline(&self) -> Option<Instant> {
        self.pending_input.values().map(|p| p.deadline).min()
    }

    /// Drops re-runs whose shell showed no prompt in time, telling the
    /// window that holds each terminal.
    pub(super) fn expire_reruns(&mut self) {
        let now = Instant::now();
        let due: Vec<TerminalId> = self
            .pending_input
            .iter()
            .filter(|(_, p)| now >= p.deadline)
            .map(|(t, _)| *t)
            .collect();
        for t in due {
            let Some(p) = self.pending_input.remove(&t) else {
                continue;
            };
            tracing::info!(terminal = t.get(), "re-run dropped: no prompt");
            let text = format!(
                "Did not re-run `{}`: the shell showed no prompt within {} \
                 (is shell integration off?)",
                p.text,
                human(self.rerun_prompt_timeout),
            );
            self.notify_holder(t, text);
        }
    }

    /// Terminal `t` ended with `code`: a launched command that failed right
    /// after starting is reported to the window holding it, which keeps a
    /// shell if `t` was its workspace's last tab terminal; any pending
    /// re-run is dropped. Call before the model forgets `t`.
    pub(super) fn terminal_ended(&mut self, t: TerminalId, code: Option<i32>) {
        self.pending_input.remove(&t);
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
            .clients
            .values()
            .find(|c| c.terms.contains(&t))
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
        self.started.remove(&t);
    }

    /// Sends a notice to the window whose workspace holds terminal `t`
    /// (each window is its own client process), through
    /// [`send`](Self::send) so a client over its queue budget is dropped.
    fn notify_holder(&mut self, t: TerminalId, text: String) {
        let holder = self
            .clients
            .iter()
            .find(|(_, c)| c.terms.contains(&t))
            .map(|(w, _)| *w);
        if let Some(w) = holder {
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
        assert_eq!(l.agent.as_deref(), Some("claude-code"));
        assert_eq!(l.shell_integration, Some(false));
        assert_eq!(l.profile, None, "an empty profile name is none");
        spec.profile = "Shell".into();
        assert_eq!(launch_of(&spec).profile.as_deref(), Some("Shell"));
    }

    #[test]
    fn timeouts_read_as_people_write_them() {
        assert_eq!(human(Duration::from_secs(5)), "5 s");
        assert_eq!(human(Duration::from_millis(200)), "200 ms");
        assert_eq!(human(Duration::from_millis(1500)), "1500 ms");
    }
}
