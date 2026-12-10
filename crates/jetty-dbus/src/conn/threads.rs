//! The connection's two threads: the reader (`dbus-read`), which routes every frame without blocking on a
//! consumer, and the dispatcher (`dbus-dispatch`), which runs exported objects' handlers and sends their
//! replies.

use std::fs::File;
use std::io::{self, BufReader, Read};
use std::os::unix::net::UnixStream;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;

use crossbeam_channel::{Receiver, Sender, TrySendError};

use super::describe;
use super::shared::{Delivery, Shared, State, lock, owner_in};
use crate::message::frame_length;
use crate::object::error_name;
use crate::value::Type;
use crate::{DbusError, MAX_MESSAGE, Message, MessageType, Reply, Signature, Value};

pub(super) fn read_loop(
    shared: &Arc<Shared>,
    mut reader: BufReader<UnixStream>,
    calls: &Sender<Message>,
) {
    let mut guard = EndGuard { shared, why: None };
    let why = loop {
        match read_frame(&mut reader) {
            Ok(Frame::Message(bytes)) => match Message::decode(&bytes) {
                Ok((msg, _)) => route(shared, calls, msg),
                Err(DbusError::UnknownMessageType(kind)) => {
                    tracing::debug!(kind, "ignoring a message of unknown type");
                }
                Err(e) => tracing::warn!(error = %e, "skipping a message that does not decode"),
            },
            Ok(Frame::Skipped(len)) => {
                tracing::warn!(len, "skipped a message larger than this client accepts");
            }
            Err(e) => break e,
        }
    };
    guard.why = Some(why);
}

/// Ends the connection when the reader stops, however it stops: a panic while routing still fails the pending
/// calls and closes the signal channels.
struct EndGuard<'a> {
    shared: &'a Shared,
    /// Why the reader stopped; `None` when it is unwinding from a panic.
    why: Option<DbusError>,
}

impl Drop for EndGuard<'_> {
    fn drop(&mut self) {
        let why = self.why.take().unwrap_or_else(|| {
            tracing::error!("the bus reader thread panicked; ending the connection");
            DbusError::Disconnected
        });
        self.shared.end(&why);
    }
}

fn route(shared: &Shared, calls: &Sender<Message>, msg: Message) {
    match msg.kind {
        MessageType::MethodReturn | MessageType::Error => {
            let waiter = msg
                .reply_serial
                .and_then(|serial| lock(&shared.state).pending.remove(&serial));
            if let Some(tx) = waiter {
                // The caller may have just timed out; then the reply is dropped with the channel.
                let _ = tx.send(msg);
            } else {
                tracing::debug!(
                    reply_serial = msg.reply_serial,
                    "dropping a reply nobody waits for"
                );
            }
        }
        MessageType::Signal => deliver(shared, &msg),
        // `Disconnected` means the connection is ending: nothing to answer.
        MessageType::MethodCall => {
            if let Err(TrySendError::Full(msg)) = calls.try_send(msg) {
                tracing::warn!(call = %describe(&msg), "too many calls waiting; refusing one");
                answer(
                    shared,
                    &msg,
                    Reply::Error(
                        error_name::LIMITS_EXCEEDED.to_owned(),
                        "too many calls waiting".to_owned(),
                    ),
                );
            }
        }
    }
}

/// Applies an owner change, then offers a signal to every matching subscription; removes those whose consumer is
/// gone and takes their rules off the bus (without waiting for the bus's answer: the reader never blocks on a
/// reply).
fn deliver(shared: &Shared, msg: &Message) {
    let mut gone = Vec::new();
    {
        let mut state = lock(&shared.state);
        state.track_owner(msg);
        let State {
            subscriptions,
            owners,
            ..
        } = &mut *state;
        subscriptions.retain_mut(|sub| {
            if !sub.rule.matches(msg, owner_in(owners, &sub.rule)) {
                return true;
            }
            match (sub.sink)(msg) {
                Delivery::Delivered => true,
                Delivery::Full => {
                    tracing::warn!(
                        rule = %sub.rule.to_rule_string(),
                        "a signal subscriber is not keeping up; dropping a signal"
                    );
                    true
                }
                Delivery::Closed => {
                    gone.push(sub.rule.clone());
                    false
                }
            }
        });
    }
    for rule in gone {
        shared.remove_match(rule.to_rule_string());
        if let Some(name) = rule.well_known_sender() {
            shared.release_owner_watch(name);
        }
    }
}

pub(super) fn dispatch_loop(shared: &Shared, calls: &Receiver<Message>) {
    for msg in calls {
        let reply = run_handler(shared, &msg);
        answer(shared, &msg, reply);
    }
}

/// The handler's reply to `msg`, or `UnknownObject`, or `Failed` when the handler panics.
/// `org.freedesktop.DBus.Peer` is answered here, for every path, as the specification asks.
fn run_handler(shared: &Shared, msg: &Message) -> Reply {
    if msg.interface.as_deref() == Some(PEER_INTERFACE) {
        return peer(msg);
    }
    let path = msg.path.as_deref().unwrap_or_default();
    let handler = lock(&shared.objects).get(path).cloned();
    let Some(handler) = handler else {
        return Reply::Error(
            error_name::UNKNOWN_OBJECT.to_owned(),
            format!("no object at {path}"),
        );
    };
    let mut handler = lock(&handler);
    catch_unwind(AssertUnwindSafe(|| handler.call(msg))).unwrap_or_else(|_| {
        tracing::error!(call = %describe(msg), path, "an object handler panicked");
        Reply::Error(
            error_name::FAILED.to_owned(),
            "the handler failed".to_owned(),
        )
    })
}

/// The interface every object answers, whatever its path.
const PEER_INTERFACE: &str = "org.freedesktop.DBus.Peer";
/// Where the machine id is kept: systemd's file, then D-Bus's own.
const MACHINE_ID_FILES: [&str; 2] = ["/etc/machine-id", "/var/lib/dbus/machine-id"];

/// `org.freedesktop.DBus.Peer`: `Ping` and `GetMachineId`.
fn peer(msg: &Message) -> Reply {
    match msg.member.as_deref() {
        Some("Ping") => Reply::empty(),
        Some("GetMachineId") => match machine_id() {
            Some(id) => Reply::Ok(Signature::of(&Type::Str), vec![Value::Str(id)]),
            None => Reply::Error(
                error_name::FAILED.to_owned(),
                "no machine id on this system".to_owned(),
            ),
        },
        _ => Reply::unknown_method(msg),
    }
}

/// The machine id (32 hex digits) from the first file that holds one; at most 64 bytes of each file are read.
fn machine_id() -> Option<String> {
    MACHINE_ID_FILES.iter().find_map(|path| {
        let mut text = String::new();
        File::open(path)
            .and_then(|f| f.take(64).read_to_string(&mut text))
            .ok()?;
        let id = text.trim();
        (id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit())).then(|| id.to_owned())
    })
}

/// Sends `reply` to the call `msg`, unless the call was flagged no-reply or the reply is `Ignore`. A reply that
/// cannot be encoded becomes `Failed`.
fn answer(shared: &Shared, msg: &Message, reply: Reply) {
    if msg.no_reply {
        return;
    }
    let mut out = match reply {
        Reply::Ok(signature, body) => {
            let mut out = Message::method_return(msg.serial);
            out.signature = signature;
            out.body = body;
            out
        }
        Reply::Error(name, text) => error_reply(msg.serial, &name, &text),
        Reply::Ignore => return,
    };
    out.destination.clone_from(&msg.sender);
    match shared.send(out) {
        Ok(_) | Err(DbusError::Disconnected | DbusError::Io(_)) => {}
        Err(e) => {
            tracing::warn!(error = %e, call = %describe(msg), "a handler's reply cannot be sent");
            let mut failed = error_reply(msg.serial, error_name::FAILED, "invalid reply");
            failed.destination.clone_from(&msg.sender);
            let _ = shared.send(failed);
        }
    }
}

fn error_reply(serial: u32, name: &str, text: &str) -> Message {
    let mut out = Message::error(serial, name);
    out.signature = Signature::of(&Type::Str);
    out.body = vec![Value::Str(text.to_owned())];
    out
}

/// The specification's largest message (128 MiB). A frame over [`MAX_MESSAGE`] but within this is read and
/// discarded; a larger one is a broken stream.
const MAX_FRAME: u64 = 1 << 27;

/// One frame from the stream.
pub(super) enum Frame {
    /// A whole message's bytes, at most [`MAX_MESSAGE`].
    Message(Vec<u8>),
    /// A frame over [`MAX_MESSAGE`], read and discarded without being stored.
    Skipped(u64),
}

/// Reads one frame. An error means the stream cannot continue: EOF, a socket error, or a prefix that does not
/// start a frame (after which nothing can be trusted to).
pub(super) fn read_frame(reader: &mut impl Read) -> Result<Frame, DbusError> {
    let mut prefix = [0u8; 16];
    match reader.read_exact(&mut prefix) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Err(DbusError::Disconnected),
        Err(e) => return Err(e.into()),
    }
    let total = frame_length(&prefix)?;
    if total > MAX_FRAME {
        return Err(DbusError::TooLarge {
            what: "frame length",
            len: total,
            cap: MAX_FRAME,
        });
    }
    let Ok(total) = usize::try_from(total) else {
        return Err(DbusError::Malformed("a frame length past usize"));
    };
    let rest = total.saturating_sub(prefix.len());
    if total > MAX_MESSAGE {
        let wanted = rest as u64;
        let skipped = io::copy(&mut reader.by_ref().take(wanted), &mut io::sink())?;
        if skipped != wanted {
            return Err(DbusError::Disconnected);
        }
        return Ok(Frame::Skipped(total as u64));
    }
    // `total` is at most MAX_MESSAGE here: the only allocation sized from the peer is capped.
    let mut bytes = vec![0u8; total];
    bytes[..prefix.len()].copy_from_slice(&prefix);
    match reader.read_exact(&mut bytes[prefix.len()..]) {
        Ok(()) => Ok(Frame::Message(bytes)),
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => Err(DbusError::Disconnected),
        Err(e) => Err(e.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_panicking_reader_still_ends_the_connection() {
        let (shared, _peer) = Shared::for_test(1);
        let (tx, rx) = crossbeam_channel::bounded(1);
        lock(&shared.state).pending.insert(5, tx);
        let unwound = catch_unwind(AssertUnwindSafe(|| {
            let _guard = EndGuard {
                shared: &shared,
                why: None,
            };
            panic!("a routing bug");
        }));
        assert!(unwound.is_err());
        assert!(lock(&shared.state).closed, "the connection ended");
        assert!(
            rx.recv().is_err(),
            "the pending call failed instead of waiting for its timeout"
        );
    }

    #[test]
    fn frames_over_the_cap_are_discarded_and_garbage_is_an_error() {
        let mut m = Message::signal("/a", "org.example.I", "M");
        m.serial = 1;
        let small = m.encode().unwrap();
        // A frame claiming MAX_MESSAGE + 8 bytes of body, then the small one.
        let mut big = small.clone();
        let body = u32::try_from(MAX_MESSAGE + 8).unwrap();
        big[4..8].copy_from_slice(&body.to_le_bytes());
        big.resize(small.len() + MAX_MESSAGE + 8, 0);
        let mut stream = big.clone();
        stream.extend(&small);
        let mut reader = stream.as_slice();
        assert!(matches!(read_frame(&mut reader), Ok(Frame::Skipped(n)) if n == big.len() as u64));
        assert!(matches!(read_frame(&mut reader), Ok(Frame::Message(b)) if b == small));
        assert!(matches!(
            read_frame(&mut reader),
            Err(DbusError::Disconnected)
        ));

        // Over the specification's largest message: the stream is broken.
        let mut huge = small.clone();
        huge[4..8].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(matches!(
            read_frame(&mut huge.as_slice()),
            Err(DbusError::TooLarge { .. })
        ));
        let mut garbage = small.clone();
        garbage[0] = b'x';
        assert!(matches!(
            read_frame(&mut garbage.as_slice()),
            Err(DbusError::Malformed(_))
        ));
        // A frame cut short is the stream ending.
        assert!(matches!(
            read_frame(&mut &small[..20]),
            Err(DbusError::Disconnected)
        ));
    }
}
