//! Agents in the router: the agent host's events applied (detection, titles,
//! agent sessions, the activity feed per window, consent requests), facts
//! reported to the host, and the launch plan for a profile's agent. The
//! state the router keeps for this is in [`state`].

mod state;

use jetty_agents::{AgentCmd, AgentEvent};
use jetty_core::agent::{AdapterId, ConsentChoiceCore, GlobalIntegration, LaunchRequest};
use jetty_core::text::truncate_chars;
use jetty_core::{AgentInfo, TerminalId, WindowId};
use jetty_protocol::{
    ActivityEntryView, ConsentChoice, ConsentView, MAX_ACTIVITY_ENTRIES, MAX_CONSENT_TEXT,
    MAX_TITLE, ServerMsg,
};

pub(super) use state::Agents;
pub use state::{AgentEvents, NoAgents};

use super::Router;

/// `s` cut to at most [`MAX_TITLE`] characters, as tab titles are.
fn capped(mut s: String) -> String {
    truncate_chars(&mut s, MAX_TITLE);
    s
}

/// A consent request on the wire; `None` when its text is over the wire's
/// caps (logged), since a client would reject the message.
fn consent_view(
    adapter: &AdapterId,
    agent_name: String,
    integration: GlobalIntegration,
) -> Option<ConsentView> {
    if integration.path.len() > MAX_CONSENT_TEXT || integration.addition.len() > MAX_CONSENT_TEXT {
        tracing::warn!(%adapter, "consent request over the wire's caps; not asked");
        return None;
    }
    let mut v = ConsentView::default();
    adapter.as_str().clone_into(&mut v.adapter);
    v.agent_name = capped(agent_name);
    v.path = integration.path;
    v.addition = integration.addition;
    Some(v)
}

impl Router {
    /// Adds the variables every terminal gets after the launch's own
    /// environment, so a profile cannot override them: `JETTY_TERMINAL_ID`
    /// and `JETTY_HOOK_SOCKET` (empty without a hook socket, so one inherited
    /// from the server's environment never leaks through).
    pub(super) fn terminal_env(&self, id: TerminalId, env: &mut Vec<(String, String)>) {
        env.push(("JETTY_TERMINAL_ID".to_owned(), id.get().to_string()));
        env.push((
            "JETTY_HOOK_SOCKET".to_owned(),
            self.agents.hook_socket().to_owned(),
        ));
    }

    /// The launch-plan hook: for a profile's command (`argv`, before the
    /// login-shell wrap) launched for `adapter`, appends the adapter's plan
    /// arguments to `argv` and its environment to `env`. No adapter, or no
    /// plan, changes nothing.
    pub(super) fn agent_launch(
        &self,
        terminal: TerminalId,
        adapter: Option<&AdapterId>,
        argv: &mut Vec<String>,
        env: &mut Vec<(String, String)>,
    ) {
        let Some(adapter) = adapter else {
            return;
        };
        let req = LaunchRequest {
            terminal,
            argv: argv.clone(),
        };
        if let Some(plan) = self.agents.launch_plan(adapter, &req) {
            argv.extend(plan.args);
            env.extend(plan.env);
        }
    }

    /// Terminal `t` started in `cwd`: the host is told, with the adapter its
    /// launch named (`TerminalInfo.agent`, if a valid adapter id).
    pub(super) fn agent_terminal_started(&mut self, t: TerminalId, cwd: Option<&str>) {
        let profile_adapter = self
            .model
            .terminal(t)
            .and_then(|i| i.agent.as_deref())
            .and_then(|a| AdapterId::new(a).ok());
        self.agents
            .started(t, cwd.map(str::to_owned), profile_adapter);
    }

    /// Terminal `t` ended or was closed: the host is told once, and its
    /// activity, held consent and samples go.
    pub(super) fn agent_terminal_gone(&mut self, t: TerminalId) {
        self.agents.forget(t);
    }

    /// Reports terminal `t`'s status app to the host if it changed.
    pub(super) fn sync_status_app(&mut self, t: TerminalId) {
        let app = self.status.app(t);
        self.agents.status_app(t, app);
    }

    /// The window whose workspace holds terminal `t` (its `Client.terms`).
    pub(super) fn holder_of(&self, t: TerminalId) -> Option<WindowId> {
        self.clients
            .iter()
            .find(|(_, c)| c.terms.contains(&t))
            .map(|(w, _)| *w)
    }

    /// Applies an event from the agent host. Events for a terminal that is
    /// no longer running are dropped.
    pub(super) fn agent_event(&mut self, ev: AgentEvent) {
        match ev {
            AgentEvent::Detected {
                terminal,
                adapter,
                name,
            } => {
                if !self.terms.contains_key(&terminal) {
                    return;
                }
                let info = AgentInfo {
                    adapter,
                    name: capped(name),
                    title: None,
                    session: None,
                };
                self.model.set_detected_agent(terminal, Some(info));
                self.status_changed(&[terminal]);
            }
            AgentEvent::Ended { terminal } => {
                if self.detected(terminal).is_some() {
                    self.model.set_detected_agent(terminal, None);
                    self.status_changed(&[terminal]);
                }
            }
            AgentEvent::Title { terminal, title } => {
                let title = capped(title);
                if self
                    .detected(terminal)
                    .is_some_and(|a| a.title.as_deref() != Some(title.as_str()))
                {
                    self.model.set_agent_title(terminal, title);
                    self.status_changed(&[terminal]);
                }
            }
            AgentEvent::Session { terminal, session } => {
                if self
                    .detected(terminal)
                    .is_some_and(|a| a.session.as_ref() != Some(&session))
                {
                    self.model.set_agent_session(terminal, session);
                    self.status_changed(&[terminal]);
                }
            }
            AgentEvent::Activity { terminal, events } => {
                if !self.terms.contains_key(&terminal) {
                    return;
                }
                // One batch of the host's, however long a replay it holds,
                // is one message: at most the entries the log keeps (R26).
                let entries = self.agents.apply_activity(terminal, events);
                if entries.is_empty() {
                    return;
                }
                if let Some(w) = self.holder_of(terminal) {
                    for chunk in entries.chunks(MAX_ACTIVITY_ENTRIES) {
                        self.send_activity(w, terminal, false, chunk.to_vec());
                    }
                }
            }
            AgentEvent::ActivityReset { terminal } => {
                if !self.agents.reset_activity(terminal) {
                    return;
                }
                if let Some(w) = self.holder_of(terminal) {
                    self.send_activity(w, terminal, true, Vec::new());
                }
            }
            AgentEvent::ConsentNeeded {
                terminal,
                adapter,
                agent_name,
                integration,
            } => self.consent_needed(terminal, adapter, agent_name, integration),
            AgentEvent::Notice(text) => self.broadcast(&ServerMsg::Notice { text }),
        }
    }

    /// The agent detected in running terminal `t`, if any.
    fn detected(&self, t: TerminalId) -> Option<&AgentInfo> {
        if !self.terms.contains_key(&t) {
            return None;
        }
        self.model.terminal(t).and_then(|i| i.detected.as_ref())
    }

    /// Asks the window holding terminal `t` whether to add `adapter`'s
    /// global integration; with no window holding `t`, the request waits for
    /// one, replacing any earlier one for the same adapter.
    fn consent_needed(
        &mut self,
        t: TerminalId,
        adapter: AdapterId,
        agent_name: String,
        integration: GlobalIntegration,
    ) {
        if !self.terms.contains_key(&t) {
            return;
        }
        let Some(view) = consent_view(&adapter, agent_name, integration) else {
            return;
        };
        if let Some(w) = self.holder_of(t) {
            self.send(w, ServerMsg::ConsentRequest(view));
        } else {
            self.agents.hold(t, adapter, view);
        }
    }

    /// One `Activity` message for terminal `t` to window `w`.
    fn send_activity(
        &mut self,
        w: WindowId,
        t: TerminalId,
        reset: bool,
        entries: Vec<ActivityEntryView>,
    ) {
        self.send(
            w,
            ServerMsg::Activity {
                term: t.into(),
                reset,
                entries,
            },
        );
    }

    /// Terminals `ts` just entered window `w`'s workspace (attach, a new
    /// terminal, a tab moved in): `w` gets each one's whole activity log
    /// (`reset: true`, in as many messages as the wire's cap needs) and the
    /// consent requests held for it.
    pub(super) fn terminals_entered(&mut self, w: WindowId, ts: &[TerminalId]) {
        for &t in ts {
            let entries = self.agents.snapshot(t);
            let mut chunks = entries.chunks(MAX_ACTIVITY_ENTRIES);
            let first = chunks.next().unwrap_or_default().to_vec();
            self.send_activity(w, t, true, first);
            for chunk in chunks {
                self.send_activity(w, t, false, chunk.to_vec());
            }
            for view in self.agents.take_held(t) {
                self.send(w, ServerMsg::ConsentRequest(view));
            }
        }
    }

    /// `ClientMsg::ActivityOutput`: the kept output of `entry`, answered only
    /// for a terminal `w`'s workspace holds (empty for an entry not kept).
    pub(super) fn activity_output(&mut self, w: WindowId, t: TerminalId, entry: u64) {
        if self.owned(w, t).is_none() {
            return;
        }
        let (text, truncated) = self.agents.output(t, entry);
        self.send(
            w,
            ServerMsg::ActivityOutput {
                term: t.into(),
                entry,
                text,
                truncated,
            },
        );
    }

    /// `ClientMsg::Consent`: the answer goes to the host. An invalid adapter
    /// id, or a choice from a newer protocol, is ignored.
    pub(super) fn consent(&self, adapter: &str, choice: ConsentChoice) {
        let Ok(adapter) = AdapterId::new(adapter) else {
            tracing::debug!("consent for an invalid adapter id ignored");
            return;
        };
        let choice = match choice {
            ConsentChoice::Add => ConsentChoiceCore::Add,
            ConsentChoice::NotNow => ConsentChoiceCore::NotNow,
            ConsentChoice::Never => ConsentChoiceCore::Never,
            _ => return,
        };
        self.agents.send(AgentCmd::Consent { adapter, choice });
    }
}
