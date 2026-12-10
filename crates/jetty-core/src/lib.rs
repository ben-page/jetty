//! Jetty core: pure domain. Must not depend on I/O, threads, OS, GUI or serde.
#![forbid(unsafe_code)]

pub mod activity;
pub mod agent;
pub mod client_state;
pub mod command;
pub mod context;
pub mod ids;
pub mod layout;
pub mod lifecycle;
pub mod model;
pub mod notify;
pub mod pacer;
pub mod ports;
pub mod session;
pub mod status;
pub mod text;

pub use activity::{
    ActivityEntry, ActivityEntryId, ActivityLimits, ActivityLog, EntryState, MAX_COMMAND_CHARS,
};
pub use agent::{
    ActivityEvent, ActivityKey, AdapterId, AgentAdapter, AgentError, AgentInput, AgentIntegration,
    AgentMonitor, AgentOutput, AgentSessionId, CommandOutcome, ConsentChoiceCore, DetectContext,
    Detection, ForegroundProcess, GlobalIntegration, IntegrationError, LaunchPlan, LaunchRequest,
    MonitorContext,
};
pub use client_state::{
    ClientState, DEFAULT_SCRATCH_HEIGHT, MAX_SCRATCH_HEIGHT, MIN_SCRATCH_HEIGHT,
};
pub use command::{
    CommandEvent, CommandPhase, CommandRun, CommandState, FinishedCommand, MAX_COMMAND_LEN,
    MarkKind, ShellMark, is_valid_command_text, rerun_input,
};
pub use context::{
    Branch, ContextChange, ContextFact, ContextKey, GitContext, RepoId, TerminalContext,
};
pub use ids::{IdGen, SessionId, TabId, TerminalId, WindowId, WorkspaceId};
pub use layout::{FocusDir, Layout, MAX_SPLIT_DEPTH, Rect, Removal, SplitDir, grid_dims};
pub use lifecycle::{DEFAULT_TITLE, Effect, Model, WorkspaceDest};
pub use model::{
    AgentInfo, Attention, Cwd, Launch, MAX_WORKSPACE_NAME, Scratch, Tab, TerminalInfo, Workspace,
};
pub use notify::{
    MAX_NOTIFY_BODY, MAX_NOTIFY_TITLE, NotifySource, Occasion, TerminalNotification, Urgency,
};
pub use pacer::PushPacer;
pub use ports::{
    ClientStateStore, ConsentState, ConsentStore, ContextProvider, ContextRetry, ContextService,
    ContextSink, ContextSpawner, SessionStore, StoreCause, StoreError,
};
pub use session::{AgentSessionRef, RECENTLY_CLOSED_CAP, RecentlyClosed, SessionRecord};
pub use status::{
    BlockedKind, MAX_RECORDS, ReportState, Status, StatusEngine, StatusInput, StatusReport,
    StatusThresholds, loudest,
};
