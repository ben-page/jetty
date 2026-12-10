//! The router unit tests' shared fixture: a router that starts no
//! terminals and stores nothing, for tests that drive the model and the
//! status board directly.

use std::sync::Arc;
use std::time::{Duration, Instant};

use crossbeam_channel::{never, unbounded};
use jetty_core::{SessionRecord, SessionStore, StatusThresholds, StoreError, TerminalId};
use jetty_pty::{PtyError, SpawnSpec, TerminalIo, TerminalSink, TerminalSpawner};

use super::Router;
use crate::damage::DamageMap;
use crate::{NoAgents, NoContext, QueueBudget, ServerConfig};

struct NullStore;

impl SessionStore for NullStore {
    fn load(&self) -> Result<Vec<SessionRecord>, StoreError> {
        Ok(Vec::new())
    }
    fn save(&self, _items: &[SessionRecord]) -> Result<(), StoreError> {
        Ok(())
    }
}

/// Starts nothing: these tests drive the model and the status board
/// directly.
struct NoSpawner;

impl TerminalSpawner for NoSpawner {
    fn spawn(
        &self,
        id: TerminalId,
        _spec: SpawnSpec,
        _sink: Arc<dyn TerminalSink>,
    ) -> Result<Box<dyn TerminalIo>, PtyError> {
        Err(PtyError::EmptyShell { id })
    }
}

pub(super) fn router() -> Router {
    let (tx, rx) = unbounded();
    Router::new(
        ServerConfig {
            shell: vec!["sh".into()],
            fallback_shells: Vec::new(),
            scrollback: 10,
            kitty_keyboard: true,
            store: Box::new(NullStore),
            spawner: Arc::new(NoSpawner),
            queue_budget: QueueBudget::default(),
            integration_dir: None,
            shell_integration: false,
            rerun_prompt_timeout: Duration::from_secs(1),
            selection_limit: 1024,
            context: Box::new(NoContext),
            status: StatusThresholds::default(),
            agents: Arc::new(NoAgents),
            agent_events: crate::AgentEvents::default(),
            hook_socket: None,
            helper: None,
            latency_trace: false,
            live: crossbeam_channel::never(),
            helper_wanted: false,
        },
        Instant::now(),
        rx,
        tx,
        never(),
        Arc::new(DamageMap::default()),
        Arc::new(crate::latency::KeyStamps::new(false)),
    )
    .expect("router")
}

#[cfg(test)]
mod tests {
    use jetty_core::ports::store_conformance::{Retention, session_store_conformance};

    use super::NullStore;

    #[test]
    fn the_null_store_meets_the_store_contract() {
        session_store_conformance(|| NullStore, Retention::Discards);
    }
}
