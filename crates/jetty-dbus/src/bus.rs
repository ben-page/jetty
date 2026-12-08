//! Calls to the bus itself (`org.freedesktop.DBus`): owning names, asking who owns one, and watching owners change.

use crossbeam_channel::{Receiver, TrySendError, bounded};

use crate::conn::{BUS_CALL_TIMEOUT, Delivery, bus_method};
use crate::rule::owner_rule;
use crate::{Connection, DbusError, Message, SIGNAL_QUEUE, Value};

/// `RequestName` flag: fail rather than wait in the queue when another connection owns the name.
const DO_NOT_QUEUE: u32 = 0x4;

/// A change of a name's owner: `(old owner, new owner)`, each a unique name or `None` for no owner.
pub type OwnerChange = (Option<String>, Option<String>);

/// The bus's answer to [`request_name`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum RequestNameReply {
    /// This connection now owns the name.
    PrimaryOwner,
    /// Queued behind the owner (not returned here: names are requested without queueing).
    InQueue,
    /// Another connection owns the name.
    Exists,
    /// This connection already owned the name.
    AlreadyOwner,
}

fn call(c: &Connection, member: &str, body: Vec<Value>) -> Result<Message, DbusError> {
    c.call(bus_method(member, body), BUS_CALL_TIMEOUT)
}

fn first_u32(reply: &Message) -> Result<u32, DbusError> {
    match reply.body.first() {
        Some(Value::U32(v)) => Ok(*v),
        _ => Err(DbusError::Malformed("a bus reply without its u32")),
    }
}

/// Asks the bus for the well-known `name`, without queueing (`DO_NOT_QUEUE`): either this connection owns it now
/// or the reply says who does.
///
/// # Errors
/// What [`Connection::call`] returns (an invalid name is the bus's `InvalidArgs` error);
/// [`DbusError::Malformed`] for a reply code the specification does not define.
pub fn request_name(c: &Connection, name: &str) -> Result<RequestNameReply, DbusError> {
    let reply = call(
        c,
        "RequestName",
        vec![Value::Str(name.to_owned()), Value::U32(DO_NOT_QUEUE)],
    )?;
    Ok(match first_u32(&reply)? {
        1 => RequestNameReply::PrimaryOwner,
        2 => RequestNameReply::InQueue,
        3 => RequestNameReply::Exists,
        4 => RequestNameReply::AlreadyOwner,
        _ => return Err(DbusError::Malformed("an unknown RequestName reply")),
    })
}

/// Gives up the well-known `name`. A name this connection did not own is not an error.
///
/// # Errors
/// What [`Connection::call`] returns.
pub fn release_name(c: &Connection, name: &str) -> Result<(), DbusError> {
    let reply = call(c, "ReleaseName", vec![Value::Str(name.to_owned())])?;
    if first_u32(&reply)? != 1 {
        tracing::debug!(name, "released a bus name this connection did not own");
    }
    Ok(())
}

/// Whether any connection owns `name`.
///
/// # Errors
/// What [`Connection::call`] returns; [`DbusError::Malformed`] for a reply that is not a boolean.
pub fn name_has_owner(c: &Connection, name: &str) -> Result<bool, DbusError> {
    let reply = call(c, "NameHasOwner", vec![Value::Str(name.to_owned())])?;
    match reply.body.first() {
        Some(Value::Bool(b)) => Ok(*b),
        _ => Err(DbusError::Malformed(
            "a NameHasOwner reply without its bool",
        )),
    }
}

/// The names the bus can start a service for on demand (`ListActivatableNames`): services that ship a D-Bus
/// `.service` file, such as most notification daemons, own their name only once something calls them.
///
/// # Errors
/// What [`Connection::call`] returns; [`DbusError::Malformed`] for a reply that is not a list of strings.
pub fn list_activatable_names(c: &Connection) -> Result<Vec<String>, DbusError> {
    let reply = call(c, "ListActivatableNames", Vec::new())?;
    match reply.body.first() {
        Some(Value::Array(_, items)) => items
            .iter()
            .map(|v| match v {
                Value::Str(s) => Ok(s.clone()),
                _ => Err(DbusError::Malformed(
                    "an activatable name that is not a string",
                )),
            })
            .collect(),
        _ => Err(DbusError::Malformed(
            "a ListActivatableNames reply without its list",
        )),
    }
}

/// Watches `name`'s owner: each `NameOwnerChanged` for it as `(old owner, new owner)`, `None` for no owner. The
/// channel holds [`SIGNAL_QUEUE`] changes and closes when the connection ends.
///
/// # Errors
/// What [`Connection::signals`] returns.
pub fn name_owner_changes(c: &Connection, name: &str) -> Result<Receiver<OwnerChange>, DbusError> {
    let rule = owner_rule(name);
    let (tx, rx) = bounded(SIGNAL_QUEUE);
    c.subscribe(
        rule,
        Box::new(move |m: &Message| {
            let owner = |s: &str| (!s.is_empty()).then(|| s.to_owned());
            let [Value::Str(_), Value::Str(old), Value::Str(new)] = m.body.as_slice() else {
                tracing::debug!("ignoring a NameOwnerChanged without (sss)");
                return Delivery::Delivered;
            };
            match tx.try_send((owner(old), owner(new))) {
                Ok(()) => Delivery::Delivered,
                Err(TrySendError::Full(_)) => Delivery::Full,
                Err(TrySendError::Disconnected(_)) => Delivery::Closed,
            }
        }),
    )?;
    Ok(rx)
}
