//! The router unit tests' shared fixture: a router that starts no
//! terminals and stores nothing, for tests that drive the model and the
//! status board directly.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use crossbeam_channel::{never, unbounded};
use jetty_core::{SessionRecord, SessionStore, StatusThresholds, StoreError, TerminalId};
use jetty_pty::{PtyError, SpawnSpec, TerminalIo, TerminalSink, TerminalSpawner};
use jetty_term::TermState;
use parking_lot::Mutex;

use super::Router;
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

/// A terminal handle that counts its `kill`s and does nothing else.
struct KillCounting {
    state: Arc<Mutex<TermState>>,
    kills: Arc<AtomicUsize>,
}

/// A [`KillCounting`] handle, and the count of its kills.
pub(super) fn kill_counting() -> (Box<dyn TerminalIo>, Arc<AtomicUsize>) {
    let kills = Arc::new(AtomicUsize::new(0));
    let io = KillCounting {
        state: Arc::new(Mutex::new(TermState::new(10, 3, 0))),
        kills: Arc::clone(&kills),
    };
    (Box::new(io), kills)
}

impl TerminalIo for KillCounting {
    fn state(&self) -> &Arc<Mutex<TermState>> {
        &self.state
    }
    fn write(&self, _bytes: Vec<u8>) {}
    fn resize(&self, _cols: u16, _rows: u16) -> Result<(), PtyError> {
        Ok(())
    }
    fn foreground_is_shell(&self) -> bool {
        true
    }
    fn foreground_pid(&self) -> Option<u32> {
        None
    }
    fn shell_pid(&self) -> u32 {
        0
    }
    fn cwd(&self) -> Option<String> {
        None
    }
    fn kill(&self) {
        self.kills.fetch_add(1, Ordering::SeqCst);
    }
}

/// A configuration that starts no terminals and stores nothing.
pub(crate) fn config() -> ServerConfig {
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
    }
}

/// Starts terminals that do nothing ([`KillCounting`] handles).
pub(super) struct IdleSpawner;

impl TerminalSpawner for IdleSpawner {
    fn spawn(
        &self,
        _id: TerminalId,
        _spec: SpawnSpec,
        _sink: Arc<dyn TerminalSink>,
    ) -> Result<Box<dyn TerminalIo>, PtyError> {
        Ok(kill_counting().0)
    }
}

pub(super) fn router() -> Router {
    router_with(Arc::new(NoSpawner), crate::ExitWaits::default())
}

/// A router starting terminals with `spawner`, with the exit path's `waits`.
pub(super) fn router_with(spawner: Arc<dyn TerminalSpawner>, waits: crate::ExitWaits) -> Router {
    let (tx, rx) = unbounded();
    let mut cfg = config();
    cfg.spawner = spawner;
    Router::new(
        cfg,
        Instant::now(),
        rx,
        tx,
        never(),
        Arc::new(crate::latency::KeyStamps::new(false)),
        waits,
    )
    .expect("router")
}

#[cfg(test)]
mod tests {
    use jetty_core::conformance::{Retention, session_store_conformance};

    use super::NullStore;

    #[test]
    fn the_null_store_meets_the_store_contract() {
        session_store_conformance(|| NullStore, Retention::Discards);
    }
}
