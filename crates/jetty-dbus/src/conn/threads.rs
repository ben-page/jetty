//! The connection's two threads: the reader (`jetty-dbus-read`), which routes every frame without blocking on a
//! consumer, and the dispatcher (`jetty-dbus-dispatch`), which runs exported objects' handlers and sends their
//! replies.

use std::io::BufReader;
use std::os::unix::net::UnixStream;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;

use crossbeam_channel::{Receiver, Sender, TrySendError};

use super::handshake::{Frame, read_frame};
use super::shared::{Delivery, Shared, lock};
use super::{bus_method, describe};
use crate::object::error_name;
use crate::value::Type;
use crate::{DbusError, Message, MessageType, Reply, Signature, Value};

pub(super) fn read_loop(
    shared: &Arc<Shared>,
    mut reader: BufReader<UnixStream>,
    calls: &Sender<Message>,
) {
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
    shared.end(&why);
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

/// Offers a signal to every matching subscription; removes those whose consumer is gone and takes their rules
/// off the bus (without waiting for the bus's answer: the reader never blocks on a reply).
fn deliver(shared: &Shared, msg: &Message) {
    let mut gone = Vec::new();
    {
        let mut state = lock(&shared.state);
        state.subscriptions.retain_mut(|sub| {
            if !sub.rule.matches(msg) {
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
                    gone.push(sub.rule.to_rule_string());
                    false
                }
            }
        });
    }
    for rule in gone {
        let mut remove = bus_method("RemoveMatch", vec![Value::Str(rule)]);
        remove.no_reply = true;
        if let Err(e) = shared.send(remove) {
            tracing::debug!(error = %e, "cannot remove a match rule");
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
fn run_handler(shared: &Shared, msg: &Message) -> Reply {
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
