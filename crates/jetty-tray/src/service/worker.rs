//! The worker threads that make the desktop's bus calls, so a hung notification server or tray host never stalls
//! the service loop: it only queues work here and reads results back over a channel.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use crossbeam_channel::{
    Receiver, RecvTimeoutError, Sender, TryRecvError, TrySendError, bounded, unbounded,
};

use super::Subject;
use super::servers::Servers;
use crate::model::{Notification, NotificationEvent, Shown, TrayModel};
use crate::ports::{NotificationClient, Notifier, TrayIcon};

/// The most notification calls queued for a slow server; more are dropped.
const NOTIFY_QUEUE: usize = 64;
/// The most tray calls queued for a slow host (at most one `Set` among them); more are dropped.
const ICON_QUEUE: usize = 16;

/// A call for the notification worker.
enum NoteJob {
    Show {
        subject: Subject,
        note: Notification,
    },
    /// Close the notification `id` at `server`, the one that gave it.
    Close { id: u32, server: String },
    /// Read the capabilities now if the worker has no answer for the generation the loop wants
    /// ([`NoteWorker::read_capabilities`]). Only a nudge: without it the worker reads them before its next show.
    Capabilities,
}

/// What the notification worker reports back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum NoteDone {
    /// The server's capabilities are known: whether it renders body markup.
    ///
    /// `generation` is the one the worker read them for: an answer read before the notification server changed
    /// may be the old server's.
    Markup { markup: bool, generation: u64 },
    /// A notification for `subject` was shown with `id` by `server` (the one that answered, which the loop compares
    /// with the server it knows: see `servers.rs`).
    Shown {
        subject: Subject,
        id: u32,
        server: String,
    },
    /// A notification for `subject` could not be shown.
    Failed { subject: Subject },
}

/// The thread that owns the [`Notifier`], and the events of its client.
pub(super) struct NoteWorker {
    jobs: Sender<NoteJob>,
    /// Results, in the order the calls finished.
    pub(super) done: Receiver<NoteDone>,
    /// What the notification server reports to this worker's client ([`NotificationClient::events`]).
    pub(super) events: Receiver<NotificationEvent>,
    /// Which server the client's answers are trusted from, starting from [`NotificationClient::owner`].
    pub(super) servers: Servers,
    /// Set by [`NoteWorker::retire`]: whatever the worker shows from then on, it closes itself, at the server that
    /// showed it, and does not report. The worker reports a show only while holding this lock and seeing it unset,
    /// so each answered show is either reported (and closed by the loop) or closed by the worker: exactly once.
    retired: Arc<Mutex<bool>>,
    /// The server generation whose capabilities the loop wants ([`NoteWorker::read_capabilities`]).
    wanted: Arc<AtomicU64>,
    /// The worker's thread.
    thread: thread::JoinHandle<()>,
    /// Disconnects when the thread's loop has ended (nothing is ever sent on it).
    ended: Receiver<()>,
}

impl NoteWorker {
    /// Starts `jetty-tray-notify` owning the client's notifier, in the notification server's `generation`. It
    /// asks for the capabilities first, and again before a notification while it has no answer for the
    /// generation the loop wants. It ends when the worker is dropped or retired, after the calls queued.
    pub(super) fn start<N: Notifier + 'static>(
        client: NotificationClient<N>,
        generation: u64,
    ) -> std::io::Result<Self> {
        let NotificationClient {
            notifier: n,
            events,
            owner,
        } = client;
        let (jobs, rx) = bounded(NOTIFY_QUEUE);
        let (tx, done) = unbounded();
        let retired = Arc::new(Mutex::new(false));
        let wanted = Arc::new(AtomicU64::new(generation));
        let state = Shared {
            retired: Arc::clone(&retired),
            wanted: Arc::clone(&wanted),
        };
        let (end_tx, ended) = bounded(0);
        let thread = thread::Builder::new()
            .name("jetty-tray-notify".into())
            .spawn(move || {
                let _end = end_tx;
                serve_notes(&n, &rx, &tx, &state);
            })?;
        Ok(Self {
            jobs,
            done,
            events,
            servers: Servers::new(owner),
            retired,
            wanted,
            thread,
            ended,
        })
    }

    /// Starts retiring the worker; [`NoteWorker::into_retired`] finishes it. Every result it has reported so far
    /// is returned, in order; a notification still being shown is closed by the worker as soon as the server
    /// answers (at that server, whoever owns the service's name by then) and never reported, and a show still
    /// queued is never made. The calls queued before (the closes) still go out. Each answered show is thus either
    /// in the list (the caller closes it) or closed by the worker, never both.
    pub(super) fn retire(&self) -> Vec<NoteDone> {
        // Under the lock the worker reports with: every report sent before it is in the list, and none follows.
        *self.retired.lock().unwrap_or_else(PoisonError::into_inner) = true;
        self.done.try_iter().collect()
    }

    /// Keeps only what waiting for the thread needs. The job queue closes, so the thread ends after the calls
    /// already queued; the results and the client's events are dropped, so nothing the old client reports
    /// reaches the loop again (its subscriptions end with their next signal), however long its last calls take.
    pub(super) fn into_retired(self) -> Retired {
        Retired {
            thread: self.thread,
            ended: self.ended,
        }
    }

    /// Queues a notification for `subject`; dropped with a warning when the server has fallen behind. Whether it
    /// was queued (if so, a `Shown` or `Failed` follows).
    pub(super) fn show(&self, subject: Subject, note: Notification) -> bool {
        self.queue(NoteJob::Show { subject, note })
    }

    /// Asks for the capabilities of the notification server's `generation` (a new server has taken the name); a
    /// [`NoteDone::Markup`] of that generation follows when it answers. The request cannot be dropped: if the
    /// queue is full, the worker still reads them before its next notification.
    pub(super) fn read_capabilities(&self, generation: u64) {
        self.wanted.store(generation, Ordering::SeqCst);
        match self.jobs.try_send(NoteJob::Capabilities) {
            Ok(()) => {}
            Err(TrySendError::Full(_)) => {
                tracing::debug!(
                    "the notification service is busy; capabilities are read before the next show"
                );
            }
            Err(TrySendError::Disconnected(_)) => {
                tracing::warn!("the notification worker has stopped");
            }
        }
    }

    /// Queues closing the notification `id` at `server`, the one that gave it.
    pub(super) fn close(&self, id: u32, server: &str) {
        self.queue(NoteJob::Close {
            id,
            server: server.to_owned(),
        });
    }

    fn queue(&self, job: NoteJob) -> bool {
        match self.jobs.try_send(job) {
            Ok(()) => true,
            Err(TrySendError::Full(_)) => {
                tracing::warn!("the notification service is not keeping up; dropping a call");
                false
            }
            Err(TrySendError::Disconnected(_)) => {
                tracing::warn!("the notification worker has stopped");
                false
            }
        }
    }
}

/// A retired notification worker's thread, still making the calls queued before it was retired (the closes).
pub(super) struct Retired {
    thread: thread::JoinHandle<()>,
    /// Disconnects when the thread's loop has ended (nothing is ever sent on it).
    ended: Receiver<()>,
}

impl Retired {
    /// Whether the thread has made its last call.
    pub(super) fn has_ended(&self) -> bool {
        self.ended.try_recv() == Err(TryRecvError::Disconnected)
    }

    /// Waits for the thread to make its last call, at most `wait`: a hung server must not hold the helper's
    /// exit. A thread that does not end in time is left behind, and the process exit ends it.
    pub(super) fn finish(self, wait: Duration) {
        // Nothing is ever sent: the wait ends when the thread's loop does, or at the deadline.
        if self.ended.recv_timeout(wait) == Err(RecvTimeoutError::Timeout) {
            tracing::warn!("the notification service did not finish in time; leaving it");
            return;
        }
        if self.thread.join().is_err() {
            tracing::warn!("the notification worker panicked");
        }
    }
}

/// What the worker thread shares with its [`NoteWorker`].
struct Shared {
    retired: Arc<Mutex<bool>>,
    wanted: Arc<AtomicU64>,
}

/// Asks `n` whether it renders markup and reports the answer, tagged with the generation wanted when it asked;
/// that generation if it answered.
fn report_markup<N: Notifier>(n: &N, done: &Sender<NoteDone>, wanted: &AtomicU64) -> Option<u64> {
    let generation = wanted.load(Ordering::SeqCst);
    match n.body_markup() {
        Ok(markup) => {
            let _ = done.send(NoteDone::Markup { markup, generation });
            Some(generation)
        }
        Err(e) => {
            tracing::debug!(error = %e, "no notification capabilities yet");
            None
        }
    }
}

fn serve_notes<N: Notifier>(
    n: &N,
    jobs: &Receiver<NoteJob>,
    done: &Sender<NoteDone>,
    state: &Shared,
) {
    let Shared { retired, wanted } = state;
    // The generation of the last answer; `None` while there is none.
    let mut answered = report_markup(n, done, wanted);
    let outdated = |answered: Option<u64>| answered != Some(wanted.load(Ordering::SeqCst));
    for job in jobs {
        match job {
            NoteJob::Show { subject, note } => {
                if *retired.lock().unwrap_or_else(PoisonError::into_inner) {
                    continue;
                }
                if outdated(answered) {
                    answered = report_markup(n, done, wanted);
                }
                match n.notify(&note) {
                    Ok(Shown { id, server }) => {
                        // Reported under the lock `NoteWorker::retire` sets the flag with, so it is either in
                        // retire's list or closed here, never both.
                        let reported = {
                            let gone = retired.lock().unwrap_or_else(PoisonError::into_inner);
                            if !*gone {
                                let _ = done.send(NoteDone::Shown {
                                    subject,
                                    id,
                                    server: server.clone(),
                                });
                            }
                            !*gone
                        };
                        // At the server that answered: an id means nothing to any other.
                        if !reported {
                            close(n, id, &server);
                        }
                    }
                    Err(e) => {
                        tracing::warn!(error = %e, "a notification could not be shown");
                        let _ = done.send(NoteDone::Failed { subject });
                    }
                }
            }
            NoteJob::Capabilities => {
                if outdated(answered) {
                    answered = report_markup(n, done, wanted);
                }
            }
            NoteJob::Close { id, server } => close(n, id, &server),
        }
    }
}

/// Closes the notification `id` at `server`; a failure is logged (the server may have gone).
fn close<N: Notifier>(n: &N, id: u32, server: &str) {
    if let Err(e) = n.close(id, server) {
        tracing::debug!(error = %e, id, server, "a notification could not be closed");
    }
}

/// A call for the tray worker. `Set` applies the latest model, whatever it is when the worker gets there.
enum IconJob {
    Set,
    Hide,
}

/// The thread that owns the [`TrayIcon`].
pub(super) struct IconWorker {
    jobs: Sender<IconJob>,
    latest: Arc<Mutex<Option<TrayModel>>>,
}

impl IconWorker {
    /// Starts `jetty-tray-icon` owning `t`; it ends when the worker is dropped (after the call in progress).
    pub(super) fn start<T: TrayIcon + 'static>(t: T) -> std::io::Result<Self> {
        let (jobs, rx) = bounded(ICON_QUEUE);
        let latest = Arc::new(Mutex::new(None));
        let slot = Arc::clone(&latest);
        thread::Builder::new()
            .name("jetty-tray-icon".into())
            .spawn(move || serve_icon(&t, &rx, &slot))?;
        Ok(Self { jobs, latest })
    }

    /// Shows `model`: it replaces any model not yet applied, so a slow host only ever gets the latest. A `Set`
    /// is queued only when the slot was empty (a full slot already has one queued), so models never crowd an
    /// explicit hide out of the queue.
    pub(super) fn set(&self, model: TrayModel) {
        let was_empty = self.slot().replace(model).is_none();
        if was_empty && !self.queue(IconJob::Set) {
            // Nothing will apply it: empty the slot so the next model queues again.
            self.slot().take();
        }
    }

    fn slot(&self) -> std::sync::MutexGuard<'_, Option<TrayModel>> {
        self.latest.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Hides the icon, after every model queued before.
    pub(super) fn hide(&self) {
        self.queue(IconJob::Hide);
    }

    /// Queues `job`; whether it was queued.
    fn queue(&self, job: IconJob) -> bool {
        match self.jobs.try_send(job) {
            Ok(()) => true,
            Err(TrySendError::Full(_)) => {
                tracing::warn!("the tray host is not keeping up; dropping a call");
                false
            }
            Err(TrySendError::Disconnected(_)) => {
                tracing::warn!("the tray worker has stopped");
                false
            }
        }
    }
}

fn serve_icon<T: TrayIcon>(t: &T, jobs: &Receiver<IconJob>, latest: &Mutex<Option<TrayModel>>) {
    for job in jobs {
        let result = match job {
            IconJob::Set => {
                let model = latest.lock().unwrap_or_else(PoisonError::into_inner).take();
                model.map_or(Ok(()), |m| t.set(m))
            }
            IconJob::Hide => t.hide(),
        };
        if let Err(e) = result {
            tracing::warn!(error = %e, "the tray icon could not be updated");
        }
    }
}

/// Notification events for ids the service does not know yet. The server's signal (a click) and the reply that
/// carries the id travel on different channels, so a click can overtake its id; such events wait here briefly and
/// replay once the id is known. Ids of other applications' notifications (a server may broadcast its signals)
/// never match and expire.
#[derive(Debug, Default)]
pub(super) struct Early(VecDeque<(u32, NotificationEvent, Instant)>);

impl Early {
    /// How long an event waits for its id.
    const KEEP: Duration = Duration::from_secs(2);
    /// The most events kept; the oldest goes first.
    const MAX: usize = 16;

    /// Keeps `event` for notification `id`, seen at `now`.
    pub(super) fn push(&mut self, id: u32, event: NotificationEvent, now: Instant) {
        self.0
            .retain(|(_, _, at)| now.saturating_duration_since(*at) <= Self::KEEP);
        if self.0.len() == Self::MAX {
            self.0.pop_front();
        }
        self.0.push_back((id, event, now));
    }

    /// The kept events for `id` that are still fresh at `now`, oldest first.
    pub(super) fn take(&mut self, id: u32, now: Instant) -> Vec<NotificationEvent> {
        let mut out = Vec::new();
        self.0.retain(|(i, e, at)| {
            if *i == id {
                if now.saturating_duration_since(*at) <= Self::KEEP {
                    out.push(e.clone());
                }
                false
            } else {
                true
            }
        });
        out
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use crate::TrayError;
    use jetty_protocol::TerminalId;

    /// A tray icon whose calls go to `calls`; each call first reports itself on `entered` and waits on `gate`.
    struct GatedIcon {
        entered: Sender<()>,
        gate: Receiver<()>,
        calls: Sender<Option<String>>,
    }

    impl GatedIcon {
        fn call(&self, what: Option<String>) {
            self.entered.send(()).unwrap();
            let _ = self.gate.recv();
            self.calls.send(what).unwrap();
        }
    }

    impl TrayIcon for GatedIcon {
        /// Reports the model's tooltip.
        fn set(&self, m: TrayModel) -> Result<(), TrayError> {
            self.call(Some(m.tooltip));
            Ok(())
        }

        /// Reports `None`.
        fn hide(&self) -> Result<(), TrayError> {
            self.call(None);
            Ok(())
        }
    }

    fn model(tooltip: &str) -> TrayModel {
        TrayModel {
            tooltip: tooltip.into(),
            ..TrayModel::default()
        }
    }

    #[test]
    fn a_hung_host_gets_the_latest_model_and_still_the_hide() {
        let wait = Duration::from_secs(2);
        let (entered_tx, entered) = unbounded();
        let (gate_tx, gate) = unbounded();
        let (calls_tx, calls) = unbounded();
        let w = IconWorker::start(GatedIcon {
            entered: entered_tx,
            gate,
            calls: calls_tx,
        })
        .unwrap();
        w.set(model("first"));
        entered.recv_timeout(wait).unwrap(); // the host hangs inside this call
        for i in 0..100 {
            w.set(model(&format!("m{i}")));
        }
        w.hide();
        for _ in 0..3 {
            gate_tx.send(()).unwrap();
        }
        let got: Vec<_> = (0..3).map(|_| calls.recv_timeout(wait).unwrap()).collect();
        assert_eq!(got, [Some("first".into()), Some("m99".into()), None]);
    }

    /// A notification service whose `notify` reports itself on `entered` and waits on `gate`, then answers id 1
    /// from the server `:1.7`; `close` reports the id and the server on `closes`; `body_markup` answers `false`.
    struct GatedNotifier {
        entered: Sender<()>,
        gate: Receiver<()>,
        closes: Sender<(u32, String)>,
    }

    impl Notifier for GatedNotifier {
        fn body_markup(&self) -> Result<bool, TrayError> {
            Ok(false)
        }

        fn notify(&self, _: &Notification) -> Result<Shown, TrayError> {
            self.entered.send(()).unwrap();
            let _ = self.gate.recv();
            Ok(Shown {
                id: 1,
                server: ":1.7".into(),
            })
        }

        fn close(&self, id: u32, server: &str) -> Result<(), TrayError> {
            self.closes.send((id, server.into())).unwrap();
            Ok(())
        }
    }

    /// The closes a [`GatedNotifier`] made: each id and the server it was closed at.
    type Closes = Receiver<(u32, String)>;

    /// A worker on a [`GatedNotifier`]: the worker, `entered`, the gate's sender and `closes`.
    fn gated() -> (NoteWorker, Receiver<()>, Sender<()>, Closes) {
        let (entered_tx, entered) = unbounded();
        let (gate_tx, gate) = unbounded();
        let (closes_tx, closes) = unbounded();
        let notifier = GatedNotifier {
            entered: entered_tx,
            gate,
            closes: closes_tx,
        };
        let w = NoteWorker::start(
            NotificationClient {
                notifier,
                events: crossbeam_channel::never(),
                owner: Some(":1.1".into()),
            },
            0,
        )
        .unwrap();
        (w, entered, gate_tx, closes)
    }

    fn note() -> Notification {
        Notification {
            summary: "s".into(),
            body: "b".into(),
            urgency: 1,
            expiry: crate::model::Expiry::ServiceDefault,
        }
    }

    #[test]
    fn a_show_answered_after_retirement_is_closed_at_the_server_that_answered() {
        let wait = Duration::from_secs(2);
        let (w, entered, gate_tx, closes) = gated();
        assert!(w.show(Subject::Terminal(TerminalId::from(1)), note()));
        entered.recv_timeout(wait).unwrap(); // the server hangs inside this show
        assert_eq!(
            w.retire(),
            [NoteDone::Markup {
                markup: false,
                generation: 0
            }]
        );
        // `:1.7` answers; whoever owns the service's name by now, the close goes to `:1.7`, which gave the id.
        gate_tx.send(()).unwrap();
        assert_eq!(closes.recv_timeout(wait).unwrap(), (1, ":1.7".to_owned()));
    }

    #[test]
    fn a_show_answered_after_retirement_is_closed_once_and_never_reported() {
        let wait = Duration::from_secs(2);
        let (w, entered, gate_tx, closes) = gated();
        assert!(w.show(Subject::Terminal(TerminalId::from(1)), note()));
        entered.recv_timeout(wait).unwrap(); // the server hangs inside this show
        assert!(matches!(w.retire().as_slice(), [NoteDone::Markup { .. }]));
        gate_tx.send(()).unwrap();
        // The worker closes it; nothing reports it, so nobody else closes it too.
        assert_eq!(closes.recv_timeout(wait).unwrap(), (1, ":1.7".to_owned()));
        w.close(9, ":1.1");
        assert_eq!(closes.recv_timeout(wait).unwrap(), (9, ":1.1".to_owned()));
        assert_eq!(w.done.try_recv().ok(), None);
    }

    #[test]
    fn a_show_answered_before_retirement_is_reported_and_left_to_the_loop() {
        let wait = Duration::from_secs(2);
        let (w, entered, gate_tx, closes) = gated();
        let term = Subject::Terminal(TerminalId::from(1));
        assert!(w.show(term, note()));
        entered.recv_timeout(wait).unwrap();
        gate_tx.send(()).unwrap();
        // A close queued after the show is made once the worker is done with the show.
        w.close(9, ":1.1");
        assert_eq!(closes.recv_timeout(wait).unwrap(), (9, ":1.1".to_owned()));
        let shown = NoteDone::Shown {
            subject: term,
            id: 1,
            server: ":1.7".into(),
        };
        assert!(w.retire().contains(&shown));
        // The loop closes what retire reported; the worker does not close it as well.
        w.close(10, ":1.1");
        assert_eq!(closes.recv_timeout(wait).unwrap(), (10, ":1.1".to_owned()));
    }

    #[test]
    fn a_capabilities_request_is_not_dropped_by_a_full_queue() {
        let wait = Duration::from_secs(2);
        let (w, entered, gate_tx, closes) = gated();
        let term = Subject::Terminal(TerminalId::from(1));
        assert!(w.show(term, note()));
        entered.recv_timeout(wait).unwrap(); // the server hangs inside this show
        for id in 0..NOTIFY_QUEUE {
            w.close(u32::try_from(id).unwrap(), ":1.1");
        }
        // The queue is full: the nudge is dropped, the request is not.
        w.read_capabilities(1);
        gate_tx.send(()).unwrap();
        for _ in 0..NOTIFY_QUEUE {
            closes.recv_timeout(wait).unwrap();
        }
        assert!(w.show(term, note()));
        gate_tx.send(()).unwrap();
        let mut got = Vec::new();
        while got.len() < 4 {
            got.push(w.done.recv_timeout(wait).unwrap());
        }
        let generations: Vec<_> = got
            .iter()
            .filter_map(|d| match d {
                NoteDone::Markup { generation, .. } => Some(*generation),
                _ => None,
            })
            .collect();
        assert_eq!(
            generations,
            [0, 1],
            "read at start, then again before the next show: {got:?}"
        );
        assert!(matches!(got[3], NoteDone::Shown { .. }), "{got:?}");
    }

    fn click(id: u32) -> NotificationEvent {
        NotificationEvent::Clicked { id, token: None }
    }

    #[test]
    fn early_events_replay_in_order_for_their_id_only() {
        let t0 = Instant::now();
        let mut e = Early::default();
        e.push(1, click(1), t0);
        e.push(2, click(2), t0);
        e.push(1, NotificationEvent::Closed { id: 1 }, t0);
        assert_eq!(
            e.take(1, t0),
            [click(1), NotificationEvent::Closed { id: 1 }]
        );
        assert_eq!(e.take(1, t0), []);
        assert_eq!(e.take(2, t0), [click(2)]);
    }

    #[test]
    fn early_events_expire_and_are_capped() {
        let t0 = Instant::now();
        let mut e = Early::default();
        e.push(1, click(1), t0);
        assert_eq!(e.take(1, t0 + Early::KEEP + Duration::from_millis(1)), []);
        for id in 0..40 {
            e.push(id, click(id), t0);
        }
        assert_eq!(e.0.len(), Early::MAX);
        assert_eq!(e.take(0, t0), [], "the oldest were pushed out");
        assert_eq!(e.take(39, t0), [click(39)]);
    }
}
