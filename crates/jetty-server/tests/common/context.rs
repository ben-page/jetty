//! A fake context service: answers `locate` at once from a map and records
//! every call, so tests can wait for what the router asked.

use std::collections::HashMap;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use jetty_core::{
    ContextKey, ContextService, ContextSink, ContextSpawner, TerminalContext, TerminalId,
};

/// One call the router made on the context service.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Call {
    /// `locate(key, cwd)`.
    Locate(ContextKey, String),
    /// `refresh(terminal)`.
    Refresh(TerminalId),
    /// `forget(terminal)`.
    Forget(TerminalId),
}

/// Every call a [`FakeContext`]'s service received, in order.
#[derive(Clone, Default)]
pub struct FakeLog(Arc<(Mutex<Vec<Call>>, Condvar)>);

impl FakeLog {
    fn push(&self, call: Call) {
        let (lock, cond) = &*self.0;
        lock.lock().expect("fake log").push(call);
        cond.notify_all();
    }

    /// The calls so far.
    pub fn calls(&self) -> Vec<Call> {
        self.0.0.lock().expect("fake log").clone()
    }

    /// Waits up to `timeout` until `pred` holds for the calls so far
    /// (checked first). Returns whether it did.
    pub fn wait_for(&self, pred: impl Fn(&[Call]) -> bool, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let (lock, cond) = &*self.0;
        let mut calls = lock.lock().expect("fake log");
        loop {
            if pred(&calls) {
                return true;
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return false;
            }
            calls = cond.wait_timeout(calls, left).expect("fake log wait").0;
        }
    }

    /// How many `locate(Terminal(_), cwd)` calls named `cwd`.
    pub fn locates_of(&self, cwd: &str) -> usize {
        self.calls()
            .iter()
            .filter(|c| matches!(c, Call::Locate(ContextKey::Terminal(_), p) if p == cwd))
            .count()
    }
}

/// A [`ContextSpawner`] whose service answers `locate` at once, through the
/// sink, with the context mapped to the folder (the default when unmapped).
pub struct FakeContext {
    map: HashMap<String, TerminalContext>,
    log: FakeLog,
    /// Whether `locate` for a `Probe` key is answered (default `true`).
    pub answer_probes: bool,
}

impl FakeContext {
    /// A fake answering from `map`, and the log of its calls.
    pub fn new(map: HashMap<String, TerminalContext>) -> (Self, FakeLog) {
        let log = FakeLog::default();
        let fake = Self {
            map,
            log: log.clone(),
            answer_probes: true,
        };
        (fake, log)
    }
}

impl ContextSpawner for FakeContext {
    fn start(self: Box<Self>, sink: Arc<dyn ContextSink>) -> Box<dyn ContextService> {
        let Self {
            map,
            log,
            answer_probes,
        } = *self;
        Box::new(FakeService {
            map,
            log,
            answer_probes,
            sink,
        })
    }
}

struct FakeService {
    map: HashMap<String, TerminalContext>,
    log: FakeLog,
    answer_probes: bool,
    sink: Arc<dyn ContextSink>,
}

impl ContextService for FakeService {
    fn locate(&self, key: ContextKey, cwd: String) {
        self.log.push(Call::Locate(key, cwd.clone()));
        if matches!(key, ContextKey::Probe(_)) && !self.answer_probes {
            return;
        }
        let ctx = self.map.get(&cwd).cloned().unwrap_or_default();
        self.sink.context(key, ctx);
    }

    fn refresh(&self, terminal: TerminalId) {
        self.log.push(Call::Refresh(terminal));
    }

    fn forget(&self, terminal: TerminalId) {
        self.log.push(Call::Forget(terminal));
    }
}
