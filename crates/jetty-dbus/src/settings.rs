//! The desktop's settings: the client side of the XDG settings portal (`org.freedesktop.portal.Settings`).
//!
//! [`read_setting`] reads one setting by namespace and key with `ReadOne`; a portal too old to have it (before
//! version 2 of the interface) is asked with the deprecated `Read`, which wraps the value in one more variant.

use std::time::{Duration, Instant};

use crate::object::error_name;
use crate::proxy::Proxy;
use crate::{Connection, DbusError, Message, Value};

/// The portal's bus name.
const NAME: &str = "org.freedesktop.portal.Desktop";
/// The portal's object.
const PATH: &str = "/org/freedesktop/portal/desktop";
/// The settings interface.
const INTERFACE: &str = "org.freedesktop.portal.Settings";

/// Reads the setting `key` of `namespace` (`"org.gnome.desktop.interface"`, `"monospace-font-name"`) from the
/// settings portal, waiting at most `timeout` in all, and returns its value without the variant it travels in.
///
/// Asks `ReadOne` first; when the portal answers that it has no such method, asks the deprecated `Read` with the
/// time that remains, and removes the extra variant that `Read` adds.
///
/// Blocks the calling thread.
///
/// # Errors
/// What [`Connection::call`] returns (the portal's `org.freedesktop.portal.Error.NotFound` for an unknown setting,
/// `org.freedesktop.DBus.Error.ServiceUnknown` when no portal runs, [`DbusError::Timeout`]); [`DbusError::Malformed`]
/// for a reply whose first value is not a variant.
pub fn read_setting(
    c: &Connection,
    namespace: &str,
    key: &str,
    timeout: Duration,
) -> Result<Value, DbusError> {
    let deadline = Instant::now() + timeout;
    let args = || vec![Value::Str(namespace.to_owned()), Value::Str(key.to_owned())];
    match portal(timeout).call(c, "ReadOne", "ss", args()) {
        Ok(reply) => unwrap_variant(&reply, "a ReadOne reply without its variant"),
        Err(DbusError::Remote { name, .. }) if name == error_name::UNKNOWN_METHOD => {
            let left = deadline.saturating_duration_since(Instant::now());
            let reply = portal(left).call(c, "Read", "ss", args())?;
            match unwrap_variant(&reply, "a Read reply without its variant")? {
                // `Read` puts the value in a variant inside the reply's variant.
                Value::Variant(inner) => Ok(*inner),
                other => Ok(other),
            }
        }
        Err(e) => Err(e),
    }
}

/// Calls to the settings portal, each waiting at most `timeout`.
fn portal(timeout: Duration) -> Proxy {
    Proxy {
        destination: NAME,
        path: PATH,
        interface: INTERFACE,
        timeout,
    }
}

/// The value inside the reply's first value, a variant; `what` names the reply for the error.
fn unwrap_variant(reply: &Message, what: &'static str) -> Result<Value, DbusError> {
    match reply.body.first() {
        Some(Value::Variant(v)) => Ok((**v).clone()),
        _ => Err(DbusError::Malformed(what)),
    }
}

#[cfg(test)]
mod tests;
