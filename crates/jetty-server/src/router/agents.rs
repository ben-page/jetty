//! Agents in the router: the agent host's events applied (detection, titles,
//! agent sessions, the activity feed per window, consent requests), facts
//! reported to the host, and the launch plan for a profile's agent.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, OnceLock};

use crossbeam_channel::Sender;
use jetty_agents::{AgentCmd, AgentEvent, AgentService, AgentSink};
use jetty_core::agent::{
    AdapterId, ConsentChoiceCore, GlobalIntegration, LaunchPlan, LaunchRequest,
};
use jetty_core::{ActivityEntryId, ActivityLimits, ActivityLog, AgentInfo, TerminalId, WindowId};
use jetty_protocol::{
    ActivityEntryView, ConsentChoice, ConsentView, MAX_ACTIVITY_ENTRIES, MAX_ACTIVITY_OUTPUT,
    MAX_CONSENT_TEXT, MAX_TITLE, ServerMsg,
};

use super::{Router, RouterMsg};
use crate::view::activity_entry_view;

/// The agent host's [`AgentSink`] into the server: a handle bound to the
/// router's inbox when the server starts. Create it before the agent host,
/// give the host a clone and put one in
/// [`ServerConfig::agent_events`](crate::ServerConfig::agent_events).
/// Sending never blocks (the inbox is unbounded). Events before the server
/// starts, or after it has stopped, are dropped: the host only speaks of
/// terminals the router told it about.
#[derive(Clone, Default)]
pub struct AgentEvents(Arc<OnceLock<Sender<RouterMsg>>>);

impl AgentEvents {
    /// Binds the handle to the router's inbox. A handle binds once; a second
    /// server given the same handle is not bound (logged).
    pub(crate) fn bind(&self, tx: Sender<RouterMsg>) {
        if self.0.set(tx).is_err() {
            tracing::warn!("agent events already bound to another server; not rebound");
        }
    }
}

impl AgentSink for AgentEvents {
    fn event(&self, ev: AgentEvent) {
        if let Some(tx) = self.0.get() {
            let _ = tx.send(RouterMsg::Agent(ev));
        }
    }
}

/// An [`AgentService`] that does nothing: no agent features (the agent host
/// could not start, or a test does not need it).
#[derive(Clone, Copy, Debug, Default)]
pub struct NoAgents;

impl AgentService for NoAgents {
    fn send(&self, _cmd: AgentCmd) {}

    fn launch_plan(&self, _adapter: &AdapterId, _req: &LaunchRequest) -> Option<LaunchPlan> {
        None
    }
}

/// A consent request for a terminal no window holds, kept until one does.
struct HeldConsent {
    terminal: TerminalId,
    adapter: AdapterId,
    view: ConsentView,
}

/// What the router keeps for the agent host and the activity feed.
pub(super) struct Agents {
    service: Arc<dyn AgentService>,
    /// Every terminal's `JETTY_HOOK_SOCKET`; empty when there is none.
    hook_socket: String,
    /// Terminals the host was told started and not yet told ended.
    started: HashSet<TerminalId>,
    /// Each terminal's activity log, from its first activity event.
    logs: HashMap<TerminalId, ActivityLog>,
    /// Consent requests waiting for a window, at most one per adapter.
    held: Vec<HeldConsent>,
    /// The foreground pid last reported per terminal.
    foreground: HashMap<TerminalId, Option<u32>>,
    /// The status app last reported per terminal.
    apps: HashMap<TerminalId, String>,
}

impl Agents {
    /// The router's agent state, talking to `service`.
    pub(super) fn new(service: Arc<dyn AgentService>, hook_socket: Option<String>) -> Self {
        Self {
            service,
            hook_socket: hook_socket.unwrap_or_default(),
            started: HashSet::new(),
            logs: HashMap::new(),
            held: Vec::new(),
            foreground: HashMap::new(),
            apps: HashMap::new(),
        }
    }

    /// One poll sample of terminal `t`'s foreground process: reported to the
    /// host on the first sample and on every change.
    pub(super) fn foreground(&mut self, t: TerminalId, pid: Option<u32>) {
        if self.foreground.insert(t, pid) != Some(pid) {
            self.service.send(AgentCmd::Foreground { terminal: t, pid });
        }
    }

    /// Terminal `t`'s status app (`StatusEngine::app`) now: reported when one
    /// first appears or changes, and as empty when it goes.
    pub(super) fn status_app(&mut self, t: TerminalId, app: Option<&str>) {
        let app = match (self.apps.get(&t), app) {
            (Some(old), Some(new)) if old == new => return,
            (None, None) => return,
            (_, Some(new)) => {
                self.apps.insert(t, new.to_owned());
                new.to_owned()
            }
            (Some(_), None) => {
                self.apps.remove(&t);
                String::new()
            }
        };
        self.service.send(AgentCmd::StatusApp { terminal: t, app });
    }
}

/// `s` cut to at most [`MAX_TITLE`] characters, as tab titles are.
fn capped(mut s: String) -> String {
    if let Some((i, _)) = s.char_indices().nth(MAX_TITLE) {
        s.truncate(i);
    }
    s
}

/// `s` cut to at most `max` bytes on a character boundary; true if it cut.
fn cut_bytes(s: &mut String, max: usize) -> bool {
    if s.len() <= max {
        return false;
    }
    s.truncate(s.floor_char_boundary(max));
    true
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
            self.agents.hook_socket.clone(),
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
        if let Some(plan) = self.agents.service.launch_plan(adapter, &req) {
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
        self.agents.started.insert(t);
        self.agents.service.send(AgentCmd::TerminalStarted {
            terminal: t,
            cwd: cwd.map(str::to_owned),
            profile_adapter,
        });
    }

    /// Terminal `t` ended or was closed: the host is told once, and its
    /// activity, held consent and samples go.
    pub(super) fn agent_terminal_gone(&mut self, t: TerminalId) {
        let a = &mut self.agents;
        if a.started.remove(&t) {
            a.service.send(AgentCmd::TerminalEnded { terminal: t });
        }
        a.logs.remove(&t);
        a.foreground.remove(&t);
        a.apps.remove(&t);
        a.held.retain(|h| h.terminal != t);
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
            AgentEvent::Activity { terminal, event } => {
                if !self.terms.contains_key(&terminal) {
                    return;
                }
                let log = self
                    .agents
                    .logs
                    .entry(terminal)
                    .or_insert_with(|| ActivityLog::new(ActivityLimits::default()));
                let Some(entry) = log
                    .apply(event)
                    .and_then(|id| log.get(id))
                    .map(activity_entry_view)
                else {
                    return;
                };
                if let Some(w) = self.holder_of(terminal) {
                    self.send_activity(w, terminal, false, vec![entry]);
                }
            }
            AgentEvent::ActivityReset { terminal } => {
                let Some(log) = self.agents.logs.get_mut(&terminal) else {
                    return;
                };
                log.reset();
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
            self.agents.held.retain(|h| h.adapter != adapter);
            self.agents.held.push(HeldConsent {
                terminal: t,
                adapter,
                view,
            });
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
            let entries: Vec<ActivityEntryView> = self
                .agents
                .logs
                .get(&t)
                .map_or_default(|log| log.entries().map(activity_entry_view).collect());
            let mut chunks = entries.chunks(MAX_ACTIVITY_ENTRIES);
            let first = chunks.next().unwrap_or_default().to_vec();
            self.send_activity(w, t, true, first);
            for chunk in chunks {
                self.send_activity(w, t, false, chunk.to_vec());
            }
            while let Some(i) = self.agents.held.iter().position(|h| h.terminal == t) {
                let held = self.agents.held.swap_remove(i);
                self.send(w, ServerMsg::ConsentRequest(held.view));
            }
        }
    }

    /// `ClientMsg::ActivityOutput`: the kept output of `entry`, answered only
    /// for a terminal `w`'s workspace holds (empty for an entry not kept).
    pub(super) fn activity_output(&mut self, w: WindowId, t: TerminalId, entry: u64) {
        if self.owned(w, t).is_none() {
            return;
        }
        let (mut text, mut truncated) = self
            .agents
            .logs
            .get(&t)
            .and_then(|log| log.get(ActivityEntryId(entry)))
            .map_or_default(|e| (e.output.clone(), e.output_truncated));
        truncated |= cut_bytes(&mut text, MAX_ACTIVITY_OUTPUT);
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
        self.agents
            .service
            .send(AgentCmd::Consent { adapter, choice });
    }
}
