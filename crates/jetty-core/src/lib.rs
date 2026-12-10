//! Jetty core: pure domain. Must not depend on I/O, threads, OS, GUI or serde.
#![forbid(unsafe_code)]

mod activity;
mod agent;
mod client_state;
mod command;
mod command_line;
mod context;
mod ids;
mod layout;
mod lifecycle;
mod links;
mod model;
mod notify;
mod pacer;
mod ports;
mod saved;
mod session;
mod status;
mod text;
mod time;

pub use activity::{
    ActivityEntry, ActivityEntryId, ActivityLimits, ActivityLog, EntryState, MAX_COMMAND_CHARS,
};
pub use agent::{
    ActivityEvent, ActivityKey, AdapterId, AgentAdapter, AgentError, AgentInput, AgentIntegration,
    AgentMonitor, AgentOutput, AgentSessionId, CommandOutcome, ConsentChoiceCore, DetectContext,
    Detection, ForegroundProcess, GlobalIntegration, IntegrationError, LaunchPlan, LaunchRequest,
    MAX_HOOK_PAYLOAD, MonitorContext,
};
pub use client_state::{
    ClientState, DEFAULT_SCRATCH_HEIGHT, MAX_SCRATCH_HEIGHT, MIN_SCRATCH_HEIGHT, OverviewGrouping,
    OverviewLayout,
};
pub use command::{
    CommandEvent, CommandPhase, CommandRun, CommandState, FinishedCommand, MAX_COMMAND_LEN,
    MarkKind, ShellMark, is_valid_command_text, rerun_input,
};
pub use command_line::{editor_template_is_valid, runs_shell_command, split as split_command_line};
pub use context::{
    Branch, ContextChange, ContextFact, ContextKey, GitContext, RepoId, TerminalContext,
};
pub use ids::{IdGen, SessionId, TabId, TerminalId, WindowId, WorkspaceId};
pub use layout::{FocusDir, Layout, MAX_SPLIT_DEPTH, Rect, Removal, SplitDir, grid_dims};
pub use lifecycle::{DEFAULT_TITLE, Effect, Model, WorkspaceDest};
pub use links::{
    Base, Detected, DetectedKind, LinkTarget, RawLink, Refusal, detect as detect_link,
    resolve as resolve_link,
};
pub use model::{
    AgentInfo, Attention, Cwd, Launch, MAX_WORKSPACE_NAME, Scratch, Tab, TerminalInfo, Workspace,
};
pub use notify::{
    MAX_NOTIFY_BODY, MAX_NOTIFY_TITLE, NotifySource, Occasion, TerminalNotification, Urgency,
};
pub use pacer::PushPacer;
pub use ports::{
    ClientStateStore, ConsentState, ConsentStore, ContextProvider, ContextRetry, ContextService,
    ContextSink, ContextSpawner, LayoutStore, NewerOnce, SessionStore, StoreCause, StoreError,
};
pub use saved::{
    SavedAgent, SavedLayout, SavedPane, SavedTab, SavedTerminal, SavedWorkspace, shell_line,
};
pub use session::{AgentSessionRef, RECENTLY_CLOSED_CAP, RecentlyClosed, SessionRecord};
pub use status::{
    MAX_RECORDS, ReportState, Status, StatusEngine, StatusInput, StatusReport, StatusThresholds,
    loudest,
};
pub use text::{truncate_bytes, truncate_chars};
pub use time::UnixSeconds;

/// The contract suites for adapter crates' tests: the one public path to them.
#[cfg(any(test, feature = "conformance"))]
pub mod conformance {
    pub use crate::agent::conformance::adapter_conformance;
    pub use crate::ports::store_conformance::{
        Retention, client_state_store_conformance, consent_store_conformance,
        layout_store_conformance, session_store_conformance,
    };
}
