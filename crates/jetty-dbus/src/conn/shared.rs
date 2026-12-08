//! What the user-facing [`Connection`](super::Connection), the reader thread and the dispatch thread share: the
//! writer, the serial counter, the pending calls, the subscriptions and the exported objects.

use std::collections::HashMap;
use std::io::{ErrorKind, Write};
use std::mem;
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use crossbeam_channel::Sender;

use crate::{DbusError, MatchRule, Message, ObjectHandler};

/// What a subscription does with a matching signal.
pub(crate) enum Delivery {
    /// Queued, or deliberately ignored.
    Delivered,
    /// The consumer's queue is full: dropped.
    Full,
    /// The consumer is gone: remove the subscription.
    Closed,
}

/// A subscription's consumer. It runs on the reader thread and must never block.
pub(crate) type Sink = Box<dyn FnMut(&Message) -> Delivery + Send>;

pub(super) struct Subscription {
    pub(super) id: u64,
    pub(super) rule: MatchRule,
    pub(super) sink: Sink,
}

pub(super) type Handler = Arc<Mutex<Box<dyn ObjectHandler>>>;

#[derive(Default)]
pub(super) struct State {
    pub(super) closed: bool,
    pub(super) pending: HashMap<u32, Sender<Message>>,
    pub(super) subscriptions: Vec<Subscription>,
}

/// What the reader, the dispatch thread and the user-facing handle share.
pub(super) struct Shared {
    pub(super) writer: Mutex<UnixStream>,
    /// A clone used only to shut the socket down, so closing never waits for a blocked writer.
    pub(super) control: UnixStream,
    pub(super) serial: AtomicU32,
    pub(super) next_subscription: AtomicU64,
    pub(super) state: Mutex<State>,
    pub(super) objects: Mutex<HashMap<String, Handler>>,
}

/// Locks `m`, recovering the data if a holder panicked (every critical section here leaves it consistent).
pub(super) fn lock<T: ?Sized>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Shared {
    pub(super) fn next_serial(&self) -> u32 {
        loop {
            let s = self.serial.fetch_add(1, Ordering::Relaxed);
            if s != 0 {
                return s;
            }
        }
    }

    /// Writes `msg` (its serial already set). A failed write shuts the socket down: a partial frame cannot be
    /// taken back.
    pub(super) fn write(&self, msg: &Message) -> Result<(), DbusError> {
        if lock(&self.state).closed {
            return Err(DbusError::Disconnected);
        }
        let bytes = msg.encode()?;
        let result = lock(&self.writer).write_all(&bytes);
        result.map_err(|e| {
            tracing::debug!(error = %e, "a write to the bus failed; closing the connection");
            self.shutdown();
            match e.kind() {
                // The socket was shut down (closed, or the bus went away) before the reader noticed.
                ErrorKind::BrokenPipe | ErrorKind::ConnectionReset | ErrorKind::NotConnected => {
                    DbusError::Disconnected
                }
                _ => DbusError::Io(e),
            }
        })
    }

    /// Assigns a serial and writes `msg`.
    pub(super) fn send(&self, mut msg: Message) -> Result<u32, DbusError> {
        msg.serial = self.next_serial();
        self.write(&msg)?;
        Ok(msg.serial)
    }

    pub(super) fn shutdown(&self) {
        // Already shut down or never connected: either way the socket is done.
        let _ = self.control.shutdown(Shutdown::Both);
    }

    /// Ends the connection: fails pending calls, closes signal channels, drops handlers. Called once, by the
    /// reader, when it stops.
    pub(super) fn end(&self, why: &DbusError) {
        tracing::debug!(reason = %why, "bus connection ended");
        let (pending, subscriptions) = {
            let mut state = lock(&self.state);
            state.closed = true;
            (
                mem::take(&mut state.pending),
                mem::take(&mut state.subscriptions),
            )
        };
        drop(pending);
        drop(subscriptions);
        let objects = mem::take(&mut *lock(&self.objects));
        drop(objects);
        self.shutdown();
    }

    pub(super) fn remove_subscription(&self, id: u64) -> Option<MatchRule> {
        let mut state = lock(&self.state);
        let at = state.subscriptions.iter().position(|s| s.id == id)?;
        Some(state.subscriptions.remove(at).rule)
    }
}
