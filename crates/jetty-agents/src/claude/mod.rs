//! The Claude Code adapter.

pub(crate) mod hooks;
mod monitor;
mod pidfile;
pub(crate) mod transcript;

use std::path::{Path, PathBuf};

use jetty_core::agent::{
    AdapterId, AgentAdapter, AgentMonitor, AgentOutput, AgentSessionId, DetectContext, Detection,
    ForegroundProcess, GlobalIntegration, IntegrationError, LaunchPlan, LaunchRequest,
    MonitorContext,
};

/// The `app` Claude Code reports in OSC 7501 status.
const STATUS_APP: &str = "claude-code";

/// Where Claude Code keeps its files and how its hooks reach Jetty. Built in `apps/server`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClaudeConfig {
    /// `CLAUDE_CONFIG_DIR`, else `~/.claude`.
    pub config_dir: PathBuf,
    /// The hook client's command line: `[<jetty-server>, "hook"]`.
    pub hook_command: Vec<String>,
}

/// The Claude Code adapter.
#[derive(Debug)]
pub struct ClaudeCodeAdapter {
    config: ClaudeConfig,
}

impl ClaudeCodeAdapter {
    /// An adapter for the Claude Code install described by `config`.
    #[must_use]
    pub fn new(config: ClaudeConfig) -> Self {
        Self { config }
    }
}

/// The folder name Claude Code gives a working folder under `projects/`.
///
/// `None` when the name would be over 200 characters: Claude truncates and hashes those, and the
/// monitor finds the transcript from the folder listing instead of guessing.
///
/// Each character that is not an ASCII letter or digit becomes one `-` per UTF-16 unit, as
/// Claude's JavaScript `replace(/[^a-zA-Z0-9]/g, "-")` does; for ASCII that is one per byte.
pub fn encode_project_dir(cwd: &str) -> Option<String> {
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

/// Whether a session id is safe to use as a file stem and a command-line value: non-empty,
/// only `[A-Za-z0-9_-]`, not starting with `-`. Claude's ids are UUIDs; anything else is refused
/// before a path or an argument is built from it.
pub(crate) fn is_safe_session_id(id: &str) -> bool {
    !id.is_empty()
        && !id.starts_with('-')
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// Whether `p` looks like a running claude.
///
/// The native install runs as `claude` (or a versioned binary started as `.../claude`); an npm
/// install runs `node` with the `claude` bin link or the package's `cli.js`.
pub(crate) fn is_claude_process(p: &ForegroundProcess) -> bool {
    let file_name = |s: &str| Path::new(s).file_name().and_then(|n| n.to_str()) == Some("claude");
    p.name == "claude"
        || p.argv.first().is_some_and(|a| file_name(a))
        || (p.name == "node"
            && p.argv.get(1).is_some_and(|a| {
                a.ends_with("/claude") || a.ends_with("/@anthropic-ai/claude-code/cli.js")
            }))
}

impl AgentAdapter for ClaudeCodeAdapter {
    fn id(&self) -> AdapterId {
        AdapterId::claude_code()
    }

    fn display_name(&self) -> String {
        "Claude Code".to_owned()
    }

    fn detect(&self, cx: &DetectContext) -> Detection {
        if cx.profile_adapter.as_ref() == Some(&self.id()) {
            Detection::ByProfile
        } else if cx.foreground.as_ref().is_some_and(is_claude_process) {
            Detection::ByProcess
        } else if cx.status_app.as_deref() == Some(STATUS_APP) {
            Detection::ByStatusApp
        } else {
            Detection::No
        }
    }

    fn monitor(&self, cx: MonitorContext) -> (Box<dyn AgentMonitor>, Vec<AgentOutput>) {
        monitor::ClaudeMonitor::start(&self.config.config_dir, cx)
    }

    /// Per-process hooks: `--settings <hooks block>` running the plain hook command.
    fn launch_plan(&self, _req: &LaunchRequest) -> Option<LaunchPlan> {
        if self.config.hook_command.is_empty() {
            return None;
        }
        Some(LaunchPlan {
            args: vec![
                "--settings".to_owned(),
                hooks::hook_settings_json(&self.config.hook_command),
            ],
            env: Vec::new(),
        })
    }

    /// `claude --resume=<id>`, one argument so the id can never read as a flag; `None` for an id
    /// that is not [safe](is_safe_session_id).
    fn resume_command(&self, session: &AgentSessionId) -> Option<Vec<String>> {
        is_safe_session_id(session.as_str())
            .then(|| vec!["claude".to_owned(), format!("--resume={session}")])
    }

    /// The guarded hooks block (D12) added to `<config_dir>/settings.json`; `None` without a hook
    /// command or when the path is not UTF-8 (a lossy path would name another file).
    fn global_integration(&self) -> Option<GlobalIntegration> {
        if self.config.hook_command.is_empty() {
            return None;
        }
        let path = self.config.config_dir.join("settings.json");
        Some(GlobalIntegration {
            path: path.to_str()?.to_owned(),
            addition: hooks::global_hook_settings_json(&self.config.hook_command),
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
}

#[cfg(test)]
mod tests {
    use super::*;
    use jetty_core::ids::TerminalId;
    use serde_json::Value;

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
        }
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
        assert_eq!(a.id(), AdapterId::claude_code());
        assert_eq!(a.display_name(), "Claude Code");
        let profile = DetectContext {
            profile_adapter: Some(AdapterId::claude_code()),
            foreground: Some(fg("claude", &["claude"])),
            status_app: Some("claude-code".into()),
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
            assert_eq!(entry["command"], "/opt/jetty/jetty-server hook");
            let tool_event = event.contains("ToolUse");
            assert_eq!(groups[0].get("matcher").is_some(), tool_event, "{event}");
        }
        assert_eq!(plan.env, Vec::new());
    }

    #[test]
    fn integration_and_resume() {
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
