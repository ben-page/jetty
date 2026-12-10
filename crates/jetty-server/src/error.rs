//! The crate's error type.

use std::io;

/// Errors that stop [`run`](crate::run).
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ServerError {
    /// A server thread could not be started.
    #[error("could not start the {what} thread")]
    Thread {
        /// Which thread.
        what: &'static str,
        /// The underlying error.
        #[source]
        source: io::Error,
    },
    /// The router thread panicked with no terminal to blame: everything was
    /// ended, and the model is lost.
    #[error("the router thread panicked")]
    RouterPanicked,
}
