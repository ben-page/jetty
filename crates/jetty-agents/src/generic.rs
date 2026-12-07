//! The generic adapter: any program that reports OSC 7501 status.

use jetty_core::agent::{
    AdapterId, AgentAdapter, AgentInput, AgentMonitor, AgentOutput, AgentSessionId, DetectContext,
    Detection, GlobalIntegration, IntegrationError, LaunchPlan, LaunchRequest, MonitorContext,
};

/// Adapter for programs with no specific support. It only claims a terminal; the router names the
/// tab from the OSC 7501 root title (D10), so its monitor emits nothing.
#[derive(Debug, Default)]
pub struct GenericAdapter;

impl GenericAdapter {
    /// The adapter.
    #[must_use]
    pub fn new() -> Self {
        Self
    }
}

struct GenericMonitor;

impl AgentMonitor for GenericMonitor {
    fn handle(&mut self, _: AgentInput) -> Vec<AgentOutput> {
        Vec::new()
    }
}

impl AgentAdapter for GenericAdapter {
    fn id(&self) -> AdapterId {
        AdapterId::generic()
    }

    fn display_name(&self) -> String {
        "Generic".to_owned()
    }

    fn detect(&self, cx: &DetectContext) -> Detection {
        if cx.profile_adapter.as_ref() == Some(&self.id()) {
            Detection::ByProfile
        } else if cx.status_app.as_deref().is_some_and(|a| !a.is_empty()) {
            Detection::ByStatusApp
        } else {
            Detection::No
        }
    }

    fn monitor(&self, _: MonitorContext) -> (Box<dyn AgentMonitor>, Vec<AgentOutput>) {
        (Box::new(GenericMonitor), Vec::new())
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
        Err(IntegrationError::Unsupported(
            "the generic adapter has no integration".to_owned(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cx(profile: Option<AdapterId>, status_app: Option<&str>) -> DetectContext {
        DetectContext {
            profile_adapter: profile,
            foreground: None,
            status_app: status_app.map(str::to_owned),
        }
    }

    #[test]
    fn generic_detection() {
        let a = GenericAdapter::new();
        assert_eq!(
            a.detect(&cx(Some(AdapterId::generic()), None)),
            Detection::ByProfile
        );
        assert_eq!(a.detect(&cx(None, Some("codex"))), Detection::ByStatusApp);
        assert_eq!(a.detect(&cx(None, Some(""))), Detection::No);
        assert_eq!(
            a.detect(&cx(Some(AdapterId::claude_code()), None)),
            Detection::No
        );
        assert_eq!(a.detect(&cx(None, None)), Detection::No);
    }
}
