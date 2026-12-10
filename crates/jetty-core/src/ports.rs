//! Ports implemented by adapter crates.

use std::sync::Arc;

use crate::agent::AdapterId;
use crate::client_state::ClientState;
use crate::context::{ContextFact, ContextKey, TerminalContext};
use crate::ids::TerminalId;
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

/// A provider's "unknown": it could not tell, and can be asked again after `after`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ContextRetry {
    /// The time left until the provider would try again; the host asks no sooner.
    pub after: std::time::Duration,
}

/// Finds context facts about a folder (git today). Implemented by adapter crates.
pub trait ContextProvider: Send {
    /// Stable id of the provider, such as `"git"`.
    fn id(&self) -> &'static str;

    /// The context of the absolute folder `cwd`. There are three outcomes:
    ///
    /// - `Ok(Some(fact))`: the folder has this context.
    /// - `Ok(None)`: the provider looked and the folder has none (not a repository, gone, not absolute).
    /// - `Err(retry)`: the provider could not tell (its tool failed, timed out or is backing off). The host keeps
    ///   what it last sent and asks again after `retry.after`.
    ///
    /// Called only on the context host's thread. It never panics on any input. Its `git` child is bounded by a
    /// timeout, but a filesystem call on a path derived from `cwd` (a dead mount) is not: the host waits only a
    /// bounded time for a stuck call when it is dropped, then detaches the thread.
    ///
    /// # Errors
    /// Returns [`ContextRetry`] when the answer is unknown.
    fn resolve(&mut self, cwd: &str) -> Result<Option<ContextFact>, ContextRetry>;

    /// Absolute files whose modification time changing means `fact` may be stale.
    fn watch(&self, fact: &ContextFact) -> Vec<String>;
}

/// Receives resolved contexts.
///
/// Called on the context host's thread; it must not block.
pub trait ContextSink: Send + Sync {
    /// The context now known for `key`.
    fn context(&self, key: ContextKey, ctx: TerminalContext);
}

/// Resolves contexts off the caller's thread. Every method returns at once and answers arrive through the
/// [`ContextSink`].
pub trait ContextService: Send {
    /// Looks up the context of absolute folder `cwd` for `key`.
    fn locate(&self, key: ContextKey, cwd: String);

    /// Looks the terminal's folder up again, as its context may have changed.
    fn refresh(&self, terminal: TerminalId);

    /// Drops everything held for a closed terminal.
    fn forget(&self, terminal: TerminalId);
}

/// Starts a [`ContextService`] that answers through `sink`. The composition root builds one.
pub trait ContextSpawner: Send {
    /// Starts the service.
    fn start(self: Box<Self>, sink: Arc<dyn ContextSink>) -> Box<dyn ContextService>;
}

/// The user's stored answer about adding an agent's global integration.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConsentState {
    /// The user let Jetty add the integration.
    Added,
    /// The user asked never to be offered it.
    Never,
}

/// Persistence of agent integration consent. Called off the UI thread; a missing store loads empty.
pub trait ConsentStore {
    /// Loads the stored answers.
    ///
    /// # Errors
    /// Returns [`StoreError`] if the store cannot be read or is corrupt.
    fn load(&self) -> Result<Vec<(AdapterId, ConsentState)>, StoreError>;

    /// Replaces the stored answers with `items`.
    ///
    /// # Errors
    /// Returns [`StoreError`] if the store cannot be written.
    fn save(&self, items: &[(AdapterId, ConsentState)]) -> Result<(), StoreError>;
}
