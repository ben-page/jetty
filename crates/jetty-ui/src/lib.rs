//! Client-side logic of the Jetty window, independent of how it is drawn: the
//! connection state machine, key and paste encoding, shortcut matching and
//! the selection model. The egui chrome and the app are built on top of this.
//!
//! Nothing here blocks the UI thread on the socket, and nothing here draws.
#![forbid(unsafe_code)]

pub mod conn;
pub mod input;
pub mod selection;
pub mod shortcuts;

pub use conn::{
    ConnState, Connection, SocketTransport, Transport, UiError, connect_or_start_server,
};
pub use input::{PasteError, key_to_bytes, paste_bytes};
pub use selection::{SelKind, Selection};
pub use shortcuts::match_action;
