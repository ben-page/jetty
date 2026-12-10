//! Both adapters meet the `AgentAdapter` contract.
#![allow(clippy::expect_used)]

use std::path::PathBuf;

use jetty_agents::{ClaudeCodeAdapter, ClaudeConfig, GenericAdapter};
use jetty_core::conformance::adapter_conformance;
use jetty_core::{AdapterId, DetectContext, ForegroundProcess};

fn samples() -> Vec<DetectContext> {
    let fg = |name: &str, argv: &[&str]| ForegroundProcess {
        pid: 1,
        name: name.into(),
        argv: argv.iter().map(|s| (*s).to_owned()).collect(),
        start_ticks: 0,
        ..ForegroundProcess::default()
    };
    vec![
        DetectContext {
            profile_adapter: Some(AdapterId::generic()),
            ..DetectContext::default()
        },
        DetectContext {
            profile_adapter: Some(
                AdapterId::new(jetty_agents::CLAUDE_CODE_ID).expect("adapter id"),
            ),
            ..DetectContext::default()
        },
        DetectContext {
            foreground: Some(fg("claude", &["claude"])),
            ..DetectContext::default()
        },
        DetectContext {
            foreground: Some(fg("node", &[])),
            ..DetectContext::default()
        },
        DetectContext {
            foreground: Some(fg("", &["", ""])),
            status_app: Some("\u{0}".into()),
            ..DetectContext::default()
        },
        DetectContext {
            status_app: Some("claude-code".into()),
            ..DetectContext::default()
        },
        DetectContext {
            foreground: Some(ForegroundProcess {
                exe: Some("\u{0}".into()),
                env: vec![("CLAUDE_CONFIG_DIR".into(), "\u{0}".into())],
                ..fg("x", &[])
            }),
            identity_files: vec![("/no/such/.claude/sessions/1.json".into(), b"\xff".to_vec())],
            hook_seen: true,
            ..DetectContext::default()
        },
    ]
}

#[test]
fn generic_adapter_conforms() {
    adapter_conformance(&GenericAdapter::new(), &samples());
}

#[test]
fn claude_code_adapter_conforms() {
    let adapter = ClaudeCodeAdapter::new(ClaudeConfig {
        config_dir: PathBuf::from("/no/such/.claude"),
        hook_command: vec!["/no/such/jetty-server".into(), "hook".into()],
    });
    adapter_conformance(&adapter, &samples());
}

#[test]
fn claude_code_adapter_without_a_hook_command_conforms() {
    let adapter = ClaudeCodeAdapter::new(ClaudeConfig {
        config_dir: PathBuf::from("/no/such/.claude"),
        hook_command: Vec::new(),
    });
    adapter_conformance(&adapter, &samples());
}
