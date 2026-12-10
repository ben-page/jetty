//! What the user-facing [`Connection`](super::Connection), the reader thread and the dispatch thread share: the
//! writer, the serial counter, the pending calls, the subscriptions and the exported objects.

use std::collections::HashMap;
use std::io::{ErrorKind, Write};
use std::mem;
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};

use crossbeam_channel::{Receiver, Sender};

use super::bus_method;
use crate::rule::{BUS_NAME, owner_rule};
use crate::{DbusError, MatchRule, Message, ObjectHandler, Value};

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

/// Where an [`OwnerWatch`] is in setting itself up on the bus.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum WatchPhase {
    /// Not set up: the next subscriber to take a reference sets it up.
    Idle,
    /// One subscriber is adding its rule and asking `GetNameOwner`; the others wait for it.
    InFlight,
    /// Set up: the owner is known (or known to be absent) and changes are tracked.
    Watching,
}

/// The tracked owner of a well-known name some subscription's rule names as its sender.
pub(super) struct OwnerWatch {
    /// The owner's unique name; `None` while unknown or unowned.
    pub(super) owner: Option<String>,
    /// Whether a `NameOwnerChanged` or the `GetNameOwner` reply has set `owner` (a later reply must not
    /// overwrite a change the reader already applied).
    pub(super) resolved: bool,
    /// How many subscriptions name it.
    pub(super) refs: usize,
    /// Whether it is set up on the bus.
    pub(super) phase: WatchPhase,
}

impl OwnerWatch {
    pub(super) fn new() -> Self {
        Self {
            owner: None,
            resolved: false,
            refs: 0,
            phase: WatchPhase::Idle,
        }
    }
}

#[derive(Default)]
pub(super) struct State {
    pub(super) closed: bool,
    pub(super) pending: HashMap<u32, Sender<Message>>,
    pub(super) subscriptions: Vec<Subscription>,
    /// Well-known name → its tracked owner.
    pub(super) owners: HashMap<String, OwnerWatch>,
}

impl State {
    /// Applies a `NameOwnerChanged` from the bus to a watched name. Only the bus can send as
    /// `org.freedesktop.DBus` (it sets every message's sender), so the signal is trusted.
    pub(super) fn track_owner(&mut self, msg: &Message) {
        let from_bus = msg.sender.as_deref() == Some(BUS_NAME)
            && msg.interface.as_deref() == Some(BUS_NAME)
            && msg.member.as_deref() == Some("NameOwnerChanged");
        if !from_bus {
            return;
        }
        let [Value::Str(name), Value::Str(_), Value::Str(new)] = msg.body.as_slice() else {
            return;
        };
        if let Some(watch) = self.owners.get_mut(name) {
            watch.owner = (!new.is_empty()).then(|| new.clone());
            watch.resolved = true;
        }
    }
}

/// The tracked owner of `rule`'s well-known sender in `owners`, if it has one.
pub(super) fn owner_in<'a>(
    owners: &'a HashMap<String, OwnerWatch>,
    rule: &MatchRule,
) -> Option<&'a str> {
    owners.get(rule.well_known_sender()?)?.owner.as_deref()
}

/// What the reader, the dispatch thread and the user-facing handle share.
pub(super) struct Shared {
    pub(super) writer: Mutex<UnixStream>,
    /// A clone used only to shut the socket down, so closing never waits for a blocked writer.
    pub(super) control: UnixStream,
    pub(super) serial: AtomicU32,
    pub(super) next_subscription: AtomicU64,
    pub(super) state: Mutex<State>,
    /// Signalled (with `state`) when an owner watch leaves [`WatchPhase::InFlight`] or the connection ends.
    pub(super) owner_settled: Condvar,
    pub(super) objects: Mutex<HashMap<String, Handler>>,
    /// Dropped by [`Shared::end`]: the connection's closed notification (receivers see it disconnect).
    pub(super) closed_tx: Mutex<Option<Sender<()>>>,
    /// The receiving end handed out by [`Connection::closed`](super::Connection::closed).
    pub(super) closed_rx: Receiver<()>,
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
        self.owner_settled.notify_all();
        drop(pending);
        drop(subscriptions);
        let objects = mem::take(&mut *lock(&self.objects));
        drop(objects);
        self.shutdown();
        // Last, so whoever wakes on it finds the connection already refusing calls.
        drop(lock(&self.closed_tx).take());
    }

    pub(super) fn remove_subscription(&self, id: u64) {
        let mut state = lock(&self.state);
        if let Some(at) = state.subscriptions.iter().position(|s| s.id == id) {
            state.subscriptions.remove(at);
        }
    }

    /// Drops one reference to `name`'s owner watch; the last one removes the watch and its rule on the bus
    /// (without waiting for the bus's answer).
    pub(super) fn release_owner_watch(&self, name: &str) {
        let last = {
            let mut state = lock(&self.state);
            match state.owners.get_mut(name) {
                Some(watch) if watch.refs > 1 => {
                    watch.refs -= 1;
                    false
                }
                Some(_) => {
                    state.owners.remove(name);
                    true
                }
                None => false,
            }
        };
        if last {
            self.remove_match(owner_rule(name).to_rule_string());
        }
    }

    /// Sends `RemoveMatch` for `rule` without waiting for the answer.
    pub(super) fn remove_match(&self, rule: String) {
        let mut remove = bus_method("RemoveMatch", vec![Value::Str(rule)]);
        remove.no_reply = true;
        if let Err(e) = self.send(remove) {
            tracing::debug!(error = %e, "cannot remove a match rule");
        }
    }
}

#[cfg(test)]
impl Shared {
    /// A `Shared` over one end of a socket pair, with serials starting at `serial`; the other end is returned.
    pub(super) fn for_test(serial: u32) -> (Self, UnixStream) {
        let (a, b) = UnixStream::pair().unwrap();
        let (closed_tx, closed_rx) = crossbeam_channel::bounded(0);
        let shared = Self {
            writer: Mutex::new(a.try_clone().unwrap()),
            control: a,
            serial: AtomicU32::new(serial),
            next_subscription: AtomicU64::new(0),
            state: Mutex::new(State::default()),
            owner_settled: Condvar::new(),
            objects: Mutex::new(HashMap::new()),
            closed_tx: Mutex::new(Some(closed_tx)),
            closed_rx,
        };
        (shared, b)
    }
}
