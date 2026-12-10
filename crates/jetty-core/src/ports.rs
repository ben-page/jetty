//! Ports implemented by adapter crates.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::agent::AdapterId;
use crate::client_state::ClientState;
use crate::context::{ContextFact, ContextKey, TerminalContext};
use crate::ids::TerminalId;
use crate::saved::SavedLayout;
use crate::session::SessionRecord;

#[cfg(any(test, feature = "conformance"))]
pub mod store_conformance;

/// The cause of a failed store operation, kept apart from the rest of the error so
/// [`std::error::Error::source`] reaches it. Core stays pure, so it names no `std::io`
/// or `PathBuf` type: the adapter boxes its own cause, and passes the path as text.
pub type StoreCause = Box<dyn std::error::Error + Send + Sync>;

/// Errors from the store ports ([`SessionStore`], [`ClientStateStore`], [`ConsentStore`], [`LayoutStore`]).
#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    /// The underlying storage failed. The one-line message is `<action> <path>: <cause>`.
    #[error("{action} {path}: {source}")]
    Io {
        /// What was being done, such as `"read"`, `"write"`, `"create"` or `"encode"`.
        action: &'static str,
        /// The file or folder involved, for display. A name that is not UTF-8 is shown lossily.
        path: String,
        /// The failure itself.
        #[source]
        source: StoreCause,
    },
    /// Stored data could not be understood.
    #[error("corrupt store: {0}")]
    Corrupt(String),
    /// The stored file was written by a newer version than this build supports. It is left
    /// untouched.
    #[error("{path} is store version {found}; this build supports up to version {supported}")]
    Newer {
        /// The file, for display. A name that is not UTF-8 is shown lossily.
        path: String,
        /// The version number the file carries. A number too large for `u64` is shown as `u64::MAX`.
        found: u64,
        /// The newest version this build reads and writes.
        supported: u32,
    },
}

/// Tells a caller whether a failed save is worth a `warn`: a store keeps refusing to save over a newer
/// file ([`StoreError::Newer`]) on every save, so only the first such refusal is. One per store instance.
#[derive(Debug, Default)]
pub struct NewerOnce(AtomicBool);

impl NewerOnce {
    /// A tracker that has seen no refusal.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// True when `e` deserves a `warn`: any error but [`StoreError::Newer`], and the first `Newer`.
    /// Later `Newer` refusals are false; log them at `debug`.
    pub fn is_first(&self, e: &StoreError) -> bool {
        !matches!(e, StoreError::Newer { .. }) || !self.0.swap(true, Ordering::Relaxed)
    }
}

/// Persistence of Recently closed session records.
///
/// Contract, for every implementation:
/// - **Thread.** The server calls `load` once, on the thread that starts it, and `save` on the
///   `jetty-persist` writer thread, which owns the store. The store is moved there, so it is [`Send`].
/// - **Blocking.** Either call may block on storage. Neither may be called where blocking is unwelcome.
/// - **`save`** replaces the whole content. A reader sees the old content or the new, never a mix.
/// - **`load`** returns what was stored, or nothing when nothing was. It may clean up: remove leftover
///   temp files of crashed saves, or move an unreadable file aside and report [`StoreError::Corrupt`]; the
///   next `load` is then empty.
/// - **A newer file** (written by a later version) is reported as [`StoreError::Newer`] by `load`, refused
///   by `save`, and never changed or moved aside.
pub trait SessionStore: Send {
    /// Loads the records, newest first.
    ///
    /// # Errors
    /// Returns [`StoreError`] if the store cannot be read, is corrupt, or is newer than this build.
    fn load(&self) -> Result<Vec<SessionRecord>, StoreError>;

    /// Replaces the stored records with `items` (newest first).
    ///
    /// # Errors
    /// Returns [`StoreError`] if the store cannot be written, or holds a newer file.
    fn save(&self, items: &[SessionRecord]) -> Result<(), StoreError>;
}

/// Persistence of the saved workspace layouts (ADR-0032). A missing store loads empty.
///
/// Contract, for every implementation:
/// - **Thread.** The server calls `load` once, on the thread that starts it, and `save` on the
///   `jetty-persist` writer thread, which owns the store. The store is moved there, so it is [`Send`].
/// - **Blocking.** Either call may block on storage. Neither may be called where blocking is unwelcome.
/// - **`save`** replaces the whole content. A reader sees the old content or the new, never a mix, and a failed
///   save leaves the old content whole.
/// - **`load`** returns what was stored, or an empty [`SavedLayout`] when nothing was. It may clean up: remove
///   leftover temp files of crashed saves, or move an unreadable file aside and report [`StoreError::Corrupt`];
///   the next `load` is then empty.
/// - **A newer file** is reported as [`StoreError::Newer`] by `load`, refused by `save`, and never changed or
///   moved aside.
pub trait LayoutStore: Send {
    /// Loads the saved layouts, or an empty [`SavedLayout`] when nothing is stored.
    ///
    /// # Errors
    /// Returns [`StoreError`] if the store cannot be read, is corrupt, or is newer than this build.
    fn load(&self) -> Result<SavedLayout, StoreError>;

    /// Replaces the stored layouts with `layout`.
    ///
    /// # Errors
    /// Returns [`StoreError`] if the store cannot be written, or holds a newer file.
    fn save(&self, layout: &SavedLayout) -> Result<(), StoreError>;
}

/// Persistence of [`ClientState`]. A missing store loads as the default.
///
/// Contract, for every implementation:
/// - **Thread.** Shared as `Arc<dyn ClientStateStore>`, so it is [`Send`] and [`Sync`]. The client loads once on
///   its main thread before the window opens; the UI saves on a short-lived thread it spawns for each save, so
///   saves can overlap.
/// - **Blocking.** Either call may block on storage.
/// - **`save`** replaces the whole content. A reader sees the old content or the new, never a mix, and
///   overlapping saves leave one whole file.
/// - **`load`** may clean up: remove leftover temp files of crashed saves, or move an unreadable file aside and
///   report [`StoreError::Corrupt`]; the next `load` is then the default.
/// - **A newer file** is reported as [`StoreError::Newer`] by `load`, refused by `save`, and never changed or
///   moved aside.
pub trait ClientStateStore: Send + Sync {
    /// Loads the state, or the default when nothing is stored.
    ///
    /// # Errors
    /// Returns [`StoreError`] if the store cannot be read, is corrupt, or is newer than this build.
    fn load(&self) -> Result<ClientState, StoreError>;

    /// Replaces the stored state.
    ///
    /// # Errors
    /// Returns [`StoreError`] if the store cannot be written, or holds a newer file.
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
/// Called on the context host's thread; it must not block. An answer can arrive for a terminal already
/// passed to [`ContextService::forget`]; the implementation must drop it.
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

    /// Drops everything held for a closed terminal: no later answer is computed for it.
    ///
    /// This is not a barrier. A resolve already running, or an answer already handed to the
    /// [`ContextSink`], may still be delivered after `forget` returns, so the sink's owner must drop an
    /// answer for a terminal it no longer knows.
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

/// Persistence of agent integration consent. A missing store loads empty.
///
/// Contract, for every implementation:
/// - **Thread.** The agent host owns the store, so it is [`Send`]. `load` runs when the host is built, and `save`
///   on the agent host's thread whenever an answer changes.
/// - **Blocking.** Either call may block on storage.
/// - **`save`** replaces the whole content. A reader sees the old content or the new, never a mix.
/// - **`load`** may clean up: remove leftover temp files of crashed saves, or move an unreadable file aside and
///   report [`StoreError::Corrupt`]; the next `load` is then empty.
/// - **A newer file** is reported as [`StoreError::Newer`] by `load`, refused by `save`, and never changed or
///   moved aside.
pub trait ConsentStore: Send {
    /// Loads the stored answers.
    ///
    /// # Errors
    /// Returns [`StoreError`] if the store cannot be read, is corrupt, or is newer than this build.
    fn load(&self) -> Result<Vec<(AdapterId, ConsentState)>, StoreError>;

    /// Replaces the stored answers with `items`.
    ///
    /// # Errors
    /// Returns [`StoreError`] if the store cannot be written, or holds a newer file.
    fn save(&self, items: &[(AdapterId, ConsentState)]) -> Result<(), StoreError>;
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The stores move to the threads that write them: a boxed store is `Send` because its trait is.
    fn newer() -> StoreError {
        StoreError::Newer {
            path: "f".into(),
            found: 9,
            supported: 1,
        }
    }

    #[test]
    fn only_the_first_newer_refusal_is_first() {
        let once = NewerOnce::new();
        assert!(once.is_first(&newer()));
        assert!(!once.is_first(&newer()));
        assert!(!once.is_first(&newer()));
    }

    #[test]
    fn other_errors_are_always_first() {
        let once = NewerOnce::new();
        assert!(once.is_first(&StoreError::Corrupt("x".into())));
        assert!(once.is_first(&StoreError::Corrupt("x".into())));
        assert!(
            once.is_first(&newer()),
            "an earlier other error does not use up the Newer"
        );
    }

    #[test]
    fn the_store_traits_are_send() {
        fn send<T: Send + ?Sized>() {}
        fn send_sync<T: Send + Sync + ?Sized>() {}
        send::<dyn SessionStore>();
        send::<dyn ConsentStore>();
        send_sync::<dyn ClientStateStore>();
    }
}
