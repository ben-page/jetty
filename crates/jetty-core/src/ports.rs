//! Ports implemented by adapter crates.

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
