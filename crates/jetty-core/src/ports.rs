//! Ports implemented by adapter crates.

use crate::client_state::ClientState;
use crate::session::SessionRecord;

/// Errors from a [`SessionStore`].
#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    /// The underlying storage failed.
    #[error("{0}")]
    Io(String),
    /// Stored data could not be understood.
    #[error("corrupt store: {0}")]
    Corrupt(String),
}

/// Persistence of Recently closed session records.
pub trait SessionStore {
    /// Loads the records, newest first.
    ///
    /// # Errors
    /// Returns [`StoreError`] if the store cannot be read or is corrupt.
    fn load(&self) -> Result<Vec<SessionRecord>, StoreError>;

    /// Replaces the stored records with `items` (newest first).
    ///
    /// # Errors
    /// Returns [`StoreError`] if the store cannot be written.
    fn save(&self, items: &[SessionRecord]) -> Result<(), StoreError>;
}

/// Persistence of [`ClientState`]. Called off the UI thread; a missing store loads as the default.
pub trait ClientStateStore {
    /// Loads the state, or the default when nothing is stored.
    ///
    /// # Errors
    /// Returns [`StoreError`] if the store cannot be read or is corrupt.
    fn load(&self) -> Result<ClientState, StoreError>;

    /// Replaces the stored state.
    ///
    /// # Errors
    /// Returns [`StoreError`] if the store cannot be written.
    fn save(&self, state: &ClientState) -> Result<(), StoreError>;
}
