//! Recently closed is written on its own thread: a slow disk (`fsync`, rename)
//! must never stall the router (standards §1.4).

use std::cell::Cell;
use std::io;
use std::thread;

use crossbeam_channel::{Sender, unbounded};
use jetty_core::{SessionRecord, SessionStore};

/// Writes Recently closed lists to a [`SessionStore`] on the `jetty-persist`
/// thread. Saves queue without blocking; a newer list replaces an older one
/// that has not been written yet.
pub(crate) struct PersistWriter {
    tx: Option<Sender<Vec<SessionRecord>>>,
    /// The loss of the thread was logged.
    lost_reported: Cell<bool>,
    thread: Option<thread::JoinHandle<()>>,
}

impl PersistWriter {
    /// Starts the writer thread, which owns `store`.
    ///
    /// # Errors
    /// The thread could not be started.
    pub(crate) fn spawn(store: Box<dyn SessionStore + Send>) -> io::Result<Self> {
        let (tx, rx) = unbounded::<Vec<SessionRecord>>();
        let thread = thread::Builder::new()
            .name("jetty-persist".into())
            .spawn(move || {
                // `recv` fails once the queue is closed and empty.
                while let Ok(mut items) = rx.recv() {
                    // Only the newest list matters.
                    while let Ok(newer) = rx.try_recv() {
                        items = newer;
                    }
                    if let Err(e) = store.save(&items) {
                        tracing::warn!(error = %e, "could not save Recently closed");
                    }
                }
            })?;
        Ok(Self {
            tx: Some(tx),
            lost_reported: Cell::new(false),
            thread: Some(thread),
        })
    }

    /// Queues `items` (newest first) to be written. Never blocks.
    pub(crate) fn save(&self, items: Vec<SessionRecord>) {
        if let Some(tx) = &self.tx {
            // The queue is only closed once the thread has ended: after
            // `finish`, or because a store `save` panicked.
            if tx.send(items).is_err() && !self.lost_reported.replace(true) {
                tracing::error!("the persist thread is gone; Recently closed is no longer saved");
            }
        }
    }

    /// Closes the queue and waits for the last save to be written.
    /// Idempotent.
    pub(crate) fn finish(&mut self) {
        self.tx = None;
        if let Some(t) = self.thread.take()
            && t.join().is_err()
        {
            tracing::error!("the persist thread panicked");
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
    use jetty_core::{SessionId, StoreError};

    use super::*;

    type Seen = Arc<Mutex<Vec<Vec<SessionRecord>>>>;

    fn rec(n: u64) -> Vec<SessionRecord> {
        vec![SessionRecord {
            id: SessionId::from(n),
            cwd: None,
            title: format!("s{n}"),
            closed_at_unix: n,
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

    #[test]
    fn the_recording_store_meets_the_store_contract() {
        use jetty_core::ports::store_conformance::{Retention, session_store_conformance};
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
        let mut w = PersistWriter::spawn(Box::new(store)).expect("spawn");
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
        let mut w = PersistWriter::spawn(Box::new(store)).expect("spawn");
        w.save(rec(1));
        w.finish();
        w.finish();
        assert_eq!(*seen.lock().expect("seen"), vec![rec(1)]);
    }
}
