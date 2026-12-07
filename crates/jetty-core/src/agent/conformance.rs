//! The contract every [`AgentAdapter`] must meet.
//!
//! This is a test helper: it panics (asserts) on a violation, which is its purpose. It exists
//! under `cfg(test)` and the `conformance` feature, for adapter crates' own tests.

use super::{
    AdapterId, AgentAdapter, AgentInput, AgentOutput, DetectContext, Detection, MonitorContext,
};
use crate::ids::TerminalId;

/// A fixed pseudo-random byte stream (an LCG), so runs are reproducible and need no dependency.
fn garbage_bytes(len: usize) -> Vec<u8> {
    let mut x: u32 = 0x1234_5678;
    (0..len)
        .map(|_| {
            x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (x >> 24) as u8
        })
        .collect()
}

fn assert_no_activity(outs: &[AgentOutput], what: &str) {
    assert!(
        !outs.iter().any(|o| matches!(o, AgentOutput::Activity(_))),
        "adapter emitted Activity from garbage ({what})"
    );
}

/// Asserts that `a` meets the adapter contract.
///
/// Checks that the id round-trips, an empty context detects `No`, `detect` accepts every one of
/// `samples`, a monitor survives a fixed stream of garbage inputs without emitting `Activity`,
/// and `apply_integration` refuses unparsable bytes.
///
/// # Panics
/// On any contract violation.
pub fn adapter_conformance(a: &dyn AgentAdapter, samples: &[DetectContext]) {
    let id = a.id();
    assert_eq!(AdapterId::new(id.as_str()), Ok(id), "id must round-trip");
    assert_eq!(
        a.detect(&DetectContext::default()),
        Detection::No,
        "empty context must not detect"
    );
    for s in samples {
        let _ = a.detect(s);
    }

    let cx = MonitorContext {
        terminal: TerminalId::from(1),
        cwd: None,
        detection: Detection::ByProfile,
        hooks_per_process: false,
        foreground: None,
    };
    let (mut monitor, initial) = a.monitor(cx);
    assert_no_activity(&initial, "monitor start");

    let all_bytes: Vec<u8> = (0..=255).collect();
    let mut inputs = vec![
        AgentInput::Hook { json: Vec::new() },
        AgentInput::Hook {
            json: garbage_bytes(512),
        },
        AgentInput::Hook {
            json: all_bytes.clone(),
        },
        AgentInput::Hook {
            json: b"{\"a\":".to_vec(),
        },
        AgentInput::Hook {
            json: b"null".to_vec(),
        },
        AgentInput::Tick,
        AgentInput::Foreground(None),
    ];
    for path in ["", "/no/such", "relative", "\u{0}"] {
        let path = || path.to_owned();
        inputs.push(AgentInput::FileRead {
            path: path(),
            bytes: Vec::new(),
        });
        inputs.push(AgentInput::FileRead {
            path: path(),
            bytes: garbage_bytes(2048),
        });
        inputs.push(AgentInput::FileRead {
            path: path(),
            bytes: all_bytes.clone(),
        });
        inputs.push(AgentInput::FileMissing { path: path() });
        inputs.push(AgentInput::FileAppended {
            path: path(),
            bytes: Vec::new(),
        });
        inputs.push(AgentInput::FileAppended {
            path: path(),
            bytes: garbage_bytes(777),
        });
        inputs.push(AgentInput::FileReset { path: path() });
    }
    inputs.push(AgentInput::Tick);
    for input in inputs {
        let what = format!("{input:?}").chars().take(60).collect::<String>();
        assert_no_activity(&monitor.handle(input), &what);
    }

    assert!(
        a.apply_integration(Some(b"not json")).is_err(),
        "apply_integration must refuse unparsable input"
    );
    let _ = a.global_integration();
    let _ = a.integration_present(None);
    let _ = a.integration_present(Some(b"not json"));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::{
        AgentMonitor, AgentSessionId, GlobalIntegration, IntegrationError, LaunchPlan,
        LaunchRequest,
    };

    struct Quiet;
    struct QuietMonitor;

    impl AgentMonitor for QuietMonitor {
        fn handle(&mut self, _: AgentInput) -> Vec<AgentOutput> {
            Vec::new()
        }
    }

    impl AgentAdapter for Quiet {
        fn id(&self) -> AdapterId {
            AdapterId::generic()
        }
        fn display_name(&self) -> String {
            "Quiet".into()
        }
        fn detect(&self, cx: &DetectContext) -> Detection {
            if cx.profile_adapter.is_some() {
                Detection::ByProfile
            } else {
                Detection::No
            }
        }
        fn monitor(&self, _: MonitorContext) -> (Box<dyn AgentMonitor>, Vec<AgentOutput>) {
            (Box::new(QuietMonitor), Vec::new())
        }
        fn launch_plan(&self, _: &LaunchRequest) -> Option<LaunchPlan> {
            None
        }
        fn resume_command(&self, _: &AgentSessionId) -> Option<Vec<String>> {
            None
        }
        fn global_integration(&self) -> Option<GlobalIntegration> {
            None
        }
        fn integration_present(&self, _: Option<&[u8]>) -> bool {
            false
        }
        fn apply_integration(&self, _: Option<&[u8]>) -> Result<Vec<u8>, IntegrationError> {
            Err(IntegrationError::Unsupported("none".into()))
        }
    }

    #[test]
    fn trivial_adapter_conforms() {
        let sample = DetectContext {
            profile_adapter: Some(AdapterId::generic()),
            ..DetectContext::default()
        };
        adapter_conformance(&Quiet, &[sample]);
    }

    #[derive(Clone, Copy)]
    enum Flaw {
        AcceptsGarbageIntegration,
        DetectsEmptyContext,
        ChattyMonitor,
    }

    struct Flawed(Flaw);
    struct ChattyMonitor;

    impl AgentMonitor for ChattyMonitor {
        fn handle(&mut self, _: AgentInput) -> Vec<AgentOutput> {
            vec![AgentOutput::Activity(
                crate::agent::ActivityEvent::CommandStarted {
                    key: crate::agent::ActivityKey::new("k").unwrap(),
                    command: "x".into(),
                    at_unix_ms: None,
                },
            )]
        }
    }

    impl AgentAdapter for Flawed {
        fn id(&self) -> AdapterId {
            AdapterId::generic()
        }
        fn display_name(&self) -> String {
            String::new()
        }
        fn detect(&self, _: &DetectContext) -> Detection {
            if matches!(self.0, Flaw::DetectsEmptyContext) {
                Detection::ByProfile
            } else {
                Detection::No
            }
        }
        fn monitor(&self, _: MonitorContext) -> (Box<dyn AgentMonitor>, Vec<AgentOutput>) {
            if matches!(self.0, Flaw::ChattyMonitor) {
                (Box::new(ChattyMonitor), Vec::new())
            } else {
                (Box::new(QuietMonitor), Vec::new())
            }
        }
        fn launch_plan(&self, _: &LaunchRequest) -> Option<LaunchPlan> {
            None
        }
        fn resume_command(&self, _: &AgentSessionId) -> Option<Vec<String>> {
            None
        }
        fn global_integration(&self) -> Option<GlobalIntegration> {
            None
        }
        fn integration_present(&self, _: Option<&[u8]>) -> bool {
            false
        }
        fn apply_integration(&self, c: Option<&[u8]>) -> Result<Vec<u8>, IntegrationError> {
            if matches!(self.0, Flaw::AcceptsGarbageIntegration) {
                Ok(c.unwrap_or_default().to_vec())
            } else {
                Err(IntegrationError::Unsupported("none".into()))
            }
        }
    }

    #[test]
    #[should_panic(expected = "refuse unparsable")]
    fn accepting_garbage_integration_fails_conformance() {
        adapter_conformance(&Flawed(Flaw::AcceptsGarbageIntegration), &[]);
    }

    #[test]
    #[should_panic(expected = "must not detect")]
    fn detecting_an_empty_context_fails_conformance() {
        adapter_conformance(&Flawed(Flaw::DetectsEmptyContext), &[]);
    }

    #[test]
    #[should_panic(expected = "Activity from garbage")]
    fn activity_from_garbage_fails_conformance() {
        adapter_conformance(&Flawed(Flaw::ChattyMonitor), &[]);
    }
}
