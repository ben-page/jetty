//! The context host: one `jetty-context` thread that runs every provider.
//!
//! The router talks to it only through [`ContextService`], whose methods send
//! on an unbounded channel and return at once; answers arrive through the
//! [`ContextSink`]. On its thread the host drains every queued request before
//! resolving, resolves each distinct folder once per drain, holds a terminal's
//! refreshes to one per [`HostConfig::refresh_min`], and polls the files its
//! providers watch every [`HostConfig::watch_poll`]. A lookup a provider could
//! not answer is retried by the host itself; it sends nothing unless the terminal
//! has moved to another folder, which clears the old context once. Providers run one
//! at a time, so at most one `git` child is ever alive (`MAX_GIT_CHILDREN`).

use std::collections::HashMap;
use std::fs;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime};

use crossbeam_channel::{Receiver, RecvTimeoutError, Sender, bounded, select, unbounded};
use jetty_core::{
    ContextKey, ContextProvider, ContextRetry, ContextService, ContextSink, ContextSpawner,
    TerminalContext, TerminalId,
};
use tracing::{debug, error, warn};

/// The nice value the context host thread (and so every `git` child it forks) runs at.
pub(crate) const CONTEXT_NICE: i32 = 10;
/// The context host thread's name.
const THREAD_NAME: &str = "jetty-context";

/// How long dropping the host waits for its thread: above the 2 s `git` timeout, so a lookup in progress ends first.
const DEFAULT_STOP_WAIT: Duration = Duration::from_secs(3);

/// The shortest refresh interval and watch poll the host uses. It bounds the loop at about 1000 resolves or polls a
/// second, so a provider answering "retry after 0" cannot busy-loop it; it does not make each pass cheap.
const MIN_REFRESH: Duration = Duration::from_millis(1);

/// Ends the thread's completion signal when the thread body returns or unwinds.
struct Finished(#[allow(dead_code)] Sender<()>);

/// How often the context host polls and refreshes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct HostConfig {
    /// How often watched files are checked for a changed modification time.
    pub watch_poll: Duration,
    /// The shortest time between two refresh-driven resolves of one terminal.
    pub refresh_min: Duration,
    /// The longest dropping the host waits for its thread before detaching it.
    pub stop_wait: Duration,
}

impl HostConfig {
    /// A configuration polling every `watch_poll` and refreshing a terminal at most once per `refresh_min`.
    #[must_use]
    pub fn new(watch_poll: Duration, refresh_min: Duration) -> Self {
        Self {
            watch_poll,
            refresh_min,
            stop_wait: DEFAULT_STOP_WAIT,
        }
    }

    /// This configuration, but dropping the host waits at most `stop_wait` for its thread.
    #[must_use]
    pub fn with_stop_wait(mut self, stop_wait: Duration) -> Self {
        self.stop_wait = stop_wait;
        self
    }
}

impl Default for HostConfig {
    /// Polls every 2 s, refreshes a terminal at most once a second and waits 3 s for the thread on drop.
    fn default() -> Self {
        Self::new(Duration::from_secs(2), Duration::from_secs(1))
    }
}

/// Starts the context host thread with its providers. The composition root builds one.
pub struct HostSpawner {
    providers: Vec<Box<dyn ContextProvider>>,
    cfg: HostConfig,
}

impl HostSpawner {
    /// A spawner whose host runs `providers`, in this order, for every folder.
    #[must_use]
    pub fn new(providers: Vec<Box<dyn ContextProvider>>, cfg: HostConfig) -> Self {
        Self { providers, cfg }
    }
}

impl ContextSpawner for HostSpawner {
    /// Spawns the `jetty-context` thread. If it cannot be spawned, logs a warning and returns a service that
    /// answers nothing.
    fn start(self: Box<Self>, sink: Arc<dyn ContextSink>) -> Box<dyn ContextService> {
        let Self { providers, cfg } = *self;
        let (tx, rx) = unbounded();
        let (finished_tx, finished) = bounded::<()>(0);
        let stop_wait = cfg.stop_wait;
        let spawned = thread::Builder::new()
            .name(THREAD_NAME.to_owned())
            .spawn(move || {
                // Dropped after the host (and its providers) on return and on unwind.
                let _finished = Finished(finished_tx);
                run_guarded(Host::new(providers, sink, cfg), &rx);
            });
        let thread = match spawned {
            Ok(handle) => Some((handle, finished)),
            Err(e) => {
                // The closure, and with it the receiver, is gone: every send fails and is ignored.
                warn!(error = %e, "context host thread did not start; terminals get no context");
                None
            }
        };
        Box::new(ContextHost {
            tx,
            thread,
            stop_wait,
        })
    }
}

/// Runs the host; a panic that still ends the thread is logged, since nothing else would say terminals have
/// lost their context updates.
fn run_guarded(host: Host, rx: &Receiver<Msg>) {
    if catch_unwind(AssertUnwindSafe(|| host.run(rx))).is_err() {
        error!("context host thread panicked; terminals get no context until a restart");
    }
}

/// Sends one answer to `sink`; `false` if the sink panicked. A sink that panics loses this send, not the host.
fn send(sink: &dyn ContextSink, key: ContextKey, ctx: TerminalContext) -> bool {
    let sent = catch_unwind(AssertUnwindSafe(|| sink.context(key, ctx))).is_ok();
    if !sent {
        error!(?key, "context sink panicked; this answer is lost");
    }
    sent
}

/// A request to the host thread.
enum Msg {
    Locate(ContextKey, String),
    Refresh(TerminalId),
    Forget(TerminalId),
    Stop,
}

/// The handle to the context host thread, returned boxed by [`HostSpawner`].
///
/// Every method sends and returns at once; a host that has stopped ignores them. Dropping it sends a stop and
/// waits at most [`HostConfig::stop_wait`] for the thread; one that has not ended by then is detached with a
/// warning and ends when its resolve returns. The `git` child is bounded by its own timeout, but a filesystem
/// call on a path derived from a cwd (a dead mount) is not, so such a thread can outlive the host.
pub struct ContextHost {
    tx: Sender<Msg>,
    /// The thread and the channel that disconnects when its body ends.
    thread: Option<(JoinHandle<()>, Receiver<()>)>,
    stop_wait: Duration,
}

impl ContextService for ContextHost {
    fn locate(&self, key: ContextKey, cwd: String) {
        let _ = self.tx.send(Msg::Locate(key, cwd));
    }

    fn refresh(&self, terminal: TerminalId) {
        let _ = self.tx.send(Msg::Refresh(terminal));
    }

    fn forget(&self, terminal: TerminalId) {
        let _ = self.tx.send(Msg::Forget(terminal));
    }
}

impl Drop for ContextHost {
    fn drop(&mut self) {
        let _ = self.tx.send(Msg::Stop);
        let Some((handle, finished)) = self.thread.take() else {
            return;
        };
        // Nothing is ever sent: the channel disconnects when the thread's body returns or unwinds.
        if finished.recv_timeout(self.stop_wait) == Err(RecvTimeoutError::Timeout) {
            warn!(
                wait = ?self.stop_wait,
                "context host thread did not stop in time; detaching it"
            );
            return;
        }
        if handle.join().is_err() {
            error!("context host thread panicked");
        }
    }
}

/// A terminal the host keeps up to date.
struct Tracked {
    cwd: String,
    /// The last context sent for it; `None` until the first.
    sent: Option<TerminalContext>,
    /// The folder `sent` and `watch` describe; `None` until the first answer for a folder.
    sent_cwd: Option<String>,
    /// When its last resolve started.
    last_resolve: Option<Instant>,
    /// A coalesced refresh waiting for its interval to end.
    due: Option<Instant>,
    /// When a provider that could not tell is asked again; `None` unless the last resolve was unknown.
    retry_at: Option<Instant>,
    /// The files whose change re-resolves it.
    watch: Vec<String>,
}

/// One resolve owed after a drain.
#[derive(PartialEq, Eq)]
enum Job {
    Terminal(TerminalId),
    Probe(u64, String),
}

/// The state of the host thread.
struct Host {
    providers: Vec<Box<dyn ContextProvider>>,
    sink: Arc<dyn ContextSink>,
    cfg: HostConfig,
    terminals: HashMap<TerminalId, Tracked>,
    /// Every watched file's last seen modification time (`None`: absent).
    mtimes: HashMap<String, Option<SystemTime>>,
    /// When watched files are checked next; `None` while nothing is watched.
    next_poll: Option<Instant>,
}

impl Host {
    fn new(
        providers: Vec<Box<dyn ContextProvider>>,
        sink: Arc<dyn ContextSink>,
        cfg: HostConfig,
    ) -> Self {
        let cfg = HostConfig {
            watch_poll: cfg.watch_poll.max(MIN_REFRESH),
            refresh_min: cfg.refresh_min.max(MIN_REFRESH),
            ..cfg
        };
        Self {
            providers,
            sink,
            cfg,
            terminals: HashMap::new(),
            mtimes: HashMap::new(),
            next_poll: None,
        }
    }

    /// Serves requests until [`Msg::Stop`] or until every sender is gone.
    fn run(mut self, rx: &Receiver<Msg>) {
        if let Err(e) = jetty_platform::lower_thread_priority(CONTEXT_NICE) {
            debug!(error = %e, "context host keeps its priority");
        }
        loop {
            let first = match self.next_wake() {
                None => match rx.recv() {
                    Ok(msg) => Some(msg),
                    Err(_) => return,
                },
                Some(at) => {
                    let left = at.saturating_duration_since(Instant::now());
                    select! {
                        recv(rx) -> msg => match msg {
                            Ok(msg) => Some(msg),
                            Err(_) => return,
                        },
                        default(left) => None,
                    }
                }
            };
            let now = Instant::now();
            let mut jobs = Vec::new();
            for msg in first.into_iter().chain(rx.try_iter()) {
                if !self.apply(msg, now, &mut jobs) {
                    return;
                }
            }
            self.take_due(now, &mut jobs);
            self.poll(now, &mut jobs);
            self.resolve_all(jobs);
        }
    }

    /// The earliest of the next poll, every coalesced refresh and every owed retry.
    fn next_wake(&self) -> Option<Instant> {
        self.terminals
            .values()
            .flat_map(|t| [t.due, t.retry_at])
            .flatten()
            .chain(self.next_poll)
            .min()
    }

    /// Applies one request; `false` means stop.
    fn apply(&mut self, msg: Msg, now: Instant, jobs: &mut Vec<Job>) -> bool {
        match msg {
            Msg::Locate(ContextKey::Terminal(t), cwd) => {
                let tracked = self.terminals.entry(t).or_insert_with(|| Tracked {
                    cwd: String::new(),
                    sent: None,
                    sent_cwd: None,
                    last_resolve: None,
                    due: None,
                    retry_at: None,
                    watch: Vec::new(),
                });
                tracked.cwd = cwd;
                tracked.due = None;
                tracked.retry_at = None;
                push_once(jobs, Job::Terminal(t));
            }
            Msg::Locate(ContextKey::Probe(id), cwd) => jobs.push(Job::Probe(id, cwd)),
            Msg::Refresh(t) => {
                let Some(tracked) = self.terminals.get_mut(&t) else {
                    return true;
                };
                let job = Job::Terminal(t);
                // A resolve already owed in this drain starts now, so it counts as the last one.
                let last = if jobs.contains(&job) {
                    Some(now)
                } else {
                    tracked.last_resolve
                };
                match last {
                    Some(last) if now < last + self.cfg.refresh_min => {
                        tracked.due.get_or_insert(last + self.cfg.refresh_min);
                    }
                    _ => {
                        tracked.due = None;
                        jobs.push(job);
                    }
                }
            }
            Msg::Forget(t) => {
                self.terminals.remove(&t);
                jobs.retain(|j| *j != Job::Terminal(t));
            }
            Msg::Stop => return false,
        }
        true
    }

    /// Owes a resolve to every terminal whose coalesced refresh or retry is due.
    fn take_due(&mut self, now: Instant, jobs: &mut Vec<Job>) {
        for (&t, tracked) in &mut self.terminals {
            if tracked.due.is_some_and(|due| due <= now) {
                tracked.due = None;
                push_once(jobs, Job::Terminal(t));
            }
            if tracked.retry_at.is_some_and(|at| at <= now) {
                tracked.retry_at = None;
                push_once(jobs, Job::Terminal(t));
            }
        }
    }

    /// When the poll is due, checks each distinct watched file once and owes a resolve to every terminal that
    /// watches a changed one.
    fn poll(&mut self, now: Instant, jobs: &mut Vec<Job>) {
        if self.next_poll.is_none_or(|at| at > now) {
            return;
        }
        let mut watchers: HashMap<&str, Vec<TerminalId>> = HashMap::new();
        for (&t, tracked) in &self.terminals {
            for file in &tracked.watch {
                watchers.entry(file.as_str()).or_default().push(t);
            }
        }
        for (&file, terms) in &watchers {
            let seen = modified(file);
            let before = self.mtimes.insert(file.to_owned(), seen);
            if before.is_some_and(|before| before != seen) {
                for &t in terms {
                    push_once(jobs, Job::Terminal(t));
                }
            }
        }
        self.mtimes
            .retain(|file, _| watchers.contains_key(file.as_str()));
        self.next_poll = (!watchers.is_empty()).then(|| now + self.cfg.watch_poll);
    }

    /// Resolves every owed job, each distinct folder once, and sends the answers. A terminal whose lookup is
    /// unknown is resolved again after the retry time. In the folder its last context describes it gets
    /// nothing: it keeps that context and its watches. In another folder (after a `cd`) that context is
    /// wrong, so its watches are dropped and the empty context is sent, once. A probe's unknown is
    /// answered with the empty context.
    fn resolve_all(&mut self, jobs: Vec<Job>) {
        let mut done: HashMap<String, (Instant, Resolved)> = HashMap::new();
        for job in jobs {
            match job {
                Job::Probe(id, cwd) => {
                    let ctx = match self.resolve_once(&mut done, &cwd).1 {
                        Resolved::Known(ctx, _) => ctx,
                        Resolved::Unknown(_) => TerminalContext::default(),
                    };
                    send(&*self.sink, ContextKey::Probe(id), ctx);
                }
                Job::Terminal(t) => {
                    let Some(tracked) = self.terminals.get_mut(&t) else {
                        continue;
                    };
                    tracked.retry_at = None;
                    let cwd = tracked.cwd.clone();
                    let (started, resolved) = self.resolve_once(&mut done, &cwd);
                    let Some(tracked) = self.terminals.get_mut(&t) else {
                        continue;
                    };
                    // `due` stays: a refresh coalesced into this resolve still owes its trailing one.
                    tracked.last_resolve = Some(started);
                    let (ctx, watch) = match resolved {
                        Resolved::Known(ctx, watch) => (ctx, watch),
                        Resolved::Unknown(at) => {
                            tracked.retry_at = at;
                            if tracked.sent_cwd.as_deref() == Some(cwd.as_str()) {
                                continue;
                            }
                            tracked.watch.clear();
                            let prev_cwd = tracked.sent_cwd.replace(cwd);
                            let empty = TerminalContext::default();
                            if tracked.sent.as_ref().is_none_or(|sent| *sent == empty) {
                                continue;
                            }
                            let prev = tracked.sent.replace(empty.clone());
                            // A lost send leaves the record as it was, so the next resolve sends again.
                            if !send(&*self.sink, ContextKey::Terminal(t), empty) {
                                tracked.sent = prev;
                                tracked.sent_cwd = prev_cwd;
                            }
                            continue;
                        }
                    };
                    tracked.watch.clone_from(&watch);
                    let prev_cwd = tracked.sent_cwd.replace(cwd);
                    let changed = tracked.sent.as_ref() != Some(&ctx);
                    let prev = if changed {
                        tracked.sent.replace(ctx.clone())
                    } else {
                        None
                    };
                    for file in &watch {
                        if !self.mtimes.contains_key(file) {
                            self.mtimes.insert(file.clone(), modified(file));
                        }
                    }
                    if !watch.is_empty() && self.next_poll.is_none() {
                        self.next_poll = Some(Instant::now() + self.cfg.watch_poll);
                    }
                    // A lost send leaves the record as it was, so the next resolve sends again.
                    if changed && !send(&*self.sink, ContextKey::Terminal(t), ctx) {
                        tracked.sent = prev;
                        tracked.sent_cwd = prev_cwd;
                    }
                }
            }
        }
    }

    /// `cwd`'s result from this drain, resolving it if it has none yet.
    fn resolve_once(
        &mut self,
        done: &mut HashMap<String, (Instant, Resolved)>,
        cwd: &str,
    ) -> (Instant, Resolved) {
        if let Some(found) = done.get(cwd) {
            return found.clone();
        }
        let started = Instant::now();
        let resolved = self.resolve(cwd);
        done.insert(cwd.to_owned(), (started, resolved.clone()));
        (started, resolved)
    }

    /// Runs every provider for `cwd`, one after another. A provider that panics logs an error and counts as no
    /// fact. If any provider cannot tell, the answer is unknown, with the earliest retry time among them.
    fn resolve(&mut self, cwd: &str) -> Resolved {
        let mut facts = Vec::new();
        let mut watch = Vec::new();
        let mut unknown: Option<Duration> = None;
        for provider in &mut self.providers {
            let id = provider.id();
            let found = catch_unwind(AssertUnwindSafe(|| {
                let Some(fact) = provider.resolve(cwd)? else {
                    return Ok(None);
                };
                let files = provider.watch(&fact);
                Ok::<_, ContextRetry>(Some((fact, files)))
            }));
            match found {
                Ok(Ok(Some((fact, files)))) => {
                    facts.push(fact);
                    watch.extend(files);
                }
                Ok(Ok(None)) => {}
                Ok(Err(retry)) => {
                    debug!(provider = id, cwd, after = ?retry.after, "context unknown");
                    unknown = Some(unknown.map_or(retry.after, |u| u.min(retry.after)));
                }
                Err(_) => error!(provider = id, cwd, "context provider panicked; no fact"),
            }
        }
        if let Some(after) = unknown {
            // One deadline for every terminal in this folder, so they are due in the same drain.
            return Resolved::Unknown(Instant::now().checked_add(after.max(self.cfg.refresh_min)));
        }
        watch.sort_unstable();
        watch.dedup();
        Resolved::Known(TerminalContext::from_facts(facts), watch)
    }
}

/// What the providers made of a folder.
#[derive(Clone)]
enum Resolved {
    /// The context, and the files whose change makes it stale.
    Known(TerminalContext, Vec<String>),
    /// At least one provider could not tell; ask again then (never sooner than `refresh_min` after now).
    Unknown(Option<Instant>),
}

/// Adds `job` unless it is already owed.
fn push_once(jobs: &mut Vec<Job>, job: Job) {
    if !jobs.contains(&job) {
        jobs.push(job);
    }
}

/// `file`'s modification time, or `None` if it cannot be read (absent, for one).
fn modified(file: &str) -> Option<SystemTime> {
    fs::metadata(file).and_then(|m| m.modified()).ok()
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::fs::File;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};
    use std::thread;
    use std::time::{Duration, Instant, SystemTime};

    use crossbeam_channel::{Receiver, RecvTimeoutError, Sender, TryRecvError, unbounded};
    use jetty_core::{
        Branch, ContextFact, ContextKey, ContextProvider, ContextRetry, ContextService,
        ContextSink, ContextSpawner, GitContext, RepoId, TerminalContext, TerminalId,
    };

    use super::{ContextHost, Finished, Host, HostConfig, HostSpawner, MIN_REFRESH, Resolved};

    /// Long enough that a missing message is a bug, not a slow machine.
    const WAIT: Duration = Duration::from_secs(5);
    /// How long to watch for a message that must not come.
    const QUIET: Duration = Duration::from_millis(300);

    fn fact(name: &str) -> ContextFact {
        ContextFact::Git(GitContext {
            repo: RepoId::new(format!("/r/{name}/.git")),
            repo_name: name.to_owned(),
            worktree: Some(format!("/r/{name}")),
            branch: Branch::Named("main".to_owned()),
        })
    }

    fn ctx(name: &str) -> TerminalContext {
        TerminalContext::from_facts(vec![fact(name)])
    }

    fn term(n: u64) -> TerminalId {
        TerminalId::from(n)
    }

    /// Answers from a shared map, records each call, and can block, panic or count calls in flight.
    struct Fake {
        answers: Arc<Mutex<HashMap<String, ContextFact>>>,
        /// Folders whose lookup is unknown, with the retry time they give.
        unknown: Arc<Mutex<HashMap<String, Duration>>>,
        /// Watched files per repo id.
        watches: HashMap<String, Vec<String>>,
        calls: Sender<String>,
        gate: Option<Receiver<()>>,
        panic_on: Option<String>,
        in_flight: Arc<AtomicUsize>,
        most_in_flight: Arc<AtomicUsize>,
        /// Closed when the fake is dropped.
        _alive: Sender<()>,
    }

    impl ContextProvider for Fake {
        fn id(&self) -> &'static str {
            "fake"
        }

        fn resolve(&mut self, cwd: &str) -> Result<Option<ContextFact>, ContextRetry> {
            let now = self.in_flight.fetch_add(1, Ordering::SeqCst) + 1;
            self.most_in_flight.fetch_max(now, Ordering::SeqCst);
            // Read before the call is announced, so a test that switches the answer after seeing the call
            // changes the next resolve, not this one.
            let out = self.answers.lock().unwrap().get(cwd).cloned();
            let unknown = self.unknown.lock().unwrap().get(cwd).copied();
            let _ = self.calls.send(cwd.to_owned());
            if let Some(gate) = &self.gate {
                let _ = gate.recv();
            }
            self.in_flight.fetch_sub(1, Ordering::SeqCst);
            assert!(
                self.panic_on.as_deref() != Some(cwd),
                "fake panics for {cwd}"
            );
            match unknown {
                Some(after) => Err(ContextRetry { after }),
                None => Ok(out),
            }
        }

        fn watch(&self, fact: &ContextFact) -> Vec<String> {
            let ContextFact::Git(g) = fact else {
                return Vec::new();
            };
            self.watches
                .get(g.repo.as_str())
                .cloned()
                .unwrap_or_default()
        }
    }

    struct ChannelSink(Sender<(ContextKey, TerminalContext)>);

    impl ContextSink for ChannelSink {
        fn context(&self, key: ContextKey, ctx: TerminalContext) {
            let _ = self.0.send((key, ctx));
        }
    }

    /// A sink whose `panic_on`th answer (counting from 1) panics; the others reach the channel.
    struct PanicOnNthSink {
        inner: ChannelSink,
        panic_on: usize,
        calls: AtomicUsize,
    }

    impl ContextSink for PanicOnNthSink {
        fn context(&self, key: ContextKey, ctx: TerminalContext) {
            let nth = self.calls.fetch_add(1, Ordering::SeqCst) + 1;
            assert!(nth != self.panic_on, "the sink panics on answer {nth}");
            self.inner.context(key, ctx);
        }
    }

    /// Answers a fixed result for every folder.
    struct Scripted(Result<Option<ContextFact>, ContextRetry>);

    impl ContextProvider for Scripted {
        fn id(&self) -> &'static str {
            "scripted"
        }

        fn resolve(&mut self, _cwd: &str) -> Result<Option<ContextFact>, ContextRetry> {
            self.0.clone()
        }

        fn watch(&self, _fact: &ContextFact) -> Vec<String> {
            Vec::new()
        }
    }

    /// A started host around one [`Fake`], with the channels to observe it.
    struct Rig {
        host: Box<dyn ContextService>,
        answers: Arc<Mutex<HashMap<String, ContextFact>>>,
        unknown: Arc<Mutex<HashMap<String, Duration>>>,
        calls: Receiver<String>,
        sent: Receiver<(ContextKey, TerminalContext)>,
        gate: Option<Sender<()>>,
        most_in_flight: Arc<AtomicUsize>,
        alive: Receiver<()>,
    }

    #[derive(Default)]
    struct Setup {
        folders: Vec<&'static str>,
        watches: Vec<(&'static str, String)>,
        gated: bool,
        panic_on: Option<&'static str>,
        /// The answer (counting from 1) at which the sink panics.
        sink_panics_on: Option<usize>,
        cfg: Option<HostConfig>,
    }

    impl Setup {
        /// Each folder `/f/<name>` answers `fact(<name>)`.
        fn start(self) -> Rig {
            let answers: HashMap<String, ContextFact> = self
                .folders
                .iter()
                .map(|n| (format!("/f/{n}"), fact(n)))
                .collect();
            let answers = Arc::new(Mutex::new(answers));
            let unknown = Arc::new(Mutex::new(HashMap::new()));
            let mut watches: HashMap<String, Vec<String>> = HashMap::new();
            for (name, file) in self.watches {
                watches
                    .entry(format!("/r/{name}/.git"))
                    .or_default()
                    .push(file);
            }
            let (calls_tx, calls) = unbounded();
            let (gate_tx, gate_rx) = unbounded();
            let (alive_tx, alive) = unbounded();
            let most_in_flight = Arc::new(AtomicUsize::new(0));
            let fake = Fake {
                answers: Arc::clone(&answers),
                unknown: Arc::clone(&unknown),
                watches,
                calls: calls_tx,
                gate: self.gated.then_some(gate_rx),
                panic_on: self.panic_on.map(str::to_owned),
                in_flight: Arc::new(AtomicUsize::new(0)),
                most_in_flight: Arc::clone(&most_in_flight),
                _alive: alive_tx,
            };
            let (sent_tx, sent) = unbounded();
            let spawner = HostSpawner::new(vec![Box::new(fake)], self.cfg.unwrap_or_default());
            let sink: Arc<dyn ContextSink> = match self.sink_panics_on {
                Some(panic_on) => Arc::new(PanicOnNthSink {
                    inner: ChannelSink(sent_tx),
                    panic_on,
                    calls: AtomicUsize::new(0),
                }),
                None => Arc::new(ChannelSink(sent_tx)),
            };
            let host = Box::new(spawner).start(sink);
            Rig {
                host,
                answers,
                unknown,
                calls,
                sent,
                gate: self.gated.then_some(gate_tx),
                most_in_flight,
                alive,
            }
        }
    }

    impl Rig {
        fn call(&self) -> String {
            self.calls.recv_timeout(WAIT).expect("a resolve")
        }

        fn answer(&self) -> (ContextKey, TerminalContext) {
            self.sent.recv_timeout(WAIT).expect("an answer")
        }

        /// Makes the lookup of `/f/<name>` unknown with `after` left, or known again with `None`.
        fn set_unknown(&self, name: &str, after: Option<Duration>) {
            let mut unknown = self.unknown.lock().unwrap();
            match after {
                Some(after) => unknown.insert(format!("/f/{name}"), after),
                None => unknown.remove(&format!("/f/{name}")),
            };
        }

        fn no_call(&self) {
            assert_eq!(
                self.calls.recv_timeout(QUIET),
                Err(RecvTimeoutError::Timeout)
            );
        }

        /// Waits until every message sent before it has been handled: a probe in folder `/f/barrier`.
        fn barrier(&self, id: u64) {
            self.host
                .locate(ContextKey::Probe(id), "/f/barrier".to_owned());
            assert_eq!(self.call(), "/f/barrier");
            assert_eq!(
                self.answer(),
                (ContextKey::Probe(id), TerminalContext::default())
            );
        }
    }

    fn fast_poll() -> HostConfig {
        HostConfig::new(Duration::from_millis(50), Duration::from_millis(200))
    }

    /// Moves `path`'s modification time to a time it never had.
    fn touch(path: &str, secs: u64) {
        let f = File::options().write(true).open(path).unwrap();
        f.set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(secs))
            .unwrap();
    }

    fn temp_file(dir: &tempfile::TempDir, name: &str) -> String {
        let path = dir.path().join(name);
        File::create(&path).unwrap();
        path.to_str().unwrap().to_owned()
    }

    const SOON: Duration = Duration::from_millis(50);

    #[test]
    fn unknown_on_first_lookup_sends_nothing_then_the_fact() {
        let rig = Setup {
            folders: vec!["a"],
            cfg: Some(fast_poll()),
            ..Setup::default()
        }
        .start();
        rig.set_unknown("a", Some(SOON));
        let t = ContextKey::Terminal(term(1));
        rig.host.locate(t, "/f/a".to_owned());
        assert_eq!(rig.call(), "/f/a");
        let start = std::time::Instant::now();
        rig.set_unknown("a", None);
        // The host asks again by itself, not sooner than refresh_min (200 ms), and nothing was sent before.
        assert_eq!(rig.call(), "/f/a");
        assert!(start.elapsed() >= Duration::from_millis(150));
        assert_eq!(rig.answer(), (t, ctx("a")));
        rig.no_call();
        assert_eq!(rig.sent.try_recv(), Err(TryRecvError::Empty));
    }

    #[test]
    fn unknown_keeps_the_last_context_and_its_watches() {
        let dir = tempfile::tempdir().unwrap();
        let head = temp_file(&dir, "HEAD");
        let rig = Setup {
            folders: vec!["a"],
            watches: vec![("a", head.clone())],
            cfg: Some(fast_poll()),
            ..Setup::default()
        }
        .start();
        let t = ContextKey::Terminal(term(1));
        rig.host.locate(t, "/f/a".to_owned());
        assert_eq!(rig.call(), "/f/a");
        assert_eq!(rig.answer(), (t, ctx("a")));

        // Unknown, with a retry far away: nothing is sent, so the terminal keeps context `a`.
        rig.set_unknown("a", Some(Duration::from_secs(600)));
        touch(&head, 1_000_000);
        assert_eq!(rig.call(), "/f/a");
        rig.no_call();
        assert_eq!(rig.sent.try_recv(), Err(TryRecvError::Empty));

        // The watch list stayed: a change to the file resolves again.
        rig.set_unknown("a", None);
        rig.answers
            .lock()
            .unwrap()
            .insert("/f/a".to_owned(), fact("a2"));
        touch(&head, 2_000_000);
        assert_eq!(rig.call(), "/f/a");
        assert_eq!(rig.answer(), (t, ctx("a2")));
    }

    #[test]
    fn an_unknown_after_a_cd_clears_the_old_context() {
        let dir = tempfile::tempdir().unwrap();
        let head = temp_file(&dir, "HEAD");
        let rig = Setup {
            folders: vec!["a", "b"],
            watches: vec![("a", head.clone())],
            cfg: Some(fast_poll()),
            ..Setup::default()
        }
        .start();
        let t = ContextKey::Terminal(term(1));
        rig.host.locate(t, "/f/a".to_owned());
        assert_eq!(rig.call(), "/f/a");
        assert_eq!(rig.answer(), (t, ctx("a")));

        // The shell moves to `b`, whose lookup is unknown: `a`'s context no longer describes the
        // terminal, so the empty context is sent once.
        rig.set_unknown("b", Some(Duration::from_millis(1500)));
        rig.host.locate(t, "/f/b".to_owned());
        assert_eq!(rig.call(), "/f/b");
        assert_eq!(rig.answer(), (t, TerminalContext::default()));

        // `a`'s watch is gone: a change to its file resolves nothing.
        touch(&head, 1_000_000);
        rig.no_call();
        assert_eq!(rig.sent.try_recv(), Err(TryRecvError::Empty));

        // The retry stays, and brings `b`'s fact.
        rig.set_unknown("b", None);
        assert_eq!(rig.call(), "/f/b");
        assert_eq!(rig.answer(), (t, ctx("b")));
        rig.no_call();
        assert_eq!(rig.sent.try_recv(), Err(TryRecvError::Empty));
    }

    #[test]
    fn a_new_folder_or_forget_cancels_the_retry() {
        let rig = Setup {
            folders: vec!["a", "b"],
            cfg: Some(fast_poll()),
            ..Setup::default()
        }
        .start();
        rig.set_unknown("a", Some(SOON));
        let t = ContextKey::Terminal(term(1));
        rig.host.locate(t, "/f/a".to_owned());
        assert_eq!(rig.call(), "/f/a");
        rig.host.locate(t, "/f/b".to_owned());
        assert_eq!(rig.call(), "/f/b");
        assert_eq!(rig.answer(), (t, ctx("b")));
        rig.no_call(); // longer than the retry would have waited

        let u = ContextKey::Terminal(term(2));
        rig.host.locate(u, "/f/a".to_owned());
        assert_eq!(rig.call(), "/f/a");
        rig.host.forget(term(2));
        rig.barrier(1);
        rig.no_call();
    }

    #[test]
    fn an_unknown_probe_is_answered_empty_once() {
        let rig = Setup {
            folders: vec!["a"],
            cfg: Some(fast_poll()),
            ..Setup::default()
        }
        .start();
        rig.set_unknown("a", Some(SOON));
        rig.host.locate(ContextKey::Probe(3), "/f/a".to_owned());
        assert_eq!(rig.call(), "/f/a");
        assert_eq!(
            rig.answer(),
            (ContextKey::Probe(3), TerminalContext::default())
        );
        rig.no_call();
        assert_eq!(rig.sent.try_recv(), Err(TryRecvError::Empty));
    }

    #[test]
    fn unknown_forever_retries_no_faster_than_refresh_min() {
        let rig = Setup {
            folders: vec!["a"],
            cfg: Some(fast_poll()),
            ..Setup::default()
        }
        .start();
        rig.set_unknown("a", Some(Duration::ZERO));
        rig.host
            .locate(ContextKey::Terminal(term(1)), "/f/a".to_owned());
        let end = std::time::Instant::now() + Duration::from_millis(700);
        let mut calls = 0;
        while let Some(left) = end.checked_duration_since(std::time::Instant::now()) {
            if rig.calls.recv_timeout(left).is_ok() {
                calls += 1;
            }
        }
        // refresh_min is 200 ms: at most the first resolve and one every 200 ms after it.
        assert!((2..=5).contains(&calls), "{calls} resolves");
        assert_eq!(rig.sent.try_recv(), Err(TryRecvError::Empty));
    }

    #[test]
    fn a_refresh_while_a_retry_is_owed_gives_one_resolve() {
        let rig = Setup {
            folders: vec!["a"],
            cfg: Some(fast_poll()),
            ..Setup::default()
        }
        .start();
        rig.set_unknown("a", Some(Duration::from_millis(400)));
        rig.host
            .locate(ContextKey::Terminal(term(1)), "/f/a".to_owned());
        assert_eq!(rig.call(), "/f/a");
        for _ in 0..5 {
            rig.host.refresh(term(1));
        }
        // The lookup is known again before the trailing resolve. Five refreshes make that one resolve, at the
        // end of the interval (200 ms), and it ends the retry owed at 400 ms: no second resolve follows.
        rig.set_unknown("a", None);
        assert_eq!(rig.call(), "/f/a");
        assert_eq!(rig.answer(), (ContextKey::Terminal(term(1)), ctx("a")));
        rig.no_call();
    }

    #[test]
    fn two_terminals_in_one_folder_share_each_retry() {
        let mut rig = Setup {
            folders: vec!["a", "x"],
            gated: true,
            cfg: Some(fast_poll()),
            ..Setup::default()
        }
        .start();
        rig.set_unknown("a", Some(SOON));
        // A probe holds the host at the gate so both locates are one drain.
        rig.host.locate(ContextKey::Probe(1), "/f/x".to_owned());
        assert_eq!(rig.call(), "/f/x");
        for n in 1..=2 {
            rig.host
                .locate(ContextKey::Terminal(term(n)), "/f/a".to_owned());
        }
        drop(rig.gate.take());
        rig.answer(); // the probe
        assert_eq!(rig.call(), "/f/a"); // one resolve for both
        rig.set_unknown("a", None);
        // Both are due at the same instant: the retry is one resolve that answers both.
        assert_eq!(rig.call(), "/f/a");
        rig.answer();
        rig.answer();
        rig.no_call();
    }

    /// Never knows: every lookup is unknown after 50 ms.
    struct Unsure;

    impl ContextProvider for Unsure {
        fn id(&self) -> &'static str {
            "unsure"
        }

        fn resolve(&mut self, _: &str) -> Result<Option<ContextFact>, ContextRetry> {
            Err(ContextRetry { after: SOON })
        }

        fn watch(&self, _: &ContextFact) -> Vec<String> {
            Vec::new()
        }
    }

    #[test]
    fn terminals_resolved_together_get_one_retry_deadline() {
        let (tx, _rx) = unbounded();
        let mut host = super::Host::new(
            vec![Box::new(Unsure)],
            Arc::new(ChannelSink(tx)),
            fast_poll(),
        );
        let mut jobs = Vec::new();
        for n in 1..=3 {
            let msg = super::Msg::Locate(ContextKey::Terminal(term(n)), "/f/a".to_owned());
            host.apply(msg, std::time::Instant::now(), &mut jobs);
        }
        host.resolve_all(jobs);
        let at: Vec<_> = (1..=3).map(|n| host.terminals[&term(n)].retry_at).collect();
        assert!(at[0].is_some(), "a retry is owed");
        assert!(at.iter().all(|a| *a == at[0]), "{at:?}");
    }

    #[test]
    fn host_config_defaults_to_the_plan_values() {
        let cfg = HostConfig::default();
        assert_eq!(cfg.watch_poll, Duration::from_secs(2));
        assert_eq!(cfg.refresh_min, Duration::from_secs(1));
    }

    #[test]
    fn locate_reports_the_providers_fact() {
        let rig = Setup {
            folders: vec!["a"],
            ..Setup::default()
        }
        .start();
        rig.host
            .locate(ContextKey::Terminal(term(1)), "/f/a".to_owned());
        assert_eq!(rig.call(), "/f/a");
        assert_eq!(rig.answer(), (ContextKey::Terminal(term(1)), ctx("a")));
    }

    #[test]
    fn locate_for_a_probe_is_answered_once_and_not_tracked() {
        let dir = tempfile::tempdir().unwrap();
        let probe_file = temp_file(&dir, "probe-head");
        let term_file = temp_file(&dir, "term-head");
        let rig = Setup {
            folders: vec!["p", "t"],
            watches: vec![("p", probe_file.clone()), ("t", term_file.clone())],
            cfg: Some(fast_poll()),
            ..Setup::default()
        }
        .start();
        rig.host.locate(ContextKey::Probe(7), "/f/p".to_owned());
        assert_eq!(rig.call(), "/f/p");
        assert_eq!(rig.answer(), (ContextKey::Probe(7), ctx("p")));
        // A tracked terminal elsewhere keeps the poll running.
        rig.host
            .locate(ContextKey::Terminal(term(1)), "/f/t".to_owned());
        assert_eq!(rig.call(), "/f/t");
        assert_eq!(rig.answer(), (ContextKey::Terminal(term(1)), ctx("t")));

        touch(&probe_file, 1_000_000);
        rig.no_call();

        // The poll is running: the terminal's file is seen.
        touch(&term_file, 1_000_000);
        assert_eq!(rig.call(), "/f/t");
    }

    #[test]
    fn same_folder_burst_resolves_once() {
        let mut rig = Setup {
            folders: vec!["w"],
            gated: true,
            ..Setup::default()
        }
        .start();
        rig.host
            .locate(ContextKey::Terminal(term(0)), "/f/w".to_owned());
        assert_eq!(rig.call(), "/f/w"); // held at the gate
        for n in 1..=30 {
            rig.host
                .locate(ContextKey::Terminal(term(n)), "/f/w".to_owned());
        }
        drop(rig.gate.take()); // release every resolve
        let mut answered = Vec::new();
        for _ in 0..31 {
            let (key, got) = rig.answer();
            assert_eq!(got, ctx("w"));
            answered.push(key);
        }
        answered.sort_by_key(|k| match k {
            ContextKey::Terminal(t) => t.get(),
            ContextKey::Probe(_) => u64::MAX,
        });
        let want: Vec<_> = (0..=30).map(|n| ContextKey::Terminal(term(n))).collect();
        assert_eq!(answered, want);
        assert_eq!(rig.call(), "/f/w"); // the second and last resolve
        rig.no_call();
    }

    #[test]
    fn refreshes_are_coalesced_to_one_per_interval() {
        let rig = Setup {
            folders: vec!["a"],
            cfg: Some(fast_poll()),
            ..Setup::default()
        }
        .start();
        rig.host
            .locate(ContextKey::Terminal(term(1)), "/f/a".to_owned());
        assert_eq!(rig.call(), "/f/a");
        rig.answer();
        rig.no_call(); // longer than refresh_min: the next refresh may run at once

        for _ in 0..5 {
            rig.host.refresh(term(1));
        }
        let start = std::time::Instant::now();
        assert_eq!(rig.call(), "/f/a"); // at once
        assert_eq!(rig.call(), "/f/a"); // trailing, at the end of the interval
        assert!(start.elapsed() < Duration::from_secs(1));
        assert!(start.elapsed() >= Duration::from_millis(150));
        rig.no_call();
    }

    #[test]
    fn changed_watch_file_triggers_a_resolve() {
        let dir = tempfile::tempdir().unwrap();
        let head = temp_file(&dir, "HEAD");
        let rig = Setup {
            folders: vec!["a"],
            watches: vec![("a", head.clone())],
            cfg: Some(fast_poll()),
            ..Setup::default()
        }
        .start();
        rig.host
            .locate(ContextKey::Terminal(term(1)), "/f/a".to_owned());
        assert_eq!(rig.call(), "/f/a");
        assert_eq!(rig.answer(), (ContextKey::Terminal(term(1)), ctx("a")));

        rig.answers
            .lock()
            .unwrap()
            .insert("/f/a".to_owned(), fact("a2"));
        touch(&head, 1_000_000);
        assert_eq!(rig.call(), "/f/a");
        assert_eq!(rig.answer(), (ContextKey::Terminal(term(1)), ctx("a2")));
        rig.no_call();
        assert_eq!(rig.sent.try_recv(), Err(TryRecvError::Empty));
    }

    #[test]
    fn a_vanishing_watch_file_triggers_a_resolve() {
        let dir = tempfile::tempdir().unwrap();
        let head = temp_file(&dir, "HEAD");
        let rig = Setup {
            folders: vec!["a"],
            watches: vec![("a", head.clone())],
            cfg: Some(fast_poll()),
            ..Setup::default()
        }
        .start();
        rig.host
            .locate(ContextKey::Terminal(term(1)), "/f/a".to_owned());
        assert_eq!(rig.call(), "/f/a");
        rig.answer();
        std::fs::remove_file(&head).unwrap();
        assert_eq!(rig.call(), "/f/a");
        File::create(&head).unwrap();
        assert_eq!(rig.call(), "/f/a");
    }

    #[test]
    fn unchanged_results_are_not_resent() {
        let rig = Setup {
            folders: vec!["a", "b"],
            ..Setup::default()
        }
        .start();
        let t = ContextKey::Terminal(term(1));
        rig.host.locate(t, "/f/a".to_owned());
        assert_eq!(rig.call(), "/f/a");
        assert_eq!(rig.answer(), (t, ctx("a")));

        rig.host.locate(t, "/f/a".to_owned());
        assert_eq!(rig.call(), "/f/a");
        rig.barrier(1); // its answer is the next one: nothing was resent

        rig.host.locate(t, "/f/b".to_owned());
        assert_eq!(rig.call(), "/f/b");
        assert_eq!(rig.answer(), (t, ctx("b")));
    }

    #[test]
    fn forget_stops_polling() {
        let dir = tempfile::tempdir().unwrap();
        let head = temp_file(&dir, "HEAD");
        let rig = Setup {
            folders: vec!["a"],
            watches: vec![("a", head.clone())],
            cfg: Some(fast_poll()),
            ..Setup::default()
        }
        .start();
        rig.host
            .locate(ContextKey::Terminal(term(1)), "/f/a".to_owned());
        assert_eq!(rig.call(), "/f/a");
        rig.answer();

        rig.host.forget(term(1));
        rig.barrier(1);
        touch(&head, 1_000_000);
        rig.no_call();

        rig.host.refresh(term(1)); // forgotten: nothing to refresh
        rig.no_call();
    }

    #[test]
    fn a_panicking_provider_does_not_kill_the_host() {
        let rig = Setup {
            folders: vec!["boom", "ok"],
            panic_on: Some("/f/boom"),
            ..Setup::default()
        }
        .start();
        rig.host
            .locate(ContextKey::Terminal(term(1)), "/f/boom".to_owned());
        assert_eq!(rig.call(), "/f/boom");
        assert_eq!(
            rig.answer(),
            (ContextKey::Terminal(term(1)), TerminalContext::default())
        );

        rig.host
            .locate(ContextKey::Terminal(term(2)), "/f/ok".to_owned());
        assert_eq!(rig.call(), "/f/ok");
        assert_eq!(rig.answer(), (ContextKey::Terminal(term(2)), ctx("ok")));
    }

    #[test]
    fn resolves_never_overlap() {
        let names = ["a", "b", "c", "d", "e", "f", "g", "h", "i", "j"];
        let mut rig = Setup {
            folders: names.to_vec(),
            gated: true,
            ..Setup::default()
        }
        .start();
        for (n, name) in (1..).zip(names) {
            rig.host
                .locate(ContextKey::Terminal(term(n)), format!("/f/{name}"));
        }
        rig.call(); // the first resolve, held at the gate
        rig.no_call(); // no second one starts meanwhile
        drop(rig.gate.take());
        for _ in 0..names.len() {
            rig.answer();
        }
        assert_eq!(rig.most_in_flight.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn drop_joins_the_thread() {
        let rig = Setup {
            folders: vec!["a"],
            ..Setup::default()
        }
        .start();
        rig.host
            .locate(ContextKey::Terminal(term(1)), "/f/a".to_owned());
        rig.answer();
        let Rig { host, alive, .. } = rig;
        assert_eq!(alive.try_recv(), Err(TryRecvError::Empty));
        drop(host);
        // Joined: the provider was dropped before `drop` returned.
        assert_eq!(alive.try_recv(), Err(TryRecvError::Disconnected));
    }

    fn short_stop() -> HostConfig {
        HostConfig::default().with_stop_wait(Duration::from_millis(100))
    }

    #[test]
    fn drop_returns_when_a_provider_never_returns() {
        let mut rig = Setup {
            folders: vec!["a"],
            gated: true,
            cfg: Some(short_stop()),
            ..Setup::default()
        }
        .start();
        rig.host
            .locate(ContextKey::Terminal(term(1)), "/f/a".to_owned());
        rig.call(); // the resolve, held at the gate
        let gate = rig.gate.take().unwrap();
        let Rig { host, alive, .. } = rig;
        let (done_tx, done) = unbounded();
        thread::spawn(move || {
            drop(host);
            let _ = done_tx.send(());
        });
        done.recv_timeout(WAIT)
            .expect("drop returns although the provider is stuck");
        assert_eq!(alive.try_recv(), Err(TryRecvError::Empty));
        drop(gate); // the stuck resolve finishes; the detached thread ends
        assert_eq!(
            alive.recv_timeout(WAIT),
            Err(RecvTimeoutError::Disconnected)
        );
    }

    #[test]
    fn drop_joins_a_resolve_that_finishes_inside_the_wait() {
        let mut rig = Setup {
            folders: vec!["a"],
            gated: true,
            cfg: Some(HostConfig::default().with_stop_wait(WAIT)),
            ..Setup::default()
        }
        .start();
        rig.host
            .locate(ContextKey::Terminal(term(1)), "/f/a".to_owned());
        rig.call();
        let gate = rig.gate.take().unwrap();
        let Rig { host, alive, .. } = rig;
        let opener = thread::spawn(move || {
            thread::sleep(Duration::from_millis(100));
            drop(gate);
        });
        drop(host);
        // Joined, not detached: the provider is already gone.
        assert_eq!(alive.try_recv(), Err(TryRecvError::Disconnected));
        opener.join().unwrap();
    }

    #[test]
    fn a_panicking_sink_loses_one_send_not_the_host() {
        let rig = Setup {
            folders: vec!["a"],
            sink_panics_on: Some(1),
            cfg: Some(fast_poll()),
            ..Setup::default()
        }
        .start();
        rig.host
            .locate(ContextKey::Terminal(term(1)), "/f/a".to_owned());
        assert_eq!(rig.call(), "/f/a"); // resolved; its send panics and is lost
        // The lost send is not recorded as delivered: a refresh sends the same context again.
        rig.host.refresh(term(1));
        assert_eq!(rig.call(), "/f/a");
        assert_eq!(rig.answer(), (ContextKey::Terminal(term(1)), ctx("a")));
        // The host still serves: a probe in the same drain order answers through the sink.
        rig.host.locate(ContextKey::Probe(7), "/f/a".to_owned());
        assert_eq!(rig.call(), "/f/a");
        assert_eq!(rig.answer(), (ContextKey::Probe(7), ctx("a")));
    }

    #[test]
    fn a_lost_empty_context_after_a_cd_is_sent_again_on_the_retry() {
        let rig = Setup {
            folders: vec!["a", "b"],
            sink_panics_on: Some(2),
            cfg: Some(fast_poll()),
            ..Setup::default()
        }
        .start();
        let t = ContextKey::Terminal(term(1));
        rig.host.locate(t, "/f/a".to_owned());
        assert_eq!(rig.call(), "/f/a");
        assert_eq!(rig.answer(), (t, ctx("a")));

        // The shell moves to `b`, whose lookup is unknown; the empty context's send panics and is lost.
        rig.set_unknown("b", Some(SOON));
        rig.host.locate(t, "/f/b".to_owned());
        assert_eq!(rig.call(), "/f/b");
        // The loss is not recorded as delivered: the retry sends the empty context again.
        assert_eq!(rig.call(), "/f/b");
        assert_eq!(rig.answer(), (t, TerminalContext::default()));
    }

    #[test]
    fn drop_returns_at_once_when_the_thread_died_of_a_panic() {
        // Covers only `ContextHost::drop` on a thread that ended by a panic. The real thread catches its panics
        // (`run_guarded`) and returns normally, so this does not exercise the spawner's unwind path.
        let (tx, _rx) = unbounded();
        let (finished_tx, finished) = crossbeam_channel::bounded::<()>(0);
        let handle = thread::spawn(move || {
            let _finished = Finished(finished_tx);
            panic!("the thread dies");
        });
        assert_eq!(
            finished.recv_timeout(WAIT),
            Err(RecvTimeoutError::Disconnected)
        );
        let host = ContextHost {
            tx,
            thread: Some((handle, finished)),
            stop_wait: WAIT,
        };
        let started = Instant::now();
        drop(host);
        assert!(
            started.elapsed() < WAIT / 2,
            "drop waited out the stop time: {:?}",
            started.elapsed()
        );
    }

    fn provider(result: Result<Option<ContextFact>, ContextRetry>) -> Box<dyn ContextProvider> {
        Box::new(Scripted(result))
    }

    fn retry(secs: u64) -> ContextRetry {
        ContextRetry {
            after: Duration::from_secs(secs),
        }
    }

    fn quiet_sink() -> Arc<dyn ContextSink> {
        Arc::new(ChannelSink(unbounded().0))
    }

    #[test]
    fn with_several_providers_one_unknown_makes_the_answer_unknown_and_the_earliest_retry_wins() {
        let providers = vec![
            provider(Err(retry(100))),
            provider(Err(retry(300))),
            provider(Ok(Some(fact("a")))),
        ];
        let mut host = Host::new(providers, quiet_sink(), HostConfig::default());
        let before = Instant::now();
        let Resolved::Unknown(Some(at)) = host.resolve("/f/a") else {
            panic!("one unknown provider must make the answer unknown");
        };
        assert!(
            at >= before + Duration::from_secs(100) && at < before + Duration::from_secs(200),
            "the retry is the shorter, 100 s: {:?}",
            at.saturating_duration_since(before)
        );
    }

    #[test]
    fn a_zero_refresh_interval_is_floored() {
        let cfg = HostConfig::new(Duration::ZERO, Duration::ZERO);
        let host = Host::new(Vec::new(), quiet_sink(), cfg);
        assert_eq!(host.cfg.refresh_min, MIN_REFRESH);
        assert_eq!(host.cfg.watch_poll, MIN_REFRESH);
    }

    #[test]
    fn drop_of_a_host_whose_thread_never_started_returns() {
        let (tx, _rx) = unbounded();
        drop(ContextHost {
            tx,
            thread: None,
            stop_wait: Duration::from_millis(100),
        });
    }
}
