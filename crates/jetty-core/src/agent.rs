//! The agent adapter port (ADR-0004): message-shaped, owned data in and out, no I/O.
//!
//! The agent host thread owns every file read, watch and hook socket. An [`AgentMonitor`] only
//! turns [`AgentInput`]s into [`AgentOutput`]s, so a WASM shim can implement the traits later.

use std::fmt;

use crate::ids::TerminalId;

#[cfg(any(test, feature = "conformance"))]
pub mod conformance;

/// Longest [`AdapterId`], in bytes (the wire's `MAX_AGENT_ID`).
pub const MAX_ADAPTER_ID: usize = 64;
/// Longest [`AgentSessionId`] and [`ActivityKey`], in bytes.
pub const MAX_KEY_LEN: usize = 128;
/// Longest hook payload the hook client reads and hands to
/// [`AgentIntegration::reduce_hook`], in bytes.
pub const MAX_HOOK_PAYLOAD: usize = 16 * 1024 * 1024;

/// A rejected identifier.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AgentError {
    /// Not `[a-z0-9_-]{1,64}`.
    #[error("invalid adapter id")]
    InvalidAdapterId,
    /// Not 1-128 printable ASCII characters.
    #[error("invalid agent session id")]
    InvalidSessionId,
    /// Not 1-128 bytes without control characters.
    #[error("invalid activity key")]
    InvalidActivityKey,
}

macro_rules! text_id {
    ($(#[$m:meta])* $name:ident, $err:expr, $ok:expr) => {
        $(#[$m])*
        #[derive(Clone, Debug, PartialEq, Eq, Hash)]
        pub struct $name(String);

        impl $name {
            /// Validates `s`.
            ///
            /// # Errors
            /// Returns the identifier's [`AgentError`] if `s` breaks its rule.
            pub fn new(s: &str) -> Result<Self, AgentError> {
                let ok: fn(&str) -> bool = $ok;
                if ok(s) { Ok(Self(s.to_owned())) } else { Err($err) }
            }

            /// The text.
            #[must_use]
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }
    };
}

text_id!(
    /// Names an adapter: `[a-z0-9_-]{1,64}`, the rule profiles use for `agent`.
    AdapterId,
    AgentError::InvalidAdapterId,
    |s| (1..=MAX_ADAPTER_ID).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
);
text_id!(
    /// An agent's own session id: 1-128 printable ASCII characters.
    AgentSessionId,
    AgentError::InvalidSessionId,
    |s| (1..=MAX_KEY_LEN).contains(&s.len()) && s.bytes().all(|b| (0x20..=0x7e).contains(&b))
);
text_id!(
    /// Identifies one command in an agent's activity: 1-128 bytes, no control characters.
    ActivityKey,
    AgentError::InvalidActivityKey,
    |s| (1..=MAX_KEY_LEN).contains(&s.len()) && !s.chars().any(char::is_control)
);

impl AdapterId {
    /// The adapter for programs with no specific support.
    #[must_use]
    pub fn generic() -> Self {
        Self("generic".to_owned())
    }
}

/// A process in a terminal's foreground process group, as the host sampled it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ForegroundProcess {
    /// Process id.
    pub pid: u32,
    /// Executable name.
    pub name: String,
    /// Full argument vector.
    pub argv: Vec<String>,
    /// Start time in clock ticks, to tell a pid's reuse apart.
    pub start_ticks: u64,
    /// The executable's path, if known.
    pub exe: Option<String>,
    /// Those of the variables adapters name in [`AgentAdapter::process_env`] that the process
    /// has set, in that order; no other variable is ever sampled.
    pub env: Vec<(String, String)>,
}

impl ForegroundProcess {
    /// The value of environment variable `name`, if it was sampled and is set.
    #[must_use]
    pub fn env_var(&self, name: &str) -> Option<&str> {
        self.env
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }
}

/// What an adapter sees when asked whether it owns a terminal.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DetectContext {
    /// The adapter the terminal's profile named.
    pub profile_adapter: Option<AdapterId>,
    /// The foreground process: one process of the terminal's foreground group, the one an
    /// adapter recognised if any, else the group's leader.
    pub foreground: Option<ForegroundProcess>,
    /// The `app` an OSC 7501 status record reported.
    pub status_app: Option<String>,
    /// The files adapters named with [`AgentAdapter::identity_file`] for `foreground`, as
    /// (path, contents); a file that could not be read is left out.
    pub identity_files: Vec<(String, Vec<u8>)>,
    /// Whether a hook event arrived for the terminal since its shell last had the foreground.
    pub hook_seen: bool,
}

impl DetectContext {
    /// The contents of identity file `path`, if it was read.
    #[must_use]
    pub fn identity_file(&self, path: &str) -> Option<&[u8]> {
        self.identity_files
            .iter()
            .find(|(p, _)| p == path)
            .map(|(_, b)| b.as_slice())
    }
}

/// How an adapter recognised a terminal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Detection {
    /// Not this adapter's terminal.
    No,
    /// The profile named the adapter.
    ByProfile,
    /// The foreground process matched.
    ByProcess,
    /// A status record's `app` matched.
    ByStatusApp,
    /// A hook event the agent's own hooks sent from this terminal, with no process recognised
    /// (hooks come only from a local process of the user, unlike a status record).
    ByHook,
}

/// What starts a monitor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MonitorContext {
    /// The terminal monitored.
    pub terminal: TerminalId,
    /// Its working folder.
    pub cwd: Option<String>,
    /// How the adapter was chosen.
    pub detection: Detection,
    /// The foreground process at start.
    pub foreground: Option<ForegroundProcess>,
}

/// An event the host delivers to a monitor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AgentInput {
    /// The foreground process changed.
    Foreground(Option<ForegroundProcess>),
    /// The answer to [`AgentOutput::Read`].
    FileRead {
        /// The file.
        path: String,
        /// Its contents.
        bytes: Vec<u8>,
    },
    /// The file asked for does not exist.
    FileMissing {
        /// The file.
        path: String,
    },
    /// A watched file grew.
    FileAppended {
        /// The file.
        path: String,
        /// The new bytes.
        bytes: Vec<u8>,
    },
    /// A watched file was replaced or truncated.
    FileReset {
        /// The file.
        path: String,
    },
    /// A hook payload (one JSON document).
    Hook {
        /// The raw JSON.
        json: Vec<u8>,
    },
    /// A periodic wake-up.
    Tick,
}

/// A request or fact a monitor hands the host.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AgentOutput {
    /// The agent's name for this terminal.
    Title(String),
    /// The agent's session id.
    Session(AgentSessionId),
    /// An activity event.
    Activity(ActivityEvent),
    /// Clear the activity log (the transcript restarted).
    ActivityReset,
    /// Read a file once; the answer is `FileRead` or `FileMissing`.
    Read {
        /// The file.
        path: String,
        /// The most bytes wanted: a larger file answers `FileMissing` (a folder's listing loses
        /// its last names). The host applies its own cap too.
        max_bytes: usize,
    },
    /// Start watching a file, from its start.
    Watch {
        /// The file.
        path: String,
    },
    /// Stop watching a file.
    Unwatch {
        /// The file.
        path: String,
    },
}

/// A command an agent ran.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ActivityEvent {
    /// The command began.
    CommandStarted {
        /// Its key.
        key: ActivityKey,
        /// The command text.
        command: String,
        /// When, in Unix milliseconds, if known.
        at_unix_ms: Option<u64>,
    },
    /// The command ended.
    CommandFinished {
        /// Its key.
        key: ActivityKey,
        /// How it ended.
        outcome: CommandOutcome,
        /// Its output.
        output: String,
        /// When, in Unix milliseconds, if known.
        at_unix_ms: Option<u64>,
    },
}

/// How a command ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommandOutcome {
    /// Succeeded.
    Passed,
    /// Failed, with its exit status when known.
    Failed {
        /// The exit status.
        exit: Option<i32>,
    },
    /// Stopped by the user.
    Interrupted,
}

/// A request to launch an agent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LaunchRequest {
    /// The terminal it will run in.
    pub terminal: TerminalId,
    /// The profile's command line.
    pub argv: Vec<String>,
}

/// Extra arguments and environment for a launch.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LaunchPlan {
    /// Arguments to add.
    pub args: Vec<String>,
    /// Environment to add.
    pub env: Vec<(String, String)>,
}

/// The exact text a consent dialog shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GlobalIntegration {
    /// The file that would change.
    pub path: String,
    /// The text that would be added.
    pub addition: String,
}

/// The user's answer to the consent dialog, mirrored from the wire type at the server boundary.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConsentChoiceCore {
    /// Add the integration.
    Add,
    /// Ask again after the server restarts.
    NotNow,
    /// Never ask.
    Never,
}

/// Why an integration could not be applied.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum IntegrationError {
    /// The current file is not understood; it is left alone.
    #[error("cannot parse the existing settings: {0}")]
    Unparsable(String),
    /// The integration cannot be made now or the file's shape is not supported.
    #[error("unsupported: {0}")]
    Unsupported(String),
}

/// Recognises one kind of agent and starts monitors for it.
///
/// Called on the agent host thread only. Implementations must not block, do I/O, or panic on any
/// input (standards §1.3). Launching and the global integration are optional capabilities: their
/// default bodies mean the adapter has none.
pub trait AgentAdapter: Send + Sync {
    /// The adapter's id.
    fn id(&self) -> AdapterId;
    /// A name for the user.
    fn display_name(&self) -> String;
    /// Whether this adapter owns the terminal described by `cx`.
    fn detect(&self, cx: &DetectContext) -> Detection;
    /// The environment variables of a foreground process that [`detect`](Self::detect) and the
    /// monitor read (in [`ForegroundProcess::env`]). The host samples only these. Default: none.
    fn process_env(&self) -> &'static [&'static str] {
        &[]
    }
    /// A file whose contents tell whether `p` is this adapter's agent; the host reads it (when
    /// `p` is in a terminal's foreground group) and hands it to [`detect`](Self::detect) in
    /// [`DetectContext::identity_files`]. Default: none.
    fn identity_file(&self, p: &ForegroundProcess) -> Option<String> {
        let _ = p;
        None
    }
    /// Starts a monitor, with the outputs to act on first.
    fn monitor(&self, cx: MonitorContext) -> (Box<dyn AgentMonitor>, Vec<AgentOutput>);
    /// The command line that resumes `session` in a fresh shell, if the adapter knows one: a restored terminal
    /// holds it behind the re-run prompt (ADR-0034). Default: none.
    fn resume_command(&self, _session: &AgentSessionId) -> Option<Vec<String>> {
        None
    }
    /// Extra arguments and environment for launching the agent, if any.
    fn launch_plan(&self, _req: &LaunchRequest) -> Option<LaunchPlan> {
        None
    }
    /// The global change the adapter offers to make with the user's consent, if any. `Some`
    /// does not mean a change is available now: its
    /// [`global_integration`](AgentIntegration::global_integration) may answer `None` (for one,
    /// with an empty hook command) while [`reduce_hook`](AgentIntegration::reduce_hook) still
    /// works.
    fn integration(&self) -> Option<&dyn AgentIntegration> {
        None
    }
    /// The absolute folders the adapter's monitors may read and watch, each also covering what
    /// is inside it. The host reads them once at start and answers a read outside them
    /// `FileMissing` and starts no such watch (ADR-0019); the default, none, reads nothing.
    fn file_roots(&self) -> Vec<String> {
        Vec::new()
    }
}

/// An adapter's global integration: a change to the agent's own settings file, made only with
/// the user's consent, and the reduction of the hook events that change makes the agent send.
/// Called on the agent host thread, except [`reduce_hook`](Self::reduce_hook); the host reads
/// and writes the file (ADR-0019). Implementations must not block, do I/O, or panic on any
/// input.
pub trait AgentIntegration {
    /// The change it would make, if it can make one now. The same answer on every call.
    fn global_integration(&self) -> Option<GlobalIntegration>;
    /// Whether `current` (the file's bytes, or `None` if absent) already has the integration.
    fn integration_present(&self, current: Option<&[u8]>) -> bool;
    /// The file's new contents with the integration added; they have the integration
    /// ([`integration_present`](Self::integration_present)).
    ///
    /// # Errors
    /// [`IntegrationError`] when `current` cannot be safely extended.
    fn apply_integration(&self, current: Option<&[u8]>) -> Result<Vec<u8>, IntegrationError>;
    /// The event to send for one hook `payload` (the agent's raw bytes, at most
    /// [`MAX_HOOK_PAYLOAD`]): one compact JSON object with no line break, or `None` to send
    /// nothing. The hook client (`jetty-server hook <adapter-id>`, a short-lived process) calls
    /// it; the host hands the event to this adapter's monitor as [`AgentInput::Hook`].
    fn reduce_hook(&self, payload: &[u8]) -> Option<Vec<u8>>;
}

/// One terminal's agent state machine. Called on the agent host thread only; must not block, do
/// I/O, or panic on any input. Unknown or malformed input is ignored.
pub trait AgentMonitor: Send {
    /// Handles one input.
    fn handle(&mut self, input: AgentInput) -> Vec<AgentOutput>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adapter_id_validates() {
        assert!(AdapterId::new("claude-code").is_ok());
        assert!(AdapterId::new("my_agent").is_ok());
        assert!(AdapterId::new(&"a".repeat(64)).is_ok());
        assert!(AdapterId::new("").is_err());
        assert!(AdapterId::new("Claude").is_err());
        assert!(AdapterId::new(&"a".repeat(65)).is_err());
        assert!(AdapterId::new("a b").is_err());
        assert_eq!(AdapterId::generic().as_str(), "generic");
    }

    #[test]
    fn session_id_rejects_control_and_overlong() {
        assert!(AgentSessionId::new("0f3c-ab").is_ok());
        assert!(AgentSessionId::new(&"x".repeat(128)).is_ok());
        assert!(AgentSessionId::new("").is_err());
        assert!(AgentSessionId::new("a\nb").is_err());
        assert!(AgentSessionId::new("a\u{7f}").is_err());
        assert!(AgentSessionId::new("é").is_err());
        assert!(AgentSessionId::new(&"x".repeat(129)).is_err());
    }

    #[test]
    fn activity_key_rejects_control_and_overlong() {
        assert!(ActivityKey::new("toolu_01").is_ok());
        assert!(ActivityKey::new("").is_err());
        assert!(ActivityKey::new("a\u{0}b").is_err());
        assert!(ActivityKey::new(&"x".repeat(129)).is_err());
    }
}
