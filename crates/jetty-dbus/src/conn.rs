//! A connection to a message bus: the handshake, then a reader thread that routes what arrives and a dispatch
//! thread that runs exported objects' handlers.
//!
//! Threads and locks:
//! - `jetty-dbus-read` owns the read half. It reads one frame at a time (the 16-byte prefix, then the rest, never
//!   allocating past [`MAX_MESSAGE`](crate::MAX_MESSAGE)) and routes it: a reply to the waiting caller (by
//!   `reply_serial`), a signal to every subscription whose rule matches (bounded channels, dropped with a warning
//!   when full), a method call to the dispatch thread (a bounded queue; when full the call is refused with
//!   `LimitsExceeded`). It never waits for a consumer; the only writes it makes are that refusal and a
//!   `RemoveMatch` for a dropped receiver.
//! - `jetty-dbus-dispatch` runs handlers one call at a time and writes their replies, so a slow handler never
//!   delays the delivery of replies to the connection's own calls.
//! - Writes go through one mutex-held stream clone, with a write timeout; a failed write shuts the socket down.
//!   Serials come from an atomic counter that skips 0.
//! - One `state` mutex holds the pending calls, the subscriptions and the closed flag; it is never held across I/O.
//!   The `objects` mutex is held only to look up or insert a handler; each handler has its own mutex, held by the
//!   dispatch thread while it runs.
//!
//! The connection ends when the bus closes the socket, a frame cannot be resynchronised, a write fails, or the last
//! [`Connection`] clone is dropped (or [`Connection::close`] is called). Ending fails every pending call with
//! [`DbusError::Disconnected`], closes every signal channel and drops every exported handler.

mod handshake;
mod shared;
mod threads;

use std::collections::HashMap;
use std::io::BufReader;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use std::{fmt, thread};

use crossbeam_channel::{Receiver, TrySendError, bounded};

use self::handshake::{authenticate, connect, handshake_error, hello};
pub(crate) use self::shared::{Delivery, Sink};
use self::shared::{OwnerWatch, Shared, State, Subscription, lock};
use self::threads::{dispatch_loop, read_loop};
use crate::rule::{BUS_NAME, owner_rule};
use crate::{
    BusAddress, DbusError, MatchRule, Message, MessageType, ObjectHandler, Signature, Value,
    session_addresses,
};

/// How many signals a subscription's channel holds before further ones are dropped (with a warning).
pub const SIGNAL_QUEUE: usize = 256;
/// How many method calls may wait for the dispatch thread before further ones are refused.
const DISPATCH_QUEUE: usize = 256;
/// The longest the bus may take to answer each step of the handshake (SASL lines, the `Hello` reply).
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
/// The bus's error for `GetNameOwner` on a name nobody owns.
const NAME_HAS_NO_OWNER: &str = "org.freedesktop.DBus.Error.NameHasNoOwner";
/// The longest one write may block. A bus that stops reading for this long is treated as gone.
const WRITE_TIMEOUT: Duration = Duration::from_secs(10);
/// How long the connection's own bus calls (`AddMatch`, `RemoveMatch`) wait.
pub(crate) const BUS_CALL_TIMEOUT: Duration = Duration::from_secs(10);

/// The user-facing owner: when the last [`Connection`] clone drops, the socket is shut down and the threads end.
struct Handle {
    shared: Arc<Shared>,
    unique_name: String,
}

impl Drop for Handle {
    fn drop(&mut self) {
        self.shared.shutdown();
    }
}

/// A connection to a message bus. Cheap to clone; every clone is the same connection.
///
/// Two threads serve it: `jetty-dbus-read` routes replies to callers, signals to subscriptions and method calls
/// to `jetty-dbus-dispatch`, which runs exported objects' handlers ([`ObjectHandler`]) one at a time. Neither
/// waits for a consumer, so a caller blocked in [`Connection::call`] always gets its reply, even while a handler
/// is slow.
///
/// It closes when the last clone is dropped. A handler that holds a clone keeps it open: call
/// [`Connection::close`] to end it explicitly.
#[derive(Clone)]
pub struct Connection {
    handle: Arc<Handle>,
}

impl fmt::Debug for Connection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Connection")
            .field("unique_name", &self.handle.unique_name)
            .finish_non_exhaustive()
    }
}

impl Connection {
    /// Connects to the session bus (`DBUS_SESSION_BUS_ADDRESS`, else `$XDG_RUNTIME_DIR/bus`), authenticating as
    /// `uid` (the process's effective uid, which the bus checks against the socket's credentials).
    ///
    /// # Errors
    /// What [`session_addresses`] returns; what [`Connection::open`] returns.
    pub fn session(uid: u32) -> Result<Self, DbusError> {
        let env = std::env::var("DBUS_SESSION_BUS_ADDRESS").ok();
        let runtime_dir = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from);
        Self::open(
            &session_addresses(env.as_deref(), runtime_dir.as_deref())?,
            uid,
        )
    }

    /// Connects to the first of `addresses` that accepts a connection, then authenticates as `uid` and says
    /// `Hello` ([`Connection::over`]).
    ///
    /// # Errors
    /// [`DbusError::Io`] when no address accepts a connection (the last error); [`DbusError::NoUsableAddress`] for
    /// an empty list; what [`Connection::over`] returns.
    pub fn open(addresses: &[BusAddress], uid: u32) -> Result<Self, DbusError> {
        let mut last = None;
        for address in addresses {
            match connect(address) {
                Ok(stream) => return Self::over(stream, uid),
                Err(e) => {
                    tracing::debug!(?address, error = %e, "cannot connect to a bus address");
                    last = Some(e);
                }
            }
        }
        Err(last.map_or_else(|| DbusError::NoUsableAddress(String::new()), DbusError::Io))
    }

    /// Authenticates as `uid` (SASL EXTERNAL) over a connected `stream`, says `Hello`, and starts the reader and
    /// dispatch threads.
    ///
    /// # Errors
    /// [`DbusError::Auth`] when the bus refuses us; [`DbusError::Timeout`] when it is silent for 10 s during the
    /// handshake; [`DbusError::Disconnected`] when it closes the socket; [`DbusError::Remote`] when it answers
    /// `Hello` with an error; [`DbusError::Io`] for a socket error or a thread that cannot be started; a decode
    /// error for an unreadable `Hello` reply.
    pub fn over(stream: UnixStream, uid: u32) -> Result<Self, DbusError> {
        stream.set_read_timeout(Some(HANDSHAKE_TIMEOUT))?;
        stream.set_write_timeout(Some(WRITE_TIMEOUT))?;
        let mut writer = stream.try_clone()?;
        let mut reader = BufReader::new(stream.try_clone()?);
        authenticate(&mut reader, &mut writer, uid).map_err(handshake_error)?;
        let unique_name = hello(&mut reader, &mut writer).map_err(handshake_error)?;
        stream.set_read_timeout(None)?;

        let shared = Arc::new(Shared {
            writer: Mutex::new(writer),
            control: stream,
            serial: AtomicU32::new(2), // 1 was Hello
            next_subscription: AtomicU64::new(0),
            state: Mutex::new(State::default()),
            objects: Mutex::new(HashMap::new()),
        });
        let (calls_tx, calls_rx) = bounded(DISPATCH_QUEUE);
        {
            let shared = Arc::clone(&shared);
            thread::Builder::new()
                .name("jetty-dbus-dispatch".into())
                .spawn(move || dispatch_loop(&shared, &calls_rx))?;
        }
        {
            let for_reader = Arc::clone(&shared);
            let spawned = thread::Builder::new()
                .name("jetty-dbus-read".into())
                .spawn(move || read_loop(&for_reader, reader, &calls_tx));
            if let Err(e) = spawned {
                // The dispatch thread ends when its queue's sender (moved into the failed closure) is dropped.
                shared.shutdown();
                return Err(DbusError::Io(e));
            }
        }
        Ok(Self {
            handle: Arc::new(Handle {
                shared,
                unique_name,
            }),
        })
    }

    /// The unique name the bus gave this connection (`:1.42`).
    pub fn unique_name(&self) -> &str {
        &self.handle.unique_name
    }

    fn shared(&self) -> &Shared {
        &self.handle.shared
    }

    /// Sends a method call and waits up to `timeout` for its reply, matched by serial. The connection assigns the
    /// serial and clears the no-reply flag.
    ///
    /// Blocks the calling thread. Never call it from the reader thread (a signal sink); from a handler it stalls
    /// every later call to this connection's objects until the reply arrives.
    ///
    /// # Errors
    /// [`DbusError::Remote`] for an error reply; [`DbusError::Timeout`] when no reply comes in time (a later one is
    /// dropped); [`DbusError::Disconnected`] when the connection ends first or has ended; what encoding the
    /// message returns.
    pub fn call(&self, mut msg: Message, timeout: Duration) -> Result<Message, DbusError> {
        let shared = self.shared();
        msg.no_reply = false;
        msg.serial = shared.next_serial();
        let serial = msg.serial;
        let (tx, rx) = bounded(1);
        {
            let mut state = lock(&shared.state);
            if state.closed {
                return Err(DbusError::Disconnected);
            }
            state.pending.insert(serial, tx);
        }
        if let Err(e) = shared.write(&msg) {
            lock(&shared.state).pending.remove(&serial);
            return Err(e);
        }
        match rx.recv_timeout(timeout) {
            Ok(reply) => reply_result(reply),
            Err(crossbeam_channel::RecvTimeoutError::Timeout) => {
                lock(&shared.state).pending.remove(&serial);
                Err(DbusError::Timeout(describe(&msg)))
            }
            Err(crossbeam_channel::RecvTimeoutError::Disconnected) => Err(DbusError::Disconnected),
        }
    }

    /// Sends a message that expects no reply (a signal, a reply, a call flagged no-reply). Returns the serial
    /// the connection assigned.
    ///
    /// # Errors
    /// [`DbusError::Disconnected`] when the connection has ended; [`DbusError::Io`] when the write fails; what
    /// encoding the message returns.
    pub fn send(&self, msg: Message) -> Result<u32, DbusError> {
        self.shared().send(msg)
    }

    /// Subscribes to the signals `rule` matches: adds the rule on the bus and filters locally (see
    /// [`MatchRule`]). The channel holds [`SIGNAL_QUEUE`] signals; past that, signals are dropped with a warning.
    /// Dropping the receiver removes the rule from the bus when the next matching signal arrives. The channel
    /// closes when the connection ends.
    ///
    /// # Errors
    /// What [`Connection::call`] returns for `AddMatch`.
    pub fn signals(&self, rule: MatchRule) -> Result<Receiver<Message>, DbusError> {
        let (tx, rx) = bounded(SIGNAL_QUEUE);
        self.subscribe(
            rule,
            Box::new(move |m: &Message| match tx.try_send(m.clone()) {
                Ok(()) => Delivery::Delivered,
                Err(TrySendError::Full(_)) => Delivery::Full,
                Err(TrySendError::Disconnected(_)) => Delivery::Closed,
            }),
        )?;
        Ok(rx)
    }

    /// Registers `sink` for the signals `rule` matches, then adds the rule on the bus (in that order, so no signal
    /// the bus starts sending is missed). A well-known sender's owner is resolved and tracked first.
    pub(crate) fn subscribe(&self, rule: MatchRule, sink: Sink) -> Result<(), DbusError> {
        let shared = self.shared();
        let watched = rule.well_known_sender().map(str::to_owned);
        if let Some(name) = &watched {
            self.watch_owner(name)?;
        }
        let id = shared.next_subscription.fetch_add(1, Ordering::Relaxed);
        let rule_string = rule.to_rule_string();
        let registered = {
            let mut state = lock(&shared.state);
            if state.closed {
                false
            } else {
                state.subscriptions.push(Subscription { id, rule, sink });
                true
            }
        };
        let result = if registered {
            self.call(
                bus_method("AddMatch", vec![Value::Str(rule_string)]),
                BUS_CALL_TIMEOUT,
            )
            .map(|_| ())
        } else {
            Err(DbusError::Disconnected)
        };
        if result.is_err() {
            shared.remove_subscription(id);
            if let Some(name) = &watched {
                shared.release_owner_watch(name);
            }
        }
        result
    }

    /// Takes a reference to `name`'s owner watch. The first one adds the bus rule for its `NameOwnerChanged`
    /// signals, then asks `GetNameOwner` (in that order, so no change is missed). A change the reader applies
    /// before the reply arrives wins over the reply.
    fn watch_owner(&self, name: &str) -> Result<(), DbusError> {
        let shared = self.shared();
        let first = {
            let mut state = lock(&shared.state);
            if state.closed {
                return Err(DbusError::Disconnected);
            }
            let watch = state.owners.entry(name.to_owned()).or_insert(OwnerWatch {
                owner: None,
                resolved: false,
                refs: 0,
            });
            watch.refs += 1;
            watch.refs == 1
        };
        if !first {
            return Ok(());
        }
        let owner = self
            .call(
                bus_method(
                    "AddMatch",
                    vec![Value::Str(owner_rule(name).to_rule_string())],
                ),
                BUS_CALL_TIMEOUT,
            )
            .and_then(|_| {
                self.call(
                    bus_method("GetNameOwner", vec![Value::Str(name.to_owned())]),
                    BUS_CALL_TIMEOUT,
                )
            });
        let owner = match owner {
            Ok(reply) => match reply.body.first() {
                Some(Value::Str(owner)) => Some(owner.clone()),
                _ => None,
            },
            Err(DbusError::Remote { name: error, .. }) if error == NAME_HAS_NO_OWNER => None,
            Err(e) => {
                shared.release_owner_watch(name);
                return Err(e);
            }
        };
        if let Some(watch) = lock(&shared.state).owners.get_mut(name)
            && !watch.resolved
        {
            watch.owner = owner;
            watch.resolved = true;
        }
        Ok(())
    }

    /// Exports `handler` at object path `path`: method calls to that path go to it, on the dispatch thread. Calls
    /// to a path with no handler are answered `org.freedesktop.DBus.Error.UnknownObject`.
    ///
    /// # Errors
    /// [`DbusError::InvalidValue`] for an invalid object path; [`DbusError::PathInUse`] when a handler is already
    /// exported there; [`DbusError::Disconnected`] when the connection has ended.
    pub fn export(&self, path: &str, handler: Box<dyn ObjectHandler>) -> Result<(), DbusError> {
        if !crate::value::is_object_path(path) {
            return Err(DbusError::InvalidValue("an invalid object path"));
        }
        let shared = self.shared();
        // `objects` first, then `closed` while holding it: `end` sets `closed` before it takes the map (it never
        // holds both), so a handler inserted here is either refused or dropped by `end`, never stranded.
        let mut objects = lock(&shared.objects);
        if lock(&shared.state).closed {
            return Err(DbusError::Disconnected);
        }
        if objects.contains_key(path) {
            return Err(DbusError::PathInUse(path.to_owned()));
        }
        objects.insert(path.to_owned(), Arc::new(Mutex::new(handler)));
        Ok(())
    }

    /// Emits the signal `interface.member` from `path`, with body `body` of signature `sig`.
    ///
    /// # Errors
    /// [`DbusError::BadSignature`] for an invalid `sig`; what [`Connection::send`] returns.
    pub fn emit(
        &self,
        path: &str,
        interface: &str,
        member: &str,
        sig: &str,
        body: Vec<Value>,
    ) -> Result<(), DbusError> {
        let mut msg = Message::signal(path, interface, member);
        msg.signature = Signature::parse(sig)?;
        msg.body = body;
        self.send(msg).map(|_| ())
    }

    /// Ends the connection now, as dropping the last clone would.
    pub fn close(&self) {
        self.shared().shutdown();
    }
}

/// A method call to the bus itself.
pub(crate) fn bus_method(member: &str, body: Vec<Value>) -> Message {
    let mut msg = Message::method_call("/org/freedesktop/DBus", member);
    msg.interface = Some(BUS_NAME.to_owned());
    msg.destination = Some(BUS_NAME.to_owned());
    msg.signature = body_signature(&body);
    msg.body = body;
    msg
}

/// The signature of `body`, whose values each have a valid one (they are built by this crate).
fn body_signature(body: &[Value]) -> Signature {
    let text: String = body
        .iter()
        .filter_map(|v| v.signature().ok())
        .map(|s| s.as_str().to_owned())
        .collect();
    Signature::parse(&text).unwrap_or_default()
}

/// `interface.member` of a call, for errors and logs.
fn describe(msg: &Message) -> String {
    format!(
        "{}.{}",
        msg.interface.as_deref().unwrap_or("<no interface>"),
        msg.member.as_deref().unwrap_or("<no member>")
    )
}

/// A reply as the caller sees it: a method return, or [`DbusError::Remote`].
fn reply_result(reply: Message) -> Result<Message, DbusError> {
    if reply.kind != MessageType::Error {
        return Ok(reply);
    }
    let message = match reply.body.first() {
        Some(Value::Str(s)) => s.clone(),
        _ => String::new(),
    };
    Err(DbusError::Remote {
        name: reply.error_name.unwrap_or_default(),
        message,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serials_skip_zero() {
        let (shared, _peer) = Shared::for_test(u32::MAX);
        assert_eq!(shared.next_serial(), u32::MAX);
        assert_eq!(shared.next_serial(), 1);
    }

    #[cfg(feature = "testing")]
    #[test]
    fn a_timed_out_call_leaves_no_pending_entry() {
        let bus = crate::testing::FakeBus::new();
        let peer = bus.peer("org.example.Svc");
        peer.handle("/svc", |_: &Message| crate::Reply::Ignore);
        let c = bus.connect();
        let mut m = Message::method_call("/svc", "Hold");
        m.destination = Some("org.example.Svc".into());
        let err = c.call(m, Duration::from_millis(50)).unwrap_err();
        assert!(matches!(err, DbusError::Timeout(_)), "{err:?}");
        assert!(lock(&c.shared().state).pending.is_empty());
    }
}
