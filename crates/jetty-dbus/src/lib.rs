//! A minimal session-bus D-Bus client for Jetty's tray helper (`jetty-tray`): bus addresses, SASL EXTERNAL
//! authentication and the D-Bus wire format.
//!
//! This crate is used only by the tray helper. It is never a dependency of the server, `jetty-core` or the UI.
//!
//! Everything here is pure: no sockets, no threads. Decoding treats every byte as hostile: a truncated frame, a huge
//! length, deep nesting or a wrong-endian header is a [`DbusError`], never a panic, and no allocation is sized from
//! the input before that size is checked against the bytes actually present and the caps ([`MAX_MESSAGE`],
//! [`MAX_ARRAY`]).
#![forbid(unsafe_code)]

mod address;
mod auth;
mod message;
mod value;
mod wire;

pub use address::{BusAddress, parse_addresses, session_addresses};
pub use auth::{SaslClient, SaslStep};
pub use message::{MAX_ARRAY, MAX_MESSAGE, Message, MessageType};
pub use value::{Signature, Value};
pub use wire::{decode_body, encode_body};

/// Everything that can go wrong in this crate.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum DbusError {
    /// A bus address string is malformed.
    #[error("bus address `{address}`: {reason}")]
    BadAddress {
        /// The address as given.
        address: String,
        /// What is wrong with it.
        reason: &'static str,
    },
    /// A bus address string names no transport this client can use (only `unix:path` and `unix:abstract`).
    #[error("no usable bus address in `{0}`")]
    NoUsableAddress(String),
    /// Neither `DBUS_SESSION_BUS_ADDRESS` nor `XDG_RUNTIME_DIR` is set.
    #[error("no session bus: DBUS_SESSION_BUS_ADDRESS and XDG_RUNTIME_DIR are both unset")]
    NoSessionBus,
    /// The SASL handshake failed: the bus rejected us or replied with something unexpected.
    #[error("bus authentication failed: {0}")]
    Auth(&'static str),
    /// A type signature is malformed or exceeds the spec's limits.
    #[error("invalid signature `{signature}`: {reason}")]
    BadSignature {
        /// The signature as given.
        signature: String,
        /// What is wrong with it.
        reason: &'static str,
    },
    /// A type this client does not support (unix file descriptors, `h`).
    #[error("unsupported D-Bus type `{0}`")]
    UnsupportedType(char),
    /// The input ended before the value or message did.
    #[error("truncated input: {0}")]
    Truncated(&'static str),
    /// A length or count exceeds a cap.
    #[error("{what} of {len} exceeds the cap of {cap}")]
    TooLarge {
        /// Which length or count.
        what: &'static str,
        /// Its value.
        len: u64,
        /// The cap.
        cap: u64,
    },
    /// Containers (arrays, structs, dict entries, variants) are nested deeper than the spec allows.
    #[error("containers nested deeper than {0}")]
    TooDeep(usize),
    /// Bytes that are not a valid D-Bus message or value.
    #[error("malformed message: {0}")]
    Malformed(&'static str),
    /// A value to encode is invalid (a string holding NUL, a bad object path, an empty struct).
    #[error("invalid value: {0}")]
    InvalidValue(&'static str),
    /// A value to encode does not match the signature it is encoded against.
    #[error("value does not match signature `{0}`")]
    TypeMismatch(String),
    /// A message lacks a header field its type requires, or a header field is malformed.
    #[error("{kind:?} message: {reason}")]
    BadHeader {
        /// The message's type.
        kind: MessageType,
        /// What is wrong.
        reason: &'static str,
    },
}
