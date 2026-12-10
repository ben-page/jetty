//! Recently closed and the saved workspace layouts are written on their own
//! thread: a slow disk (`fsync`, rename) must never stall the router
//! (standards §1.4).

use std::cell::Cell;
use std::convert::Infallible;
use std::io;
use std::thread;
use std::time::Duration;

use crossbeam_channel::{Receiver, Sender, bounded, unbounded};
use jetty_core::{LayoutStore, NewerOnce, SavedLayout, SessionRecord, SessionStore};

use crate::join::{Joined, join_within};

/// How long a finishing server waits for its last saves of Recently closed and the layouts.
pub const STORE_WAIT: Duration = Duration::from_secs(5);

/// One save for the writer thread.
enum Save {
    Recent(Vec<SessionRecord>),
    Layout(SavedLayout),
}

/// Writes Recently closed lists to a [`SessionStore`] and saved workspace
/// layouts to a [`LayoutStore`] on the `jetty-persist` thread. Saves queue
/// without blocking; a newer save of a kind replaces an older one of that
/// kind that has not been written yet.
pub(crate) struct PersistWriter {
    tx: Option<Sender<Save>>,
    /// The loss of the thread was logged.
    lost_reported: Cell<bool>,
    thread: Option<thread::JoinHandle<()>>,
    /// Disconnected once the thread has ended (nothing is ever sent).
    ended: Receiver<Infallible>,
    /// How long [`finish`](Self::finish) waits for the last save.
    wait: Duration,
}

impl PersistWriter {
    /// Starts the writer thread, which owns `store` and `layouts`.
    /// [`finish`](Self::finish) waits at most `wait` for the last saves.
    ///
    /// # Errors
    /// The thread could not be started.
    pub(crate) fn spawn(
        store: Box<dyn SessionStore>,
        layouts: Box<dyn LayoutStore>,
        wait: Duration,
    ) -> io::Result<Self> {
        let (tx, rx) = unbounded::<Save>();
        let (ended_tx, ended) = bounded::<Infallible>(0);
        let thread = thread::Builder::new()
            .name("jetty-persist".into())
            .spawn(move || {
                // Dropped last, also on a panic: the store has gone first.
                let _ended = ended_tx;
                let (store, layouts) = (store, layouts);
                let (newer, newer_layouts) = (NewerOnce::new(), NewerOnce::new());
                // `recv` fails once the queue is closed and empty.
                while let Ok(first) = rx.recv() {
                    // Only the newest save of each kind matters.
                    let (mut recent, mut layout) = (None, None);
                    for save in std::iter::once(first).chain(rx.try_iter()) {
                        match save {
                            Save::Recent(items) => recent = Some(items),
                            Save::Layout(l) => layout = Some(l),
                        }
                    }
                    if let Some(items) = recent {
                        save_logged(&*store, &newer, &items);
                    }
                    if let Some(l) = layout {
                        save_layout_logged(&*layouts, &newer_layouts, &l);
                    }
                }
            })?;
        Ok(Self {
            tx: Some(tx),
            lost_reported: Cell::new(false),
            thread: Some(thread),
            ended,
            wait,
        })
    }

    /// Queues `items` (newest first) to be written. Never blocks.
    pub(crate) fn save(&self, items: Vec<SessionRecord>) {
        self.queue(Save::Recent(items));
    }

    /// Queues the workspace layouts to be written. Never blocks.
    pub(crate) fn save_layout(&self, layout: SavedLayout) {
        self.queue(Save::Layout(layout));
    }

    fn queue(&self, save: Save) {
        if let Some(tx) = &self.tx {
            // The queue is only closed once the thread has ended: after
            // `finish`, or because a store `save` panicked.
            if tx.send(save).is_err() && !self.lost_reported.replace(true) {
                tracing::error!("the persist thread is gone; nothing more is saved");
            }
        }
    }

    /// Closes the queue and waits for the last save to be written, at most
    /// the wait it was spawned with: a store that does not finish by then is
    /// left running, logged at `error`. Idempotent.
    pub(crate) fn finish(&mut self) {
        self.tx = None;
        let Some(t) = self.thread.take() else {
            return;
        };
        match join_within(&self.ended, Some(t), self.wait) {
            Joined::Ended { panicked: true } => tracing::error!("the persist thread panicked"),
            Joined::Ended { panicked: false } => {}
            Joined::TimedOut => tracing::error!(
                wait = ?self.wait,
                "the last save did not finish in time; Recently closed or the layouts may be stale"
            ),
        }
    }
}

/// Saves `items`; a refusal is logged, the first one to a newer file at `warn`, later ones at `debug`.
fn save_logged(store: &dyn SessionStore, newer: &NewerOnce, items: &[SessionRecord]) {
    if let Err(e) = store.save(items) {
        if newer.is_first(&e) {
            tracing::warn!(error = %e, "could not save Recently closed");
        } else {
            tracing::debug!(error = %e, "could not save Recently closed");
        }
    }
}

/// Saves `layout`; a refusal is logged as [`save_logged`] logs one.
fn save_layout_logged(store: &dyn LayoutStore, newer: &NewerOnce, layout: &SavedLayout) {
    if let Err(e) = store.save(layout) {
        if newer.is_first(&e) {
            tracing::warn!(error = %e, "could not save the workspace layouts");
        } else {
            tracing::debug!(error = %e, "could not save the workspace layouts");
        }
    }
}

impl Drop for PersistWriter {
    fn drop(&mut self) {
        self.finish();
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used)]

    use std::sync::{Arc, Mutex};

    use crossbeam_channel::{Receiver, Sender, bounded};
    use jetty_core::{SavedWorkspace, SessionId, StoreError, UnixSeconds};

    use super::*;
    use crate::router::test_support::LIVENESS;

    type Seen = Arc<Mutex<Vec<Vec<SessionRecord>>>>;

    fn rec(n: u64) -> Vec<SessionRecord> {
        vec![SessionRecord {
            id: SessionId::from(n),
            cwd: None,
            title: format!("s{n}"),
            closed_at_unix: UnixSeconds(n),
            last_command: None,
            agent: None,
            profile: None,
        }]
    }

    /// Records every save; the first blocks until `gate` sends.
    struct Store {
        seen: Seen,
        started: Sender<()>,
        gate: Receiver<()>,
    }

    impl SessionStore for Store {
        fn load(&self) -> Result<Vec<SessionRecord>, StoreError> {
            Ok(Vec::new())
        }
        fn save(&self, items: &[SessionRecord]) -> Result<(), StoreError> {
            let first = {
                let mut seen = self.seen.lock().expect("seen");
                seen.push(items.to_vec());
                seen.len() == 1
            };
            if first {
                let _ = self.started.send(());
                let _ = self.gate.recv();
            }
            Ok(())
        }
    }

    fn store() -> (Store, Seen, Receiver<()>, Sender<()>) {
        let seen: Seen = Arc::default();
        let (started_tx, started_rx) = bounded(1);
        let (gate_tx, gate_rx) = bounded(1);
        (
            Store {
                seen: Arc::clone(&seen),
                started: started_tx,
                gate: gate_rx,
            },
            seen,
            started_rx,
            gate_tx,
        )
    }

    /// Records every layout save.
    #[derive(Clone, Default)]
    struct Layouts(Arc<Mutex<Vec<SavedLayout>>>);

    impl LayoutStore for Layouts {
        fn load(&self) -> Result<SavedLayout, StoreError> {
            Ok(SavedLayout::default())
        }
        fn save(&self, layout: &SavedLayout) -> Result<(), StoreError> {
            self.0.lock().expect("layouts").push(layout.clone());
            Ok(())
        }
    }

    fn layout(name: &str) -> SavedLayout {
        SavedLayout {
            workspaces: vec![SavedWorkspace {
                name: name.into(),
                renamed: false,
                repo: None,
                tabs: Vec::new(),
                active_tab: 0,
                scratch: None,
            }],
        }
    }

    #[test]
    fn layouts_coalesce_beside_recently_closed() {
        let (store, seen, started, gate) = store();
        let layouts = Layouts::default();
        let mut w =
            PersistWriter::spawn(Box::new(store), Box::new(layouts.clone()), LONG).expect("spawn");
        w.save(rec(1));
        started.recv().expect("first save started");
        w.save_layout(layout("a"));
        w.save(rec(2));
        w.save_layout(layout("b"));
        gate.send(()).expect("release");
        w.finish();
        assert_eq!(*seen.lock().expect("seen"), vec![rec(1), rec(2)]);
        assert_eq!(*layouts.0.lock().expect("layouts"), vec![layout("b")]);
    }

    /// Refuses every layout save as a newer file refuses it.
    struct NewerLayouts;

    impl LayoutStore for NewerLayouts {
        fn load(&self) -> Result<SavedLayout, StoreError> {
            Ok(SavedLayout::default())
        }
        fn save(&self, _: &SavedLayout) -> Result<(), StoreError> {
            Err(StoreError::Newer {
                path: "layouts.json".into(),
                found: 9,
                supported: 1,
            })
        }
    }

    #[test]
    fn a_newer_layouts_file_is_warned_about_once() {
        let log = capture_logs(|| {
            let newer = NewerOnce::new();
            save_layout_logged(&NewerLayouts, &newer, &layout("a"));
            save_layout_logged(&NewerLayouts, &newer, &layout("b"));
        });
        assert_eq!(log.matches("WARN").count(), 1, "{log}");
        assert_eq!(log.matches("DEBUG").count(), 1, "{log}");
    }

    /// Longer than any test waits for: the store's wait never runs out in a
    /// test that does not mean it to.
    const LONG: Duration = Duration::from_secs(600);

    /// Runs `finish` twice on its own thread; `true` once both returned
    /// within [`LIVENESS`].
    fn finish_twice_returns(mut w: PersistWriter) -> bool {
        let (tx, rx) = bounded(1);
        thread::spawn(move || {
            w.finish();
            w.finish();
            let _ = tx.send(());
        });
        rx.recv_timeout(LIVENESS).is_ok()
    }

    #[test]
    fn the_recording_store_meets_the_store_contract() {
        use jetty_core::conformance::{Retention, session_store_conformance};
        session_store_conformance(
            || {
                let (store, _seen, _started, gate) = store();
                // The first save blocks until the gate sends; open it before the suite runs.
                gate.send(()).expect("pre-release");
                store
            },
            Retention::Discards,
        );
    }

    #[test]
    fn saves_coalesce_to_the_latest() {
        let (store, seen, started, gate) = store();
        let mut w = PersistWriter::spawn(Box::new(store), Box::new(Layouts::default()), LONG)
            .expect("spawn");
        w.save(rec(1));
        started.recv().expect("first save started");
        w.save(rec(2));
        w.save(rec(3));
        gate.send(()).expect("release");
        w.finish();
        assert_eq!(*seen.lock().expect("seen"), vec![rec(1), rec(3)]);
    }

    #[test]
    fn finish_writes_the_last_save() {
        let (store, seen, _started, gate) = store();
        gate.send(()).expect("pre-release");
        let mut w = PersistWriter::spawn(Box::new(store), Box::new(Layouts::default()), LONG)
            .expect("spawn");
        w.save(rec(1));
        w.finish();
        w.finish();
        assert_eq!(*seen.lock().expect("seen"), vec![rec(1)]);
    }

    #[test]
    fn finish_gives_up_on_a_store_that_never_returns() {
        let (store, seen, started, gate) = store();
        let w = PersistWriter::spawn(
            Box::new(store),
            Box::new(Layouts::default()),
            Duration::from_millis(50),
        )
        .expect("spawn");
        w.save(rec(1));
        started.recv().expect("first save started");
        // The gate is never opened while `finish` waits: the save never
        // returns.
        assert!(finish_twice_returns(w), "finish waited on the store");
        assert_eq!(*seen.lock().expect("seen"), vec![rec(1)]);
        drop(gate);
    }

    #[test]
    fn finish_waits_for_a_save_that_ends_within_the_wait() {
        let (store, seen, started, gate) = store();
        let w = PersistWriter::spawn(Box::new(store), Box::new(Layouts::default()), LONG)
            .expect("spawn");
        w.save(rec(1));
        started.recv().expect("first save started");
        w.save(rec(2));
        // Opened while `finish` may already be waiting: the save in flight
        // and the queued one are both written before it returns.
        let release = thread::spawn(move || gate.send(()).expect("release"));
        assert!(finish_twice_returns(w), "finish returned");
        release.join().expect("release thread");
        assert_eq!(*seen.lock().expect("seen"), vec![rec(1), rec(2)]);
    }

    /// Refuses every save as a newer file refuses it.
    struct NewerStore;

    impl SessionStore for NewerStore {
        fn load(&self) -> Result<Vec<SessionRecord>, StoreError> {
            Ok(Vec::new())
        }
        fn save(&self, _: &[SessionRecord]) -> Result<(), StoreError> {
            Err(StoreError::Newer {
                path: "recent.json".into(),
                found: 9,
                supported: 1,
            })
        }
    }

    #[test]
    fn a_newer_store_file_is_warned_about_once() {
        let log = capture_logs(|| {
            let newer = NewerOnce::new();
            save_logged(&NewerStore, &newer, &rec(1));
            save_logged(&NewerStore, &newer, &rec(2));
        });
        assert_eq!(log.matches("WARN").count(), 1, "{log}");
        assert_eq!(log.matches("DEBUG").count(), 1, "{log}");
    }

    /// Everything `f` logs on this thread, one line per event.
    fn capture_logs(f: impl FnOnce()) -> String {
        #[derive(Clone, Default)]
        struct Buf(Arc<Mutex<Vec<u8>>>);
        impl std::io::Write for Buf {
            fn write(&mut self, b: &[u8]) -> io::Result<usize> {
                self.0.lock().expect("buf").extend_from_slice(b);
                Ok(b.len())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let buf = Buf::default();
        let sink = buf.clone();
        let subscriber = tracing_subscriber::fmt()
            .with_max_level(tracing::Level::DEBUG)
            .with_ansi(false)
            .with_writer(move || sink.clone())
            .finish();
        tracing::subscriber::with_default(subscriber, f);
        let bytes = buf.0.lock().expect("buf").clone();
        String::from_utf8(bytes).expect("utf8")
    }
}
