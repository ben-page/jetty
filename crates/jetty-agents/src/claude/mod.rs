//! The Claude Code adapter.

pub(crate) mod hooks;
mod monitor;
mod pidfile;
pub(crate) mod transcript;

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use jetty_core::{
    AdapterId, AgentAdapter, AgentIntegration, AgentMonitor, AgentOutput, AgentSessionId,
    DetectContext, Detection, ForegroundProcess, GlobalIntegration, IntegrationError, LaunchPlan,
    LaunchRequest, MonitorContext,
};

/// The id of the Claude Code adapter, which is also the `app` it reports in OSC 7501 status.
pub const CLAUDE_CODE_ID: &str = "claude-code";

/// The `app` Claude Code reports in OSC 7501 status.
const STATUS_APP: &str = "claude-code";

/// Where Claude Code keeps its files and how its hooks reach Jetty.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClaudeConfig {
    /// `CLAUDE_CONFIG_DIR`, else `~/.claude`.
    pub config_dir: PathBuf,
    /// The hook client's command line: `[<jetty-server>, "hook"]`. The adapter adds its id as
    /// the next argument; empty means no hooks.
    pub hook_command: Vec<String>,
}

impl ClaudeConfig {
    /// The config folder from the environment, `CLAUDE_CONFIG_DIR`, else `$HOME/.claude` (an
    /// empty value counts as unset), with `hook_command`; `None` when neither is set.
    #[must_use]
    pub fn from_env(hook_command: Vec<String>) -> Option<Self> {
        Self::from_vars(hook_command, |k| std::env::var_os(k))
    }

    /// [`from_env`](Self::from_env) with the variables from `var`.
    fn from_vars(
        hook_command: Vec<String>,
        var: impl Fn(&str) -> Option<OsString>,
    ) -> Option<Self> {
        let set = |k: &str| var(k).filter(|v| !v.is_empty());
        let config_dir = set("CLAUDE_CONFIG_DIR")
            .map(PathBuf::from)
            .or_else(|| set("HOME").map(|h| PathBuf::from(h).join(".claude")))?;
        Some(Self {
            config_dir,
            hook_command,
        })
    }
}

/// The Claude Code adapter.
#[derive(Debug)]
pub struct ClaudeCodeAdapter {
    config: ClaudeConfig,
    /// The hook command Jetty writes: the config's, then this adapter's id; empty for none.
    hook_argv: Vec<String>,
}

impl ClaudeCodeAdapter {
    /// An adapter for the Claude Code install described by `config`.
    #[must_use]
    pub fn new(config: ClaudeConfig) -> Self {
        let hook_argv = if config.hook_command.is_empty() {
            Vec::new()
        } else {
            let mut argv = config.hook_command.clone();
            argv.push(CLAUDE_CODE_ID.to_owned());
            argv
        };
        Self { config, hook_argv }
    }
}

/// The folder name Claude Code gives a working folder under `projects/`.
///
/// `None` when the name would be over 200 characters: Claude truncates and hashes those, and the
/// monitor finds the transcript from the folder listing instead of guessing.
///
/// Each character that is not an ASCII letter or digit becomes one `-` per UTF-16 unit, as
/// Claude's JavaScript `replace(/[^a-zA-Z0-9]/g, "-")` does; for ASCII that is one per byte.
pub(crate) fn encode_project_dir(cwd: &str) -> Option<String> {
    let mut out = String::with_capacity(cwd.len());
    for c in cwd.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c);
        } else {
            for _ in 0..c.len_utf16() {
                out.push('-');
            }
        }
        if out.len() > MAX_PROJECT_DIR {
            return None;
        }
    }
    Some(out)
}

/// Longest `projects/` folder name Claude keeps as is.
const MAX_PROJECT_DIR: usize = 200;

/// Whether a session id is safe to use as a file stem: non-empty, only `[A-Za-z0-9_-]`, not
/// starting with `-`. Claude's ids are UUIDs; anything else is refused before a path is built
/// from it.
pub(crate) fn is_safe_session_id(id: &str) -> bool {
    !id.is_empty()
        && !id.starts_with('-')
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// The variable naming Claude Code's config folder, read from each process's environment.
const CONFIG_DIR_VAR: &str = "CLAUDE_CONFIG_DIR";

/// Whether `p` looks like a running claude by its name, command line or executable: the fast
/// path, needing no file. A claude none of these name (a renamed link, a launcher) is found by
/// its session file instead ([`ClaudeCodeAdapter::identity_file`]).
///
/// - The native install runs as `claude`, or a versioned binary started as `.../claude`; its
///   executable is `.../claude/versions/<version>`, which is also what a launcher `exec`s.
/// - The npm package runs its native binary from `node_modules/@anthropic-ai/claude-code*`; an
///   older one ran `node` with the `claude` bin link or the package's `cli.js`.
pub(crate) fn is_claude_process(p: &ForegroundProcess) -> bool {
    let file_name = |s: &str| Path::new(s).file_name().and_then(|n| n.to_str()) == Some("claude");
    p.name == "claude"
        || p.argv.first().is_some_and(|a| file_name(a))
        || (p.name == "node"
            && p.argv.get(1).is_some_and(|a| {
                a.ends_with("/claude") || a.ends_with("/@anthropic-ai/claude-code/cli.js")
            }))
        || p.exe.as_deref().is_some_and(|e| {
            e.contains("/claude/versions/") || e.contains("/node_modules/@anthropic-ai/claude-code")
        })
}

impl ClaudeCodeAdapter {
    /// The config folder of process `p`: its own `CLAUDE_CONFIG_DIR` when set and not empty,
    /// else the server's ([`ClaudeConfig::config_dir`]), which terminals inherit.
    fn config_dir_for(&self, p: Option<&ForegroundProcess>) -> PathBuf {
        p.and_then(|p| p.env_var(CONFIG_DIR_VAR))
            .filter(|d| !d.is_empty())
            .map_or_else(|| self.config.config_dir.clone(), PathBuf::from)
    }

    /// Whether `p`'s own session file was read and names it ([`pidfile::confirms`]).
    fn has_session_file(&self, p: &ForegroundProcess, cx: &DetectContext) -> bool {
        self.identity_file(p)
            .and_then(|path| cx.identity_file(&path))
            .is_some_and(|bytes| pidfile::confirms(bytes, p.pid, p.start_ticks))
    }
}

/// [`CLAUDE_CODE_ID`] as an [`AdapterId`].
#[allow(
    clippy::expect_used,
    reason = "the constant is a valid id; a test checks it"
)]
fn claude_code_id() -> AdapterId {
    AdapterId::new(CLAUDE_CODE_ID).expect("CLAUDE_CODE_ID is a valid adapter id")
}

impl AgentAdapter for ClaudeCodeAdapter {
    fn id(&self) -> AdapterId {
        claude_code_id()
    }

    fn display_name(&self) -> String {
        "Claude Code".to_owned()
    }

    fn detect(&self, cx: &DetectContext) -> Detection {
        let by_process = cx
            .foreground
            .as_ref()
            .is_some_and(|p| is_claude_process(p) || self.has_session_file(p, cx));
        if cx.profile_adapter.as_ref() == Some(&self.id()) {
            Detection::ByProfile
        } else if by_process {
            Detection::ByProcess
        } else if cx.hook_seen {
            Detection::ByHook
        } else if cx.status_app.as_deref() == Some(STATUS_APP) {
            Detection::ByStatusApp
        } else {
            Detection::No
        }
    }

    fn process_env(&self) -> &'static [&'static str] {
        &[CONFIG_DIR_VAR]
    }

    /// `<config folder>/sessions/<pid>.json`, which every claude writes for itself whatever the
    /// install: `pid` and `procStart` (`/proc` stat field 22) name the process that wrote it.
    fn identity_file(&self, p: &ForegroundProcess) -> Option<String> {
        let path = self
            .config_dir_for(Some(p))
            .join("sessions")
            .join(format!("{}.json", p.pid));
        path.to_str().map(str::to_owned)
    }

    fn monitor(&self, cx: MonitorContext) -> (Box<dyn AgentMonitor>, Vec<AgentOutput>) {
        let dir = self.config_dir_for(cx.foreground.as_ref());
        monitor::ClaudeMonitor::start(&dir, cx)
    }

    /// The `projects` and `sessions` folders of the config folder; an empty list for a path that
    /// is not UTF-8 (nothing readable then).
    fn file_roots(&self) -> Vec<String> {
        ["projects", "sessions"]
            .iter()
            .filter_map(|d| self.config.config_dir.join(d).to_str().map(str::to_owned))
            .collect()
    }

    /// Per-process hooks: `--settings <hooks block>` running the guarded hook command, the same
    /// entries as the global integration's.
    fn launch_plan(&self, _req: &LaunchRequest) -> Option<LaunchPlan> {
        if self.hook_argv.is_empty() {
            return None;
        }
        Some(LaunchPlan {
            args: vec![
                "--settings".to_owned(),
                hooks::hook_settings_json(&self.hook_argv),
            ],
            env: Vec::new(),
        })
    }

    /// `claude --resume=<id>`, one argument so the id can never read as a flag (ADR-0019); `None` for an id that is
    /// not [safe](is_safe_session_id).
    fn resume_command(&self, session: &AgentSessionId) -> Option<Vec<String>> {
        is_safe_session_id(session.as_str())
            .then(|| vec!["claude".to_owned(), format!("--resume={session}")])
    }

    fn integration(&self) -> Option<&dyn AgentIntegration> {
        Some(self)
    }
}

impl AgentIntegration for ClaudeCodeAdapter {
    /// The guarded hooks block added to `<config_dir>/settings.json`; `None` without a hook
    /// command or when the path is not UTF-8 (a lossy path would name another file).
    fn global_integration(&self) -> Option<GlobalIntegration> {
        if self.hook_argv.is_empty() {
            return None;
        }
        let path = self.config.config_dir.join("settings.json");
        Some(GlobalIntegration {
            path: path.to_str()?.to_owned(),
            addition: hooks::global_hook_settings_json(&self.hook_argv),
        })
    }

    fn integration_present(&self, current: Option<&[u8]>) -> bool {
        self.global_integration()
            .is_some_and(|g| hooks::hooks_present(current, &g.addition))
    }

    fn apply_integration(&self, current: Option<&[u8]>) -> Result<Vec<u8>, IntegrationError> {
        let Some(g) = self.global_integration() else {
            return Err(IntegrationError::Unsupported("no hook command".to_owned()));
        };
        hooks::merge_hooks(current, &g.addition)
    }

    /// The payload cut to the fields the monitor reads; `None` if it is not a JSON object.
    fn reduce_hook(&self, payload: &[u8]) -> Option<Vec<u8>> {
        hooks::reduce_hook_payload(payload)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jetty_core::TerminalId;
    use serde_json::Value;

    #[test]
    fn the_file_roots_are_the_projects_and_sessions_folders() {
        assert_eq!(
            adapter().file_roots(),
            ["/home/u/.claude/projects", "/home/u/.claude/sessions"]
        );
    }

    fn adapter() -> ClaudeCodeAdapter {
        ClaudeCodeAdapter::new(ClaudeConfig {
            config_dir: PathBuf::from("/home/u/.claude"),
            hook_command: vec!["/opt/jetty/jetty-server".into(), "hook".into()],
        })
    }

    fn fg(name: &str, argv: &[&str]) -> ForegroundProcess {
        ForegroundProcess {
            pid: 7,
            name: name.into(),
            argv: argv.iter().map(|s| (*s).to_owned()).collect(),
            start_ticks: 1,
            ..ForegroundProcess::default()
        }
    }

    /// Install shapes whose name and argv say nothing: a renamed link, a launcher that
    /// `exec`s a version file, the npm package's native binary.
    #[test]
    fn the_exe_path_names_an_installed_claude() {
        let a = adapter();
        let with_exe = |name: &str, exe: &str| ForegroundProcess {
            exe: Some(exe.into()),
            ..fg(name, &[name])
        };
        for (name, exe) in [
            ("2.1.341", "/home/u/.local/share/claude/versions/2.1.341"),
            ("cc", "/home/u/.local/share/claude/versions/2.1.341"),
            (
                "claude.exe",
                "/usr/lib/node_modules/@anthropic-ai/claude-code/bin/claude.exe",
            ),
            (
                "cc",
                "/home/u/.npm/_npx/1/node_modules/@anthropic-ai/claude-code-linux-x64/claude",
            ),
        ] {
            assert_eq!(
                a.detect(&by_fg(with_exe(name, exe))),
                Detection::ByProcess,
                "{exe}"
            );
        }
        assert_eq!(
            a.detect(&by_fg(with_exe("vim", "/usr/bin/vim"))),
            Detection::No
        );
        assert_eq!(
            a.detect(&by_fg(with_exe("x", "/srv/claude/other/x"))),
            Detection::No
        );
    }

    /// Any install: the process's own `sessions/<pid>.json`, whose pid and start match it.
    #[test]
    fn a_matching_session_file_identifies_any_claude() {
        let a = adapter();
        let p = ForegroundProcess {
            pid: 4242,
            start_ticks: 99,
            ..fg("my-launcher", &["my-launcher", "--fast"])
        };
        let path = a.identity_file(&p).unwrap();
        assert_eq!(path, "/home/u/.claude/sessions/4242.json");
        let cx = |bytes: &[u8]| DetectContext {
            foreground: Some(p.clone()),
            identity_files: vec![(path.clone(), bytes.to_vec())],
            ..DetectContext::default()
        };
        assert_eq!(
            a.detect(&cx(br#"{"pid":4242,"procStart":"99","sessionId":"s"}"#)),
            Detection::ByProcess
        );
        // A pid reused since: the start differs.
        assert_eq!(
            a.detect(&cx(br#"{"pid":4242,"procStart":"98","sessionId":"s"}"#)),
            Detection::No
        );
        assert_eq!(a.detect(&by_fg(p.clone())), Detection::No);

        // The process's own CLAUDE_CONFIG_DIR names its folder.
        let mut q = p.clone();
        q.env = vec![("CLAUDE_CONFIG_DIR".into(), "/cfg".into())];
        assert_eq!(
            a.identity_file(&q).as_deref(),
            Some("/cfg/sessions/4242.json")
        );
        q.env = vec![("CLAUDE_CONFIG_DIR".into(), String::new())];
        assert_eq!(
            a.identity_file(&q).as_deref(),
            Some("/home/u/.claude/sessions/4242.json")
        );
        assert_eq!(a.process_env(), ["CLAUDE_CONFIG_DIR"]);
    }

    #[test]
    fn a_hook_event_detects_claude_below_a_process_but_above_a_status() {
        let a = adapter();
        let hooked = DetectContext {
            hook_seen: true,
            status_app: Some("claude-code".into()),
            foreground: Some(fg("bash", &["bash"])),
            ..DetectContext::default()
        };
        assert_eq!(a.detect(&hooked), Detection::ByHook);
        let both = DetectContext {
            foreground: Some(fg("claude", &["claude"])),
            ..hooked
        };
        assert_eq!(a.detect(&both), Detection::ByProcess);
    }

    fn by_fg(p: ForegroundProcess) -> DetectContext {
        DetectContext {
            foreground: Some(p),
            ..DetectContext::default()
        }
    }

    #[test]
    fn encode_project_dir_matches_docs() {
        assert_eq!(
            encode_project_dir("/home/a/x.y/.claude/w").as_deref(),
            Some("-home-a-x-y--claude-w")
        );
        assert_eq!(encode_project_dir("/a_b c").as_deref(), Some("-a-b-c"));
        // One dash per UTF-16 unit, as Claude's JavaScript does.
        assert_eq!(encode_project_dir("/é").as_deref(), Some("--"));
        assert_eq!(encode_project_dir("/\u{1F600}").as_deref(), Some("---"));
        let long = format!("/{}", "a".repeat(199));
        assert_eq!(encode_project_dir(&long).map(|s| s.len()), Some(200));
        assert_eq!(encode_project_dir(&format!("{long}a")), None);
    }

    #[test]
    fn claude_detection_order() {
        let a = adapter();
        assert_eq!(a.id(), claude_code_id());
        assert_eq!(a.display_name(), "Claude Code");
        let profile = DetectContext {
            profile_adapter: Some(claude_code_id()),
            foreground: Some(fg("claude", &["claude"])),
            status_app: Some("claude-code".into()),
            ..DetectContext::default()
        };
        assert_eq!(a.detect(&profile), Detection::ByProfile);
        assert_eq!(
            a.detect(&by_fg(fg("claude", &["claude"]))),
            Detection::ByProcess
        );
        assert_eq!(
            a.detect(&by_fg(fg("2.1.337", &["/home/u/.local/bin/claude", "-r"]))),
            Detection::ByProcess
        );
        assert_eq!(
            a.detect(&by_fg(fg("node", &["node", "/usr/bin/claude"]))),
            Detection::ByProcess
        );
        assert_eq!(
            a.detect(&by_fg(fg(
                "node",
                &[
                    "node",
                    "/usr/lib/node_modules/@anthropic-ai/claude-code/cli.js"
                ]
            ))),
            Detection::ByProcess
        );
        assert_eq!(
            a.detect(&by_fg(fg("node", &["node", "/srv/other/cli.js"]))),
            Detection::No
        );
        assert_eq!(a.detect(&by_fg(fg("bash", &["bash"]))), Detection::No);
        let status = DetectContext {
            status_app: Some("claude-code".into()),
            foreground: Some(fg("bash", &["bash"])),
            ..DetectContext::default()
        };
        assert_eq!(a.detect(&status), Detection::ByStatusApp);
        let other = DetectContext {
            profile_adapter: Some(AdapterId::generic()),
            status_app: Some("codex".into()),
            ..DetectContext::default()
        };
        assert_eq!(a.detect(&other), Detection::No);
    }

    #[test]
    fn launch_plan_passes_settings_json() {
        let plan = adapter()
            .launch_plan(&LaunchRequest {
                terminal: TerminalId::from(3),
                argv: vec!["claude".into()],
            })
            .unwrap();
        assert_eq!(plan.args.len(), 2);
        assert_eq!(plan.args[0], "--settings");
        let v: Value = serde_json::from_str(&plan.args[1]).unwrap();
        let hooks = v["hooks"].as_object().unwrap();
        assert_eq!(hooks.len(), 7);
        for (event, groups) in hooks {
            let groups = groups.as_array().unwrap();
            assert_eq!(groups.len(), 1, "{event}");
            let entry = &groups[0]["hooks"][0];
            assert_eq!(entry["type"], "command");
            assert_eq!(entry["async"], true);
            assert_eq!(
                entry["command"],
                hooks::guarded_hook_command(&adapter().hook_argv).unwrap()
            );
            let tool_event = event.contains("ToolUse");
            assert_eq!(groups[0].get("matcher").is_some(), tool_event, "{event}");
        }
        assert_eq!(plan.env, Vec::new());
    }

    /// Claude runs a handler defined in two settings files once only when the entries are the
    /// same, so a profile launch with the global hooks also installed must not run each twice.
    #[test]
    fn launch_hooks_match_the_global_hooks_entry_for_entry() {
        let a = adapter();
        let plan = a
            .launch_plan(&LaunchRequest {
                terminal: TerminalId::from(3),
                argv: vec!["claude".into()],
            })
            .unwrap();
        let launch: Value = serde_json::from_str(&plan.args[1]).unwrap();
        let global: Value =
            serde_json::from_str(&a.global_integration().unwrap().addition).unwrap();
        assert_eq!(launch, global);
    }

    #[test]
    fn config_from_env_prefers_the_config_dir() {
        let cmd = vec!["/opt/jetty/jetty-server".to_owned(), "hook".to_owned()];
        let from = |vars: &[(&str, &str)]| {
            let vars: Vec<(String, std::ffi::OsString)> = vars
                .iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).into()))
                .collect();
            ClaudeConfig::from_vars(cmd.clone(), |k| {
                vars.iter()
                    .find(|(name, _)| name == k)
                    .map(|(_, v)| v.clone())
            })
        };
        let dir = |c: Option<ClaudeConfig>| c.map(|c| c.config_dir);
        // Both set: the config folder wins.
        let both = from(&[("CLAUDE_CONFIG_DIR", "/cfg"), ("HOME", "/home/u")]);
        assert_eq!(
            both.as_ref().map(|c| c.hook_command.clone()),
            Some(cmd.clone())
        );
        assert_eq!(dir(both), Some(PathBuf::from("/cfg")));
        // An empty value counts as unset.
        assert_eq!(
            dir(from(&[("CLAUDE_CONFIG_DIR", ""), ("HOME", "/home/u")])),
            Some(PathBuf::from("/home/u/.claude"))
        );
        assert_eq!(dir(from(&[("CLAUDE_CONFIG_DIR", ""), ("HOME", "")])), None);
        // Neither set.
        assert_eq!(dir(from(&[])), None);
    }

    #[test]
    fn resume_command_takes_only_a_safe_id_as_one_argument() {
        let a = adapter();
        assert_eq!(
            a.resume_command(&AgentSessionId::new("s-1").unwrap()),
            Some(vec!["claude".into(), "--resume=s-1".into()])
        );
        for unsafe_id in ["-p", "--model=x", "a/b", "../x", "a b", "a.b"] {
            assert_eq!(
                a.resume_command(&AgentSessionId::new(unsafe_id).unwrap()),
                None,
                "{unsafe_id}"
            );
        }
    }

    #[test]
    fn safe_session_ids() {
        assert!(is_safe_session_id("s-1"));
        for unsafe_id in ["", "-p", "--model=x", "a/b", "../x", "a b", "a.b"] {
            assert!(!is_safe_session_id(unsafe_id), "{unsafe_id}");
        }
    }

    #[test]
    fn global_integration_adds_the_hooks() {
        let a = adapter();
        let g = a.global_integration().unwrap();
        assert_eq!(g.path, "/home/u/.claude/settings.json");
        assert!(g.addition.contains("JETTY_HOOK_SOCKET"));
        assert!(!a.integration_present(None));
        let applied = a.apply_integration(None).unwrap();
        assert!(a.integration_present(Some(&applied)));
        assert_eq!(a.apply_integration(Some(&applied)).unwrap(), applied);
        assert!(a.apply_integration(Some(b"[]")).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn non_utf8_config_dir_has_no_global_integration() {
        use std::os::unix::ffi::OsStrExt;
        let a = ClaudeCodeAdapter::new(ClaudeConfig {
            config_dir: PathBuf::from(std::ffi::OsStr::from_bytes(b"/home/\xff/.claude")),
            hook_command: vec!["/opt/jetty/jetty-server".into(), "hook".into()],
        });
        assert_eq!(a.global_integration(), None);
        assert!(a.apply_integration(None).is_err());
    }
}
