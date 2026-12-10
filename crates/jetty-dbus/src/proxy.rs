//! The one place a method call to a peer is put together and its common reply shapes are read: a [`Proxy`] names
//! the destination, object path, interface and timeout; the call itself adds the member, signature and body.

use std::time::Duration;

use crate::{Connection, DbusError, Message, Signature, Value};

/// The peer, object path and interface a family of calls goes to.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Proxy {
    /// The well-known or unique name the call is addressed to.
    pub destination: &'static str,
    /// The object path.
    pub path: &'static str,
    /// The interface whose member is called.
    pub interface: &'static str,
    /// How long [`Proxy::call`] waits for the reply.
    pub timeout: Duration,
}

impl Proxy {
    /// The call to `member` with `body` of signature `signature`, addressed to this proxy.
    pub fn message(&self, member: &str, signature: Signature, body: Vec<Value>) -> Message {
        let mut m = Message::method_call(self.path, member);
        m.destination = Some(self.destination.to_owned());
        m.interface = Some(self.interface.to_owned());
        m.signature = signature;
        m.body = body;
        m
    }

    /// Calls `member` with `body` of the fixed signature `sig`, and returns the reply.
    ///
    /// # Errors
    /// What [`Connection::call`] returns.
    pub fn call(
        &self,
        c: &Connection,
        member: &str,
        sig: &'static str,
        body: Vec<Value>,
    ) -> Result<Message, DbusError> {
        c.call(
            self.message(member, Signature::fixed(sig), body),
            self.timeout,
        )
    }
}

/// The strings of a reply whose first value is an `as`; `what` names the reply for the error.
///
/// # Errors
/// [`DbusError::Malformed`] when the reply holds no array, or an element is not a string.
pub(crate) fn strings_of(reply: &Message, what: &'static str) -> Result<Vec<String>, DbusError> {
    match reply.body.first() {
        Some(Value::Array(_, items)) => items
            .iter()
            .map(|v| match v {
                Value::Str(s) => Ok(s.clone()),
                _ => Err(DbusError::Malformed(what)),
            })
            .collect(),
        _ => Err(DbusError::Malformed(what)),
    }
}
