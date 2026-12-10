//! The router unit tests' shared fixture: a router that starts no
//! terminals and stores nothing, for tests that drive the model and the
//! status board directly.

use std::collections::HashMap;
use std::io::Read;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use crossbeam_channel::{bounded, never, unbounded};
use jetty_core::{SessionRecord, SessionStore, StatusThresholds, StoreError, TerminalId, WindowId};
use jetty_platform::{Listener, Stream, accept, connect_at, listen_at};
use jetty_protocol::AttachTo;
use jetty_pty::{PtyError, SpawnSpec, TerminalIo, TerminalSink, TerminalSpawner};
use jetty_term::TermState;
use parking_lot::Mutex;
use tempfile::TempDir;

use super::Router;
use crate::client::{ClientLink, Inbox, SharedStream, outbox};
use crate::damage::ClientDamage;
use crate::{NoAgents, NoContext, QueueBudget, ServerConfig};

/// Bounds a unit test's own wait, so a hang fails instead of stalling.
pub(crate) const LIVENESS: Duration = Duration::from_secs(20);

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

/// What was written to each terminal a [`RecordingSpawner`] started, in order.
pub(super) type Written = Arc<Mutex<HashMap<TerminalId, Vec<u8>>>>;

/// A terminal handle that counts its `kill`s and does nothing else; its
/// `cwd` panics once while `cwd_panics` is armed, its `kill` panics
/// (once counted) with `kill_panics`, and what it is written goes to
/// `written` under its id, if set.
struct KillCounting {
    state: Arc<Mutex<TermState>>,
    kills: Arc<AtomicUsize>,
    cwd_panics: Option<Arc<AtomicBool>>,
    kill_panics: bool,
    written: Option<(TerminalId, Written)>,
}

/// A [`KillCounting`] handle, and the count of its kills.
pub(super) fn kill_counting() -> (Box<dyn TerminalIo>, Arc<AtomicUsize>) {
    kill_counting_with(false)
}

/// A [`KillCounting`] handle whose `kill` panics once counted, and the
/// count of its kills.
pub(super) fn kill_panicking() -> (Box<dyn TerminalIo>, Arc<AtomicUsize>) {
    kill_counting_with(true)
}

fn kill_counting_with(kill_panics: bool) -> (Box<dyn TerminalIo>, Arc<AtomicUsize>) {
    let kills = Arc::new(AtomicUsize::new(0));
    let io = KillCounting {
        state: Arc::new(Mutex::new(TermState::new(10, 3, 0))),
        kills: Arc::clone(&kills),
        cwd_panics: None,
        kill_panics,
        written: None,
    };
    (Box::new(io), kills)
}

impl TerminalIo for KillCounting {
    fn state(&self) -> &Arc<Mutex<TermState>> {
        &self.state
    }
    fn write(&self, bytes: Vec<u8>) {
        if let Some((id, written)) = &self.written {
            written.lock().entry(*id).or_default().extend(bytes);
        }
    }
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
        assert!(
            !self
                .cwd_panics
                .as_ref()
                .is_some_and(|armed| armed.swap(false, Ordering::SeqCst)),
            "deliberate panic in cwd"
        );
        None
    }
    fn kill(&self) {
        self.kills.fetch_add(1, Ordering::SeqCst);
        assert!(!self.kill_panics, "deliberate panic in kill");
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
        layouts: Box::new(crate::NoLayouts),
        spawner: Arc::new(NoSpawner),
        queue_budget: QueueBudget::default(),
        integration_dir: None,
        shell_integration: false,
        host_name: None,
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

/// Starts [`KillCounting`] terminals whose `cwd` panics once after `cwd`
/// is armed.
#[derive(Default)]
pub(super) struct CwdPanicSpawner {
    pub(super) cwd: Arc<AtomicBool>,
}

impl TerminalSpawner for CwdPanicSpawner {
    fn spawn(
        &self,
        _id: TerminalId,
        _spec: SpawnSpec,
        _sink: Arc<dyn TerminalSink>,
    ) -> Result<Box<dyn TerminalIo>, PtyError> {
        Ok(Box::new(KillCounting {
            state: Arc::new(Mutex::new(TermState::new(10, 3, 0))),
            kills: Arc::new(AtomicUsize::new(0)),
            cwd_panics: Some(Arc::clone(&self.cwd)),
            kill_panics: false,
            written: None,
        }))
    }
}

/// Starts [`KillCounting`] terminals that record what is written to them in
/// `written`.
#[derive(Default)]
pub(super) struct RecordingSpawner {
    pub(super) written: Written,
}

impl TerminalSpawner for RecordingSpawner {
    fn spawn(
        &self,
        id: TerminalId,
        _spec: SpawnSpec,
        _sink: Arc<dyn TerminalSink>,
    ) -> Result<Box<dyn TerminalIo>, PtyError> {
        Ok(Box::new(KillCounting {
            state: Arc::new(Mutex::new(TermState::new(10, 3, 0))),
            kills: Arc::new(AtomicUsize::new(0)),
            cwd_panics: None,
            kill_panics: false,
            written: Some((id, Arc::clone(&self.written))),
        }))
    }
}

/// What keeps a [`link`] going: the socket's other end, held open, and the
/// window's inbox.
pub(super) struct LinkGuard {
    _dir: TempDir,
    _listener: Listener,
    _client: Stream,
    inbox: Option<Inbox>,
}

impl LinkGuard {
    /// Ends the window's session as far as the router can tell: its queue
    /// refuses every message from now on.
    pub(super) fn end_session(&mut self) {
        self.inbox = None;
    }
}

/// A window's link on a real socket pair, with a session thread that ends
/// once the connection is cut. Keep the returned guard alive.
pub(super) fn link(w: WindowId, attach: AttachTo) -> (ClientLink, LinkGuard) {
    let dir = tempfile::tempdir().expect("dir");
    let path = dir.path().join("s.sock");
    let listener = listen_at(&path).expect("listen");
    // Held open: the server side's read ends only when it is cut.
    let client = connect_at(&path).expect("connect");
    let stream = SharedStream::new(accept(&listener).expect("accept"));
    let session = thread::spawn({
        let stream = stream.clone();
        move || {
            let mut byte = [0u8; 1];
            let _ = stream.get().read(&mut byte);
        }
    });
    let (out, inbox) = outbox(QueueBudget::default());
    let link = ClientLink {
        window: w,
        out,
        damage: Arc::new(ClientDamage::new(bounded(1).0)),
        stream,
        attach,
        launch: None,
        session_bus: None,
        session,
    };
    let guard = LinkGuard {
        _dir: dir,
        _listener: listener,
        _client: client,
        inbox: Some(inbox),
    };
    (link, guard)
}

pub(super) fn router() -> Router {
    router_with(Arc::new(NoSpawner), crate::ExitWaits::default())
}

/// A router starting terminals with `spawner`, with the exit path's `waits`.
pub(super) fn router_with(spawner: Arc<dyn TerminalSpawner>, waits: crate::ExitWaits) -> Router {
    let mut cfg = config();
    cfg.spawner = spawner;
    router_of(cfg, waits)
}

/// A router of `cfg`, with the exit path's `waits`.
pub(super) fn router_of(cfg: ServerConfig, waits: crate::ExitWaits) -> Router {
    router_and_inbox(cfg, waits).0
}

/// A router of `cfg`, with the exit path's `waits`, and a sender into its
/// inbox.
pub(super) fn router_and_inbox(
    cfg: ServerConfig,
    waits: crate::ExitWaits,
) -> (Router, crossbeam_channel::Sender<super::RouterMsg>) {
    let (tx, rx) = unbounded();
    let r = Router::new(
        cfg,
        Instant::now(),
        rx,
        tx.clone(),
        never(),
        Arc::new(crate::latency::KeyStamps::new(false)),
        waits,
    )
    .expect("router");
    (r, tx)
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
