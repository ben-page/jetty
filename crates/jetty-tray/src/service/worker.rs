//! The worker threads that make the desktop's bus calls, so a hung notification server or tray host never stalls
//! the service loop: it only queues work here and reads results back over a channel.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, RecvTimeoutError, Sender, TrySendError, bounded, unbounded};
use jetty_dbus::{Notification, NotificationEvent, TrayModel};
use jetty_protocol::TerminalId;

use crate::ports::{Notifier, TrayIcon};

/// The most notification calls queued for a slow server; more are dropped.
const NOTIFY_QUEUE: usize = 64;
/// The most tray calls queued for a slow host (at most one `Set` among them); more are dropped.
const ICON_QUEUE: usize = 16;
/// The capability that says the server renders markup in bodies.
const BODY_MARKUP: &str = "body-markup";

/// A call for the notification worker.
enum NoteJob {
    Show {
        term: TerminalId,
        note: Notification,
        /// The server generation the show was decided in ([`NoteDone::Shown`]).
        generation: u64,
    },
    Close(u32),
    /// Ask the server for its capabilities again.
    Capabilities,
}

/// What the notification worker reports back.
#[derive(Debug, Clone, Copy)]
pub(super) enum NoteDone {
    /// The server's capabilities are known: whether it renders body markup.
    Markup(bool),
    /// A notification for `term` was shown with the server's `id`.
    ///
    /// `generation` is the one the show was queued in: a show queued before the notification server changed
    /// may have been answered by either server, so its id cannot be trusted.
    Shown {
        term: TerminalId,
        id: u32,
        generation: u64,
    },
    /// A notification for `term` could not be shown.
    Failed { term: TerminalId },
}

/// The thread that owns the [`Notifier`].
pub(super) struct NoteWorker {
    jobs: Sender<NoteJob>,
    /// Results, in the order the calls finished.
    pub(super) done: Receiver<NoteDone>,
    /// Set by [`NoteWorker::retire`]: whatever the worker shows from then on, it closes itself.
    retired: Arc<AtomicBool>,
    /// The worker's thread.
    thread: thread::JoinHandle<()>,
    /// Disconnects when the thread's loop has ended (nothing is ever sent on it).
    ended: Receiver<()>,
}

impl NoteWorker {
    /// Starts `jetty-tray-notify` owning `n`. It asks for the capabilities first, and again before a notification
    /// while it has no answer. It ends when the worker is dropped (after the call in progress).
    pub(super) fn start<N: Notifier + 'static>(n: N) -> std::io::Result<Self> {
        let (jobs, rx) = bounded(NOTIFY_QUEUE);
        let (tx, done) = unbounded();
        let retired = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&retired);
        let (end_tx, ended) = bounded(0);
        let thread = thread::Builder::new()
            .name("jetty-tray-notify".into())
            .spawn(move || {
                let _end = end_tx;
                serve_notes(&n, &rx, &tx, &flag);
            })?;
        Ok(Self {
            jobs,
            done,
            retired,
            thread,
            ended,
        })
    }

    /// Starts retiring the worker, which the caller then drops without waiting for it. Every result it has
    /// reported so far is returned, in order; a notification still being shown is closed by the worker as soon
    /// as the server answers, and a show still queued is never made. The calls queued before (the closes) still
    /// go out.
    pub(super) fn retire(&self) -> Vec<NoteDone> {
        // The flag first: a result sent before the drain is in the list, one sent after sees the flag.
        self.retired.store(true, Ordering::SeqCst);
        self.done.try_iter().collect()
    }

    /// Ends the worker after the calls already queued and waits for it, at most `wait`: a hung server must not
    /// hold the helper's exit. Whether it ended in time (a thread that did not is left behind, and the process
    /// exit ends it).
    pub(super) fn finish(self, wait: Duration) -> bool {
        let Self {
            jobs,
            thread,
            ended,
            ..
        } = self;
        drop(jobs);
        // Nothing is ever sent: the wait ends when the thread's loop does, or at the deadline.
        if ended.recv_timeout(wait) == Err(RecvTimeoutError::Timeout) {
            tracing::warn!("the notification service did not finish in time; leaving it");
            return false;
        }
        if thread.join().is_err() {
            tracing::warn!("the notification worker panicked");
        }
        true
    }

    /// Queues a notification for `term`; dropped with a warning when the server has fallen behind. Whether it
    /// was queued (if so, a `Shown` or `Failed` follows).
    pub(super) fn show(&self, term: TerminalId, note: Notification, generation: u64) -> bool {
        self.queue(NoteJob::Show {
            term,
            note,
            generation,
        })
    }

    /// Queues reading the server's capabilities again (a new server has taken the name); a
    /// [`NoteDone::Markup`] follows when it answers.
    pub(super) fn read_capabilities(&self) {
        self.queue(NoteJob::Capabilities);
    }

    /// Queues closing the notification `id`.
    pub(super) fn close(&self, id: u32) {
        self.queue(NoteJob::Close(id));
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

/// Asks `n` for its capabilities and reports whether it renders markup; whether it answered.
fn report_markup<N: Notifier>(n: &N, done: &Sender<NoteDone>) -> bool {
    match n.capabilities() {
        Ok(caps) => {
            let _ = done.send(NoteDone::Markup(caps.iter().any(|c| c == BODY_MARKUP)));
            true
        }
        Err(e) => {
            tracing::debug!(error = %e, "no notification capabilities yet");
            false
        }
    }
}

fn serve_notes<N: Notifier>(
    n: &N,
    jobs: &Receiver<NoteJob>,
    done: &Sender<NoteDone>,
    retired: &AtomicBool,
) {
    let mut known = report_markup(n, done);
    for job in jobs {
        match job {
            NoteJob::Show {
                term,
                note,
                generation,
            } => {
                if retired.load(Ordering::SeqCst) {
                    continue;
                }
                if !known {
                    known = report_markup(n, done);
                }
                match n.notify(&note) {
                    Ok(id) => {
                        // Sent first, then the flag is read: see `NoteWorker::retire`.
                        let _ = done.send(NoteDone::Shown {
                            term,
                            id,
                            generation,
                        });
                        if retired.load(Ordering::SeqCst) {
                            let _ = n.close(id);
                        }
                    }
                    Err(e) => {
                        tracing::warn!(error = %e, "a notification could not be shown");
                        let _ = done.send(NoteDone::Failed { term });
                    }
                }
            }
            NoteJob::Capabilities => known = report_markup(n, done),
            NoteJob::Close(id) => {
                if let Err(e) = n.close(id) {
                    tracing::debug!(error = %e, id, "a notification could not be closed");
                }
            }
        }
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
