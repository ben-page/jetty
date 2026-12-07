//! A fake context service: answers `locate` at once from a map (and
//! `refresh` from the same map, for the folder last located), and records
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

/// The folder-to-context map a [`FakeContext`] answers from, shared with the
/// test so it can change answers while the server runs.
#[derive(Clone, Default)]
pub struct FakeMap(Arc<Mutex<HashMap<String, TerminalContext>>>);

impl FakeMap {
    /// Maps `cwd` to `ctx` from now on.
    pub fn insert(&self, cwd: &str, ctx: TerminalContext) {
        self.0.lock().expect("fake map").insert(cwd.to_owned(), ctx);
    }

    /// The context mapped to `cwd` (the default when unmapped).
    fn get(&self, cwd: &str) -> TerminalContext {
        self.0
            .lock()
            .expect("fake map")
            .get(cwd)
            .cloned()
            .unwrap_or_default()
    }
}

/// Holds a [`FakeContext`]'s answers for terminals while closed, so a test
/// can have the router handle its own messages before a terminal's first
/// context. Open by default.
#[derive(Clone)]
pub struct FakeGate(Arc<Mutex<GateState>>);

struct GateState {
    open: bool,
    held: Vec<(ContextKey, TerminalContext)>,
    sink: Option<Arc<dyn ContextSink>>,
}

impl FakeGate {
    fn new() -> Self {
        Self(Arc::new(Mutex::new(GateState {
            open: true,
            held: Vec::new(),
            sink: None,
        })))
    }

    /// Holds answers for terminals from now on.
    pub fn close(&self) {
        self.0.lock().expect("fake gate").open = false;
    }

    /// Sends every held answer, in order, and stops holding.
    pub fn release(&self) {
        let (held, sink) = {
            let mut g = self.0.lock().expect("fake gate");
            g.open = true;
            (std::mem::take(&mut g.held), g.sink.clone())
        };
        if let Some(sink) = sink {
            for (key, ctx) in held {
                sink.context(key, ctx);
            }
        }
    }

    /// Sends a terminal's answer now, or holds it while closed.
    fn answer(&self, key: ContextKey, ctx: TerminalContext) {
        let sink = {
            let mut g = self.0.lock().expect("fake gate");
            if !g.open {
                g.held.push((key, ctx));
                return;
            }
            g.sink.clone()
        };
        if let Some(sink) = sink {
            sink.context(key, ctx);
        }
    }
}

/// A [`ContextSpawner`] whose service answers `locate` at once, through the
/// sink, with the context mapped to the folder (the default when unmapped),
/// and answers `refresh` likewise for the terminal's last located folder.
pub struct FakeContext {
    map: FakeMap,
    log: FakeLog,
    gate: FakeGate,
    /// Whether `locate` for a `Probe` key is answered (default `true`).
    pub answer_probes: bool,
}

impl FakeContext {
    /// A fake answering from `map`, and the log of its calls.
    pub fn new(map: HashMap<String, TerminalContext>) -> (Self, FakeLog) {
        let log = FakeLog::default();
        let fake = Self {
            map: FakeMap(Arc::new(Mutex::new(map))),
            log: log.clone(),
            gate: FakeGate::new(),
            answer_probes: true,
        };
        (fake, log)
    }

    /// The map this fake answers from, to change it while the server runs.
    pub fn map(&self) -> FakeMap {
        self.map.clone()
    }

    /// The gate for answers about terminals (open until closed).
    pub fn gate(&self) -> FakeGate {
        self.gate.clone()
    }
}

impl ContextSpawner for FakeContext {
    fn start(self: Box<Self>, sink: Arc<dyn ContextSink>) -> Box<dyn ContextService> {
        let Self {
            map,
            log,
            gate,
            answer_probes,
        } = *self;
        gate.0.lock().expect("fake gate").sink = Some(Arc::clone(&sink));
        Box::new(FakeService {
            map,
            log,
            gate,
            answer_probes,
            sink,
            located: Mutex::new(HashMap::new()),
        })
    }
}

struct FakeService {
    map: FakeMap,
    log: FakeLog,
    gate: FakeGate,
    answer_probes: bool,
    sink: Arc<dyn ContextSink>,
    /// Each terminal's last located folder.
    located: Mutex<HashMap<TerminalId, String>>,
}

impl ContextService for FakeService {
    fn locate(&self, key: ContextKey, cwd: String) {
        self.log.push(Call::Locate(key, cwd.clone()));
        match key {
            ContextKey::Probe(_) if !self.answer_probes => return,
            ContextKey::Terminal(t) => {
                self.located
                    .lock()
                    .expect("fake located")
                    .insert(t, cwd.clone());
            }
            ContextKey::Probe(_) => {
                self.sink.context(key, self.map.get(&cwd));
                return;
            }
        }
        self.gate.answer(key, self.map.get(&cwd));
    }

    fn refresh(&self, terminal: TerminalId) {
        self.log.push(Call::Refresh(terminal));
        let cwd = self
            .located
            .lock()
            .expect("fake located")
            .get(&terminal)
            .cloned();
        if let Some(cwd) = cwd {
            self.gate
                .answer(ContextKey::Terminal(terminal), self.map.get(&cwd));
        }
    }

    fn forget(&self, terminal: TerminalId) {
        self.log.push(Call::Forget(terminal));
        self.located.lock().expect("fake located").remove(&terminal);
    }
}
