//! Exported objects: the handler trait the dispatch thread calls, its reply, and a read-only
//! `org.freedesktop.DBus.Properties` implementation.

use std::collections::BTreeMap;

use crate::value::Type;
use crate::{Message, Signature, Value};

/// The standard error names this crate replies with.
pub mod error_name {
    /// The object has no such method.
    pub const UNKNOWN_METHOD: &str = "org.freedesktop.DBus.Error.UnknownMethod";
    /// No object is exported at the path.
    pub const UNKNOWN_OBJECT: &str = "org.freedesktop.DBus.Error.UnknownObject";
    /// The object has no such interface.
    pub const UNKNOWN_INTERFACE: &str = "org.freedesktop.DBus.Error.UnknownInterface";
    /// The interface has no such property.
    pub const UNKNOWN_PROPERTY: &str = "org.freedesktop.DBus.Error.UnknownProperty";
    /// The property cannot be set.
    pub const PROPERTY_READ_ONLY: &str = "org.freedesktop.DBus.Error.PropertyReadOnly";
    /// The arguments do not match the method's signature.
    pub const INVALID_ARGS: &str = "org.freedesktop.DBus.Error.InvalidArgs";
    /// The call failed for another reason (a handler panicked or returned a reply that cannot be encoded).
    pub const FAILED: &str = "org.freedesktop.DBus.Error.Failed";
    /// Too many calls are waiting for the dispatch thread.
    pub const LIMITS_EXCEEDED: &str = "org.freedesktop.DBus.Error.LimitsExceeded";
}

/// The interface [`Properties`] answers.
pub const PROPERTIES_INTERFACE: &str = "org.freedesktop.DBus.Properties";

/// What a handler answers to a method call.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum Reply {
    /// A method return with this body (an empty signature and body for none).
    Ok(Signature, Vec<Value>),
    /// An error reply: the error name (`org.example.Error.Nope`) and a human-readable message.
    Error(String, String),
    /// No reply now. Use it only for a call the handler answers later with
    /// [`Connection::send`](crate::Connection::send) (a [`Message::method_return`] of the call's serial, to its
    /// sender); otherwise the caller waits until its timeout.
    Ignore,
}

impl Reply {
    /// A method return with no body.
    pub fn empty() -> Self {
        Self::Ok(Signature::default(), Vec::new())
    }

    /// The standard `UnknownMethod` error for `msg`.
    pub fn unknown_method(msg: &Message) -> Self {
        Self::Error(
            error_name::UNKNOWN_METHOD.to_owned(),
            format!(
                "no method {}.{}",
                msg.interface.as_deref().unwrap_or("<no interface>"),
                msg.member.as_deref().unwrap_or("<no member>")
            ),
        )
    }

    /// The reply to a call whose arguments are not of signature `expected`.
    pub(crate) fn invalid_args(expected: &str) -> Self {
        Self::Error(
            error_name::INVALID_ARGS.to_owned(),
            format!("expected arguments `{expected}`"),
        )
    }
}

/// The methods of one exported object path ([`Connection::export`](crate::Connection::export)).
///
/// Contract: `call` runs on the connection's dispatch thread (`dbus-dispatch`), one call at a time across
/// every object of the connection, in the order the calls arrived. It must not block: a slow handler delays every
/// later call to this connection's objects (replies to the connection's own calls still arrive, on the reader
/// thread). The connection sends the [`Reply`], except when the call was flagged no-reply. A panic is caught and
/// answered with `org.freedesktop.DBus.Error.Failed`.
///
/// A closure `FnMut(&Message) -> Reply + Send` is a handler.
pub trait ObjectHandler: Send {
    /// Answers one method call to this object.
    fn call(&mut self, msg: &Message) -> Reply;
}

impl<F: FnMut(&Message) -> Reply + Send> ObjectHandler for F {
    fn call(&mut self, msg: &Message) -> Reply {
        self(msg)
    }
}

/// A read-only `org.freedesktop.DBus.Properties` implementation over a property table: `Get` and `GetAll`
/// answer from it, `Set` is refused (`PropertyReadOnly`).
///
/// An object with other methods keeps a `Properties` and passes calls to [`Properties::answer`] first. Changing
/// a value with [`Properties::set`] emits nothing: the owner emits whatever change signal its interface defines.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Properties {
    interfaces: BTreeMap<String, BTreeMap<String, Value>>,
}

impl Properties {
    /// An empty table.
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets `interface`'s property `name`. Returns whether the value changed.
    pub fn set(&mut self, interface: &str, name: &str, value: Value) -> bool {
        let table = self.interfaces.entry(interface.to_owned()).or_default();
        if table.get(name) == Some(&value) {
            return false;
        }
        table.insert(name.to_owned(), value);
        true
    }

    /// `interface`'s property `name`.
    pub fn get(&self, interface: &str, name: &str) -> Option<&Value> {
        self.interfaces.get(interface)?.get(name)
    }

    /// The reply to `msg` when it is a call of the properties interface, otherwise `None`.
    pub fn answer(&self, msg: &Message) -> Option<Reply> {
        if msg.interface.as_deref() != Some(PROPERTIES_INTERFACE) {
            return None;
        }
        let strings: Vec<&str> = msg
            .body
            .iter()
            .map_while(|v| match v {
                Value::Str(s) => Some(s.as_str()),
                _ => None,
            })
            .collect();
        Some(match (msg.member.as_deref(), msg.signature.as_str()) {
            (Some("Get"), "ss") => match strings.as_slice() {
                [interface, name] => self.answer_get(interface, name),
                _ => Reply::invalid_args("ss"),
            },
            (Some("Get"), _) => Reply::invalid_args("ss"),
            (Some("GetAll"), "s") => match strings.as_slice() {
                [interface] => self.answer_get_all(interface),
                _ => Reply::invalid_args("s"),
            },
            (Some("GetAll"), _) => Reply::invalid_args("s"),
            (Some("Set"), _) => Reply::Error(
                error_name::PROPERTY_READ_ONLY.to_owned(),
                "these properties are read-only".to_owned(),
            ),
            _ => Reply::unknown_method(msg),
        })
    }

    fn table(&self, interface: &str) -> Result<&BTreeMap<String, Value>, Reply> {
        self.interfaces.get(interface).ok_or_else(|| {
            Reply::Error(
                error_name::UNKNOWN_INTERFACE.to_owned(),
                format!("no interface {interface}"),
            )
        })
    }

    fn answer_get(&self, interface: &str, name: &str) -> Reply {
        let table = match self.table(interface) {
            Ok(t) => t,
            Err(reply) => return reply,
        };
        match table.get(name) {
            Some(v) => Reply::Ok(variant_sig(), vec![Value::Variant(Box::new(v.clone()))]),
            None => Reply::Error(
                error_name::UNKNOWN_PROPERTY.to_owned(),
                format!("no property {interface}.{name}"),
            ),
        }
    }

    fn answer_get_all(&self, interface: &str) -> Reply {
        let table = match self.table(interface) {
            Ok(t) => t,
            Err(reply) => return reply,
        };
        let entries = table
            .iter()
            .map(|(k, v)| (Value::Str(k.clone()), Value::Variant(Box::new(v.clone()))))
            .collect();
        Reply::Ok(
            Signature::of(&Type::Dict(Box::new(Type::Str), Box::new(Type::Variant))),
            vec![Value::Dict(str_sig(), variant_sig(), entries)],
        )
    }
}

impl ObjectHandler for Properties {
    fn call(&mut self, msg: &Message) -> Reply {
        self.answer(msg)
            .unwrap_or_else(|| Reply::unknown_method(msg))
    }
}

fn str_sig() -> Signature {
    Signature::of(&Type::Str)
}

fn variant_sig() -> Signature {
    Signature::of(&Type::Variant)
}
