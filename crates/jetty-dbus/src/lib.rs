//! A minimal session-bus D-Bus client for Jetty's tray helper (`jetty-tray`) and for the windows' reads of the
//! desktop's settings: bus addresses, SASL EXTERNAL authentication, the D-Bus wire format, and a [`Connection`]
//! that makes calls, receives signals and exports objects.
//!
//! This crate is used by the tray helper, and by the UI only through `jetty-platform`'s feature `desktop-settings`
//! (which only `jetty-ui` enables), to read the desktop's settings from the settings portal ([`read_setting`]).
//! It is never a dependency of the server or `jetty-core` (ADR-0021, amended for #353). It depends on no other
//! Jetty crate and holds no product string: the caller supplies the uid to authenticate as and the application's
//! identity ([`AppIdentity`]). Each desktop service's bus name, object path and capability strings are written here
//! once; callers ask through this crate's functions.
//!
//! The wire layer (`address`, `auth`, `value`, `wire`, `message`) is pure. Decoding treats every byte as hostile: a
//! truncated frame, a huge length, deep nesting or a wrong-endian header is a [`DbusError`], never a panic, and no
//! allocation is sized from the input before that size is checked against the bytes actually present and the caps
//! ([`MAX_MESSAGE`], [`MAX_ARRAY`], [`MAX_VALUES`]).
//!
//! The connection layer (unix only) uses threads and channels, no async runtime (ADR-0011): per connection a
//! reader thread and a dispatch thread (see [`Connection`]). With the `testing` feature,
//! `testing::FakeBus` is an in-process bus for tests. Off unix only the wire layer and the object types
//! are built.
#![forbid(unsafe_code)]
#![cfg_attr(
    not(unix),
    expect(
        dead_code,
        reason = "off unix the connection layer, the only user of the wire layer's crate-private helpers, is not built"
    )
)]

mod address;
mod auth;
#[cfg(unix)]
mod bus;
#[cfg(unix)]
mod conn;
mod dbusmenu;
mod introspect;
mod message;
#[cfg(unix)]
mod notifications;
mod object;
#[cfg(unix)]
mod proxy;
mod rule;
#[cfg(unix)]
mod settings;
#[cfg(unix)]
mod sni;
#[cfg(all(unix, feature = "testing"))]
pub mod testing;
mod token;
mod value;
mod wire;

pub use address::{BusAddress, parse_addresses, session_addresses};
pub use auth::{SaslClient, SaslStep};
#[cfg(unix)]
pub use bus::{
    RequestNameReply, list_activatable_names, name_has_owner, name_owner_changes, release_name,
    request_name,
};
#[cfg(unix)]
pub use conn::{Connection, SIGNAL_QUEUE};
pub use dbusmenu::{MAX_MENU_ID, MenuItem};
pub use message::{MAX_ARRAY, MAX_MESSAGE, MAX_VALUES, Message, MessageType};
#[cfg(unix)]
pub use notifications::{
    Expiry, Notification, NotificationEvent, Notifications, Shown, notification_server_present,
};
pub use object::{ObjectHandler, PROPERTIES_INTERFACE, Properties, Reply, error_name};
pub use rule::MatchRule;
#[cfg(unix)]
pub use settings::read_setting;
#[cfg(unix)]
pub use sni::{MAX_PIXMAP_SIZE, StatusNotifier, TrayEvent, TrayModel, tray_host_present};
pub use value::{Signature, Value};
pub use wire::{decode_body, encode_body};

/// Who the application is, as the desktop sees it: its notifications and its tray item carry these strings.
///
/// Its fields are public so callers build it as a literal; it is not `#[non_exhaustive]` for that reason.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AppIdentity {
    /// The application's name: every notification's `app_name`.
    pub name: String,
    /// The icon every notification carries: an icon theme name.
    pub notification_icon: String,
    /// Every notification's `desktop-entry` hint: the installed `.desktop` file's name without its suffix.
    pub desktop_entry: String,
    /// The tray item's `Id`.
    pub item_id: String,
    /// The tray item's `Title`.
    pub item_title: String,
    /// The label of a notification's one action, the default (a click on it): a server that draws buttons shows
    /// it as one, and an `ActionInvoked` that reports this label, not the key `default`, is a click too.
    pub click_label: String,
}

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
    /// Decoding one message would build more than this many values (the decode budget, [`MAX_VALUES`]).
    #[error("a message holding more than {0} values")]
    TooManyValues(usize),
    /// Bytes that are not a valid D-Bus message or value.
    #[error("malformed message: {0}")]
    Malformed(&'static str),
    /// A message of a type this client does not know (5 and up). The spec says to ignore it: its frame length is
    /// valid ([`Message::needed`]), so a reader skips exactly that frame.
    #[error("a message of unknown type {0}")]
    UnknownMessageType(u8),
    /// A value to encode is invalid (a string holding NUL, a bad object path, an empty struct).
    #[error("invalid value: {0}")]
    InvalidValue(&'static str),
    /// A value to encode does not match the signature it is encoded against.
    #[error("value does not match signature `{0}`")]
    TypeMismatch(String),
    /// A socket error (connecting, reading, writing), or a thread that cannot be started.
    #[error("bus I/O: {0}")]
    Io(#[from] std::io::Error),
    /// The connection has ended: the bus closed it, it was closed, or its stream broke.
    #[error("the bus connection has ended")]
    Disconnected,
    /// No answer in time; names the call (`interface.member`) or the handshake.
    #[error("no reply in time to {0}")]
    Timeout(String),
    /// The peer answered with an error reply.
    #[error("{name}: {message}")]
    Remote {
        /// The error's name (`org.freedesktop.DBus.Error.UnknownMethod`).
        name: String,
        /// The error's message (its first string argument), empty when it has none.
        message: String,
    },
    /// A well-known bus name this client needs is owned by another connection.
    #[error("the bus name {0} is owned by another connection")]
    NameTaken(String),
    /// An object is already exported at this path.
    #[error("an object is already exported at {0}")]
    PathInUse(String),
    /// A message lacks a header field its type requires, or a header field is malformed.
    #[error("{kind:?} message: {reason}")]
    BadHeader {
        /// The message's type.
        kind: MessageType,
        /// What is wrong.
        reason: &'static str,
    },
}
