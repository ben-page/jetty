//! An in-process message bus for tests (feature `testing`).
//!
//! [`FakeBus`] speaks the real protocol over socket pairs: SASL EXTERNAL, `Hello`, and then binary messages, so a
//! [`Connection`] from [`FakeBus::connect`] runs the production code path end to end. It routes between its
//! clients, answers the bus methods tests need, and logs every message it handles.
//!
//! Differences from a real bus, on purpose:
//! - Every broadcast signal goes to every client except its sender: match rules are recorded (`AddMatch` and
//!   `RemoveMatch` are logged and answered) but not applied, so a client's local filter is what tests exercise.
//! - `RequestName` never queues: a name owned by another client is `Exists`.
//!
//! As a real bus does, it answers a call whose recipient disconnects without replying with
//! `org.freedesktop.DBus.Error.NoReply`, so the caller does not wait for its timeout.
//! - The uid in SASL is not checked.
//!
//! Setup failures (no socket pair, no thread, a failed handshake) panic: they mean the test environment is broken.
#![allow(clippy::expect_used)]

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;

use crate::object::error_name;
use crate::rule::BUS_NAME;
use crate::{
    Connection, DbusError, Message, MessageType, Reply, RequestNameReply, Signature, Value,
    request_name,
};

/// The uid fake clients authenticate as; the fake bus does not check it.
const FAKE_UID: u32 = 1000;
/// The GUID the fake bus reports after authentication.
const GUID: &str = "0123456789abcdef0123456789abcdef";

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Debug)]
struct Client {
    writer: Arc<Mutex<UnixStream>>,
    /// A clone used to shut the client's socket down when the bus is dropped.
    control: UnixStream,
}

#[derive(Debug, Default)]
struct BusState {
    /// By unique name.
    clients: HashMap<String, Client>,
    /// Well-known name → owner's unique name.
    names: HashMap<String, String>,
    log: Vec<Message>,
    next_client: u32,
    /// Names `ListActivatableNames` reports after the bus's own.
    activatable: Vec<String>,
    /// Calls routed to a client and not yet answered: (caller's unique name, the call's serial) → the recipient's
    /// unique name.
    pending: HashMap<(String, u32), String>,
}

#[derive(Debug)]
struct BusInner {
    state: Mutex<BusState>,
    serial: AtomicU32,
}

/// An in-process bus. Dropping it closes every client's socket, as a bus going away would.
#[derive(Debug)]
pub struct FakeBus {
    inner: Arc<BusInner>,
}

impl Default for FakeBus {
    fn default() -> Self {
        Self::new()
    }
}

impl FakeBus {
    /// A bus with no clients.
    pub fn new() -> Self {
        Self {
            inner: Arc::new(BusInner {
                state: Mutex::new(BusState::default()),
                serial: AtomicU32::new(1),
            }),
        }
    }

    /// A new client connection, through [`Connection::over`] (SASL, `Hello`, the reader and dispatch threads).
    ///
    /// # Panics
    /// When the socket pair, the bus thread or the handshake fails.
    pub fn connect(&self) -> Connection {
        let (client, server) = UnixStream::pair().expect("a socket pair");
        let inner = Arc::clone(&self.inner);
        thread::Builder::new()
            .name("dbus-fake".into())
            .spawn(move || serve(&inner, server))
            .expect("a fake bus thread");
        Connection::over(client, FAKE_UID).expect("the fake bus handshake")
    }

    /// A new client that owns the well-known `name`: tests answer calls to it with closures
    /// ([`FakePeer::handle`]) and emit signals from it.
    ///
    /// # Panics
    /// When connecting fails or another client owns `name`.
    pub fn peer(&self, name: &str) -> FakePeer {
        let conn = self.connect();
        let reply = request_name(&conn, name).expect("RequestName on the fake bus");
        assert_eq!(
            reply,
            RequestNameReply::PrimaryOwner,
            "the fake peer's name {name} is taken"
        );
        FakePeer {
            conn,
            name: name.to_owned(),
        }
    }

    /// Every message the bus has handled, in order: what clients sent (with `sender` filled in) and what the bus
    /// itself sent.
    pub fn log(&self) -> Vec<Message> {
        lock(&self.inner.state).log.clone()
    }

    /// Sets the names `ListActivatableNames` reports after `org.freedesktop.DBus` (which a real bus always lists).
    /// The fake never starts anything: an activatable name stays unowned until a client requests it.
    pub fn set_activatable(&self, names: &[&str]) {
        lock(&self.inner.state).activatable = names.iter().map(|&n| n.to_owned()).collect();
    }

    /// Writes `bytes` as they are to the client `to` (a unique or owned well-known name), for tests of how a
    /// connection treats frames a real bus would not send.
    ///
    /// # Panics
    /// When `to` is unknown or the write fails.
    pub fn send_raw(&self, to: &str, bytes: &[u8]) {
        let writer = self.inner.writer_for(to).expect("a known client");
        lock(&writer).write_all(bytes).expect("a raw write");
    }
}

impl Drop for FakeBus {
    fn drop(&mut self) {
        let state = lock(&self.inner.state);
        for client in state.clients.values() {
            // Already closed by the client: nothing to do.
            let _ = client.control.shutdown(Shutdown::Both);
        }
    }
}

/// A [`FakeBus`] client owning a well-known name.
#[derive(Debug)]
pub struct FakePeer {
    conn: Connection,
    name: String,
}

impl FakePeer {
    /// The peer's connection (to send replies, make calls, or [`Connection::close`] it).
    pub fn connection(&self) -> &Connection {
        &self.conn
    }

    /// The well-known name the peer owns.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Answers calls to `path` with `handler` (on the peer's dispatch thread).
    ///
    /// # Panics
    /// When `path` is invalid or already handled.
    pub fn handle(&self, path: &str, handler: impl FnMut(&Message) -> Reply + Send + 'static) {
        self.conn
            .export(path, Box::new(handler))
            .expect("a free, valid object path");
    }

    /// Emits a signal from the peer.
    ///
    /// # Errors
    /// What [`Connection::emit`] returns.
    pub fn emit(
        &self,
        path: &str,
        interface: &str,
        member: &str,
        sig: &str,
        body: Vec<Value>,
    ) -> Result<(), DbusError> {
        self.conn.emit(path, interface, member, sig, body)
    }
}

impl BusInner {
    fn writer_for(&self, name: &str) -> Option<Arc<Mutex<UnixStream>>> {
        let state = lock(&self.state);
        let unique = if name.starts_with(':') {
            name
        } else {
            state.names.get(name)?.as_str()
        };
        state.clients.get(unique).map(|c| Arc::clone(&c.writer))
    }

    /// Logs `msg` and writes it to `to`, or to every client but its sender when `to` is `None`. Returns whether
    /// a recipient was found. A call that wants a reply is recorded as pending until its reply is routed.
    fn route(&self, msg: &Message, to: Option<&str>) -> bool {
        let writers: Vec<_> = {
            let mut state = lock(&self.state);
            state.log.push(msg.clone());
            match to {
                Some(name) => {
                    let unique = if name.starts_with(':') {
                        Some(name.to_owned())
                    } else {
                        state.names.get(name).cloned()
                    };
                    let writer = unique
                        .as_deref()
                        .and_then(|u| state.clients.get(u))
                        .map(|c| Arc::clone(&c.writer));
                    if let (Some(u), Some(_)) = (&unique, &writer) {
                        note_pending(&mut state.pending, msg, u);
                    }
                    writer.into_iter().collect()
                }
                None => state
                    .clients
                    .iter()
                    .filter(|(name, _)| msg.sender.as_deref() != Some(name.as_str()))
                    .map(|(_, c)| Arc::clone(&c.writer))
                    .collect(),
            }
        };
        let found = !writers.is_empty();
        let Ok(bytes) = msg.encode() else {
            return found;
        };
        for writer in writers {
            // A client that went away is the reader's to notice.
            let _ = lock(&writer).write_all(&bytes);
        }
        found
    }

    /// Sends a message from the bus itself.
    fn send_from_bus(&self, mut msg: Message, to: Option<&str>) {
        msg.sender = Some(BUS_NAME.to_owned());
        msg.serial = self.serial.fetch_add(1, Ordering::Relaxed);
        if let Some(to) = to {
            msg.destination = Some(to.to_owned());
        }
        self.route(&msg, to);
    }

    fn reply(&self, call: &Message, to: &str, body: Vec<Value>, sig: &str) {
        if call.no_reply {
            return;
        }
        let mut msg = Message::method_return(call.serial);
        msg.signature = Signature::parse(sig).expect("a fixed signature");
        msg.body = body;
        self.send_from_bus(msg, Some(to));
    }

    fn error(&self, call: &Message, to: &str, name: &str, text: &str) {
        if call.no_reply {
            return;
        }
        let mut msg = Message::error(call.serial, name);
        msg.signature = Signature::parse("s").expect("a fixed signature");
        msg.body = vec![Value::Str(text.to_owned())];
        self.send_from_bus(msg, Some(to));
    }

    fn owner_changed(&self, name: &str, old: &str, new: &str) {
        let mut msg = Message::signal("/org/freedesktop/DBus", BUS_NAME, "NameOwnerChanged");
        msg.signature = Signature::parse("sss").expect("a fixed signature");
        msg.body = [name, old, new]
            .into_iter()
            .map(|s| Value::Str(s.to_owned()))
            .collect();
        self.send_from_bus(msg, None);
    }

    fn name_signal(&self, member: &str, name: &str, to: &str) {
        let mut msg = Message::signal("/org/freedesktop/DBus", BUS_NAME, member);
        msg.signature = Signature::parse("s").expect("a fixed signature");
        msg.body = vec![Value::Str(name.to_owned())];
        self.send_from_bus(msg, Some(to));
    }

    fn register(&self, writer: Arc<Mutex<UnixStream>>, control: UnixStream) -> String {
        let mut state = lock(&self.state);
        state.next_client += 1;
        let name = format!(":1.{}", state.next_client);
        state
            .clients
            .insert(name.clone(), Client { writer, control });
        name
    }

    fn disconnect(&self, name: &str) {
        let (owned, unanswered): (Vec<String>, Vec<(String, u32)>) = {
            let mut state = lock(&self.state);
            state.clients.remove(name);
            let owned = state
                .names
                .iter()
                .filter(|(_, owner)| owner.as_str() == name)
                .map(|(n, _)| n.clone())
                .collect();
            state.names.retain(|_, owner| owner != name);
            let unanswered = state
                .pending
                .iter()
                .filter(|((caller, _), callee)| callee.as_str() == name && caller != name)
                .map(|(key, _)| key.clone())
                .collect();
            state
                .pending
                .retain(|(caller, _), callee| callee != name && caller != name);
            (owned, unanswered)
        };
        for n in owned {
            self.owner_changed(&n, name, "");
        }
        self.owner_changed(name, name, "");
        // dbus-daemon's answer to a call whose recipient left without replying.
        for (caller, serial) in unanswered {
            let mut msg = Message::error(serial, "org.freedesktop.DBus.Error.NoReply");
            msg.signature = Signature::parse("s").expect("a fixed signature");
            msg.body = vec![Value::Str(
                "Message recipient disconnected from message bus without replying".to_owned(),
            )];
            self.send_from_bus(msg, Some(&caller));
        }
    }

    /// A message from client `sender`: to the bus, to one client, or broadcast.
    fn handle(&self, sender: &str, mut msg: Message) {
        msg.sender = Some(sender.to_owned());
        match msg.destination.clone() {
            Some(dest) if dest == BUS_NAME => {
                lock(&self.state).log.push(msg.clone());
                self.bus_method(sender, &msg);
            }
            Some(dest) => {
                if !self.route(&msg, Some(&dest)) && msg.kind == MessageType::MethodCall {
                    self.error(
                        &msg,
                        sender,
                        "org.freedesktop.DBus.Error.ServiceUnknown",
                        "no such name",
                    );
                }
            }
            None if msg.kind == MessageType::Signal => {
                self.route(&msg, None);
            }
            None => {
                lock(&self.state).log.push(msg);
            }
        }
    }

    fn bus_method(&self, sender: &str, msg: &Message) {
        let arg = match msg.body.first() {
            Some(Value::Str(s)) => s.clone(),
            _ => String::new(),
        };
        match msg.member.as_deref() {
            Some("RequestName") => {
                let code = {
                    let mut state = lock(&self.state);
                    match state.names.get(&arg) {
                        Some(owner) if owner == sender => 4,
                        Some(_) => 3,
                        None => {
                            state.names.insert(arg.clone(), sender.to_owned());
                            1
                        }
                    }
                };
                if code == 1 {
                    self.owner_changed(&arg, "", sender);
                    self.name_signal("NameAcquired", &arg, sender);
                }
                self.reply(msg, sender, vec![Value::U32(code)], "u");
            }
            Some("ReleaseName") => {
                let code = {
                    let mut state = lock(&self.state);
                    match state.names.get(&arg) {
                        Some(owner) if owner == sender => {
                            state.names.remove(&arg);
                            1
                        }
                        Some(_) => 3,
                        None => 2,
                    }
                };
                if code == 1 {
                    self.owner_changed(&arg, sender, "");
                    self.name_signal("NameLost", &arg, sender);
                }
                self.reply(msg, sender, vec![Value::U32(code)], "u");
            }
            Some("NameHasOwner") => {
                let owned = {
                    let state = lock(&self.state);
                    state.clients.contains_key(&arg) || state.names.contains_key(&arg)
                };
                self.reply(msg, sender, vec![Value::Bool(owned)], "b");
            }
            Some("GetNameOwner") => {
                let owner = {
                    let state = lock(&self.state);
                    if state.clients.contains_key(&arg) {
                        Some(arg.clone())
                    } else {
                        state.names.get(&arg).cloned()
                    }
                };
                match owner {
                    Some(o) => self.reply(msg, sender, vec![Value::Str(o)], "s"),
                    None => self.error(
                        msg,
                        sender,
                        "org.freedesktop.DBus.Error.NameHasNoOwner",
                        "no owner",
                    ),
                }
            }
            Some("ListActivatableNames") => {
                let names = std::iter::once(BUS_NAME.to_owned())
                    .chain(lock(&self.state).activatable.iter().cloned())
                    .map(Value::Str)
                    .collect();
                self.reply(
                    msg,
                    sender,
                    vec![Value::Array(
                        Signature::parse("s").expect("a fixed signature"),
                        names,
                    )],
                    "as",
                );
            }
            Some("AddMatch" | "RemoveMatch") => self.reply(msg, sender, vec![], ""),
            Some("Hello") => self.error(msg, sender, error_name::FAILED, "already said Hello"),
            _ => self.error(
                msg,
                sender,
                error_name::UNKNOWN_METHOD,
                "not on the fake bus",
            ),
        }
    }
}

/// Records `msg` routed to the client `to` in `pending` if it is a call that wants a reply, and forgets the call a
/// reply answers.
fn note_pending(pending: &mut HashMap<(String, u32), String>, msg: &Message, to: &str) {
    match msg.kind {
        MessageType::MethodCall if !msg.no_reply => {
            if let Some(caller) = &msg.sender {
                pending.insert((caller.clone(), msg.serial), to.to_owned());
            }
        }
        MessageType::MethodReturn | MessageType::Error => {
            if let Some(serial) = msg.reply_serial {
                pending.remove(&(to.to_owned(), serial));
            }
        }
        _ => {}
    }
}

/// One client, on its own thread: SASL, `Hello`, then every message until the client goes away.
fn serve(inner: &BusInner, stream: UnixStream) {
    let (Ok(writer), Ok(control)) = (stream.try_clone(), stream.try_clone()) else {
        return;
    };
    let writer = Arc::new(Mutex::new(writer));
    let mut reader = BufReader::new(stream);
    if !accept_sasl(&mut reader, &writer) {
        return;
    }
    let Some(hello) = read_message(&mut reader) else {
        return;
    };
    if hello.member.as_deref() != Some("Hello") || hello.destination.as_deref() != Some(BUS_NAME) {
        return; // a real bus disconnects a client whose first message is not Hello
    }
    let name = inner.register(writer, control);
    let mut logged = hello.clone();
    logged.sender = Some(name.clone());
    lock(&inner.state).log.push(logged);
    // dbus-daemon's order: the owner change, the reply, then NameAcquired.
    inner.owner_changed(&name, "", &name);
    inner.reply(&hello, &name, vec![Value::Str(name.clone())], "s");
    inner.name_signal("NameAcquired", &name, &name);

    while let Some(msg) = read_message(&mut reader) {
        inner.handle(&name, msg);
    }
    inner.disconnect(&name);
}

/// The server side of SASL EXTERNAL: accepts any uid.
pub(crate) fn accept_sasl(reader: &mut BufReader<UnixStream>, writer: &Mutex<UnixStream>) -> bool {
    let mut line = Vec::new();
    for _ in 0..16 {
        line.clear();
        match reader.by_ref().take(1024).read_until(b'\n', &mut line) {
            Ok(0) | Err(_) => return false,
            Ok(_) => {}
        }
        let text = line.strip_prefix(b"\0").unwrap_or(&line);
        let answer = if text.starts_with(b"AUTH EXTERNAL ") {
            format!("OK {GUID}\r\n")
        } else if text == b"BEGIN\r\n" {
            return true;
        } else if text.starts_with(b"AUTH") {
            "REJECTED EXTERNAL\r\n".to_owned()
        } else {
            "ERROR\r\n".to_owned()
        };
        if lock(writer).write_all(answer.as_bytes()).is_err() {
            return false;
        }
    }
    false
}

/// The next message, or `None` when the client went away or sent something that does not decode (a real bus
/// disconnects such a client).
pub(crate) fn read_message(reader: &mut impl Read) -> Option<Message> {
    let mut prefix = [0u8; 16];
    reader.read_exact(&mut prefix).ok()?;
    let total = Message::needed(&prefix).ok()??;
    let mut bytes = vec![0u8; total];
    bytes.get_mut(..16)?.copy_from_slice(&prefix);
    reader.read_exact(bytes.get_mut(16..)?).ok()?;
    Message::decode(&bytes).ok().map(|(m, _)| m)
}
