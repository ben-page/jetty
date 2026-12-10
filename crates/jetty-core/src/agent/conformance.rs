//! The contract every [`AgentAdapter`] must meet.
//!
//! This is a test helper: it panics (asserts) on a violation, which is its purpose. It exists
//! under `cfg(test)` and the `conformance` feature, for adapter crates' own tests.

use super::{
    AdapterId, AgentAdapter, AgentInput, AgentIntegration, AgentOutput, DetectContext, Detection,
    MonitorContext,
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
/// `samples`, and a monitor survives a fixed stream of garbage inputs without emitting
/// `Activity`. An adapter with an [`integration`](AgentAdapter::integration) is also held to
/// the integration's contract.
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

    if let Some(i) = a.integration() {
        integration_conformance(i);
    }
}

/// Asserts that an adapter's integration meets its contract: `global_integration` answers the
/// same on every call, `apply_integration` refuses unparsable bytes, and what it returns has the
/// integration (`integration_present`).
fn integration_conformance(i: &dyn AgentIntegration) {
    let first = i.global_integration();
    for _ in 0..3 {
        assert_eq!(
            i.global_integration(),
            first,
            "global_integration must answer the same on every call"
        );
    }
    assert!(
        i.apply_integration(Some(b"not json")).is_err(),
        "apply_integration must refuse unparsable input"
    );
    let mut current: Option<Vec<u8>> = None;
    for _ in 0..2 {
        // Absent, then the integration's own output applied again.
        let Ok(applied) = i.apply_integration(current.as_deref()) else {
            break;
        };
        assert!(
            i.integration_present(Some(&applied)),
            "the output of apply_integration must satisfy integration_present"
        );
        current = Some(applied);
    }
    let _ = i.integration_present(None);
    let _ = i.integration_present(Some(b"not json"));
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU32, Ordering};

    use super::*;
    use crate::agent::{AgentMonitor, GlobalIntegration, IntegrationError};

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
    }

    #[test]
    fn trivial_adapter_conforms() {
        let sample = DetectContext {
            profile_adapter: Some(AdapterId::generic()),
            ..DetectContext::default()
        };
        adapter_conformance(&Quiet, &[sample]);
    }

    /// The word the fake integration adds to a file of one word per line: present when a line is
    /// it. A line holding a space is unparsable.
    const MARK: &[u8] = b"jetty";

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Flaw {
        /// None: a correct adapter with an integration.
        No,
        AcceptsGarbageIntegration,
        DetectsEmptyContext,
        ChattyMonitor,
        /// `global_integration` names another file on each call.
        UnsteadyIntegration,
        /// `apply_integration` returns contents `integration_present` does not accept.
        AppliesWithoutPresence,
    }

    struct Flawed {
        flaw: Flaw,
        calls: AtomicU32,
    }

    fn flawed(flaw: Flaw) -> Flawed {
        Flawed {
            flaw,
            calls: AtomicU32::new(0),
        }
    }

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
            if self.flaw == Flaw::DetectsEmptyContext {
                Detection::ByProfile
            } else {
                Detection::No
            }
        }
        fn monitor(&self, _: MonitorContext) -> (Box<dyn AgentMonitor>, Vec<AgentOutput>) {
            if self.flaw == Flaw::ChattyMonitor {
                (Box::new(ChattyMonitor), Vec::new())
            } else {
                (Box::new(QuietMonitor), Vec::new())
            }
        }
        fn integration(&self) -> Option<&dyn AgentIntegration> {
            Some(self)
        }
    }

    impl AgentIntegration for Flawed {
        fn global_integration(&self) -> Option<GlobalIntegration> {
            let n = if self.flaw == Flaw::UnsteadyIntegration {
                self.calls.fetch_add(1, Ordering::Relaxed)
            } else {
                0
            };
            Some(GlobalIntegration {
                path: format!("/no/such/settings-{n}"),
                addition: "jetty".into(),
            })
        }
        fn integration_present(&self, current: Option<&[u8]>) -> bool {
            current.is_some_and(|c| c.split(|&b| b == b'\n').any(|line| line == MARK))
        }
        fn apply_integration(&self, current: Option<&[u8]>) -> Result<Vec<u8>, IntegrationError> {
            let current = current.unwrap_or_default();
            if self.flaw != Flaw::AcceptsGarbageIntegration && current.contains(&b' ') {
                return Err(IntegrationError::Unparsable("not one word per line".into()));
            }
            if self.flaw == Flaw::AppliesWithoutPresence || self.integration_present(Some(current))
            {
                return Ok(current.to_vec());
            }
            let mut out = current.to_vec();
            out.extend_from_slice(MARK);
            out.push(b'\n');
            Ok(out)
        }
    }

    #[test]
    fn adapter_with_an_integration_conforms() {
        adapter_conformance(&flawed(Flaw::No), &[]);
    }

    #[test]
    #[should_panic(expected = "refuse unparsable")]
    fn accepting_garbage_integration_fails_conformance() {
        adapter_conformance(&flawed(Flaw::AcceptsGarbageIntegration), &[]);
    }

    #[test]
    #[should_panic(expected = "must not detect")]
    fn detecting_an_empty_context_fails_conformance() {
        adapter_conformance(&flawed(Flaw::DetectsEmptyContext), &[]);
    }

    #[test]
    #[should_panic(expected = "Activity from garbage")]
    fn activity_from_garbage_fails_conformance() {
        adapter_conformance(&flawed(Flaw::ChattyMonitor), &[]);
    }

    #[test]
    #[should_panic(expected = "same on every call")]
    fn an_unsteady_global_integration_fails_conformance() {
        adapter_conformance(&flawed(Flaw::UnsteadyIntegration), &[]);
    }

    #[test]
    #[should_panic(expected = "integration_present")]
    fn applying_without_presence_fails_conformance() {
        adapter_conformance(&flawed(Flaw::AppliesWithoutPresence), &[]);
    }
}
