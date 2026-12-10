//! What the server and the agent host say to each other.

use jetty_core::TerminalId;
use jetty_core::{
    ActivityEvent, AdapterId, AgentSessionId, ConsentChoiceCore, GlobalIntegration, LaunchPlan,
    LaunchRequest,
};

/// A fact or request the server sends the agent host.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AgentCmd {
    /// A terminal started.
    TerminalStarted {
        /// The terminal.
        terminal: TerminalId,
        /// Its working folder.
        cwd: Option<String>,
        /// The adapter its profile named.
        profile_adapter: Option<AdapterId>,
    },
    /// The terminal's foreground process changed.
    Foreground {
        /// The terminal.
        terminal: TerminalId,
        /// The foreground process group's leader.
        pid: Option<u32>,
        /// Whether that is the terminal's shell (no program to look for an agent in).
        shell: bool,
    },
    /// An OSC 7501 status record named its `app` (empty: no app any more).
    StatusApp {
        /// The terminal.
        terminal: TerminalId,
        /// The app.
        app: String,
    },
    /// The terminal ended.
    TerminalEnded {
        /// The terminal.
        terminal: TerminalId,
    },
    /// The user answered a consent dialog.
    Consent {
        /// The adapter asked about.
        adapter: AdapterId,
        /// The answer.
        choice: ConsentChoiceCore,
    },
}

/// What the agent host tells the server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AgentEvent {
    /// An adapter claimed the terminal.
    Detected {
        /// The terminal.
        terminal: TerminalId,
        /// The adapter.
        adapter: AdapterId,
        /// The adapter's name for the user.
        name: String,
    },
    /// No adapter claims the terminal any more.
    Ended {
        /// The terminal.
        terminal: TerminalId,
    },
    /// The agent's name for the terminal.
    Title {
        /// The terminal.
        terminal: TerminalId,
        /// The title.
        title: String,
    },
    /// The agent's session id.
    Session {
        /// The terminal.
        terminal: TerminalId,
        /// The agent session.
        session: AgentSessionId,
    },
    /// Commands the agent ran: what one step of the host learned for the terminal, in order
    /// (a long transcript replayed at once is one event, not one per command).
    Activity {
        /// The terminal.
        terminal: TerminalId,
        /// The events, oldest first.
        events: Vec<ActivityEvent>,
    },
    /// The terminal's activity log starts over.
    ActivityReset {
        /// The terminal.
        terminal: TerminalId,
    },
    /// Ask the user whether to add an adapter's global integration.
    ConsentNeeded {
        /// The terminal the agent was detected in.
        terminal: TerminalId,
        /// The adapter.
        adapter: AdapterId,
        /// The agent's name for the user.
        agent_name: String,
        /// The exact file and text the dialog shows.
        integration: GlobalIntegration,
    },
    /// A message for the user (a failed settings write).
    Notice(String),
}

/// Receives the host's events. Called on the agent host thread; must not block (the server's
/// impl sends on the router's unbounded channel).
pub trait AgentSink: Send + Sync {
    /// Takes one event.
    fn event(&self, ev: AgentEvent);
}

/// The agent host as the server sees it.
pub trait AgentService: Send + Sync {
    /// Queues a command for the host thread. Never blocks.
    fn send(&self, cmd: AgentCmd);
    /// The named adapter's launch plan, if any; `None` too when the adapter panics. Pure and fast:
    /// callable on the router thread.
    fn launch_plan(&self, adapter: &AdapterId, req: &LaunchRequest) -> Option<LaunchPlan>;
    /// The named adapter's command that resumes `session`, if it has one. Pure and fast: callable on the router
    /// thread. The default knows none.
    fn resume_command(&self, adapter: &AdapterId, session: &AgentSessionId) -> Option<Vec<String>> {
        let _ = (adapter, session);
        None
    }
}
