//! The consent question: when to ask about an adapter's global integration, and the
//! user's answers.

use std::collections::HashSet;
use std::io;
use std::path::Path;

use jetty_core::AdapterId;
use jetty_core::TerminalId;
use jetty_core::{ConsentState, ConsentStore, NewerOnce};

use super::Registered;
use crate::files::{Symlink, read_regular};
use crate::guard::guarded;
use crate::service::AgentEvent;

/// The user's consent answers: stored (`Added`, `Never`) and for this run ("not now", asked,
/// and the questions not yet answered).
pub(super) struct Consent {
    store: Box<dyn ConsentStore>,
    /// Whether a refusal to save over a newer file has been warned about.
    newer: NewerOnce,
    stored: Vec<(AdapterId, ConsentState)>,
    not_now: HashSet<AdapterId>,
    asked: HashSet<AdapterId>,
    pending: HashSet<AdapterId>,
}

impl Consent {
    pub(super) fn new(store: Box<dyn ConsentStore>) -> Self {
        let stored = store.load().unwrap_or_else(|e| {
            tracing::warn!(error = %e, "agent consent not loaded; asking again");
            Vec::new()
        });
        Self {
            store,
            newer: NewerOnce::new(),
            stored,
            not_now: HashSet::new(),
            asked: HashSet::new(),
            pending: HashSet::new(),
        }
    }

    /// Whether the user may be asked about `id` now: not `Never`, not "not now", not asked
    /// already in this run. A stored `Added` does not stop a question: the caller asks only when
    /// the integration is missing, and then it was removed or went stale.
    fn may_ask(&self, id: &AdapterId) -> bool {
        let never = self
            .stored
            .iter()
            .any(|(a, s)| a == id && *s == ConsentState::Never);
        !never && !self.not_now.contains(id) && !self.asked.contains(id)
    }

    /// An answer about `id` arrived: true when a question about it was asked in this run and not
    /// yet answered (it is answered now). Only such an answer may add the integration.
    pub(super) fn answer(&mut self, id: &AdapterId) -> bool {
        self.pending.remove(id)
    }

    pub(super) fn remember(&mut self, id: &AdapterId, state: ConsentState) {
        match self.stored.iter_mut().find(|(a, _)| a == id) {
            Some(item) => item.1 = state,
            None => self.stored.push((id.clone(), state)),
        }
        if let Err(e) = self.store.save(&self.stored) {
            // A newer store file refuses every save: say so once at `warn`.
            if self.newer.is_first(&e) {
                tracing::warn!(adapter = %id, error = %e, "agent consent not saved");
            } else {
                tracing::debug!(adapter = %id, error = %e, "agent consent not saved");
            }
        }
    }

    /// "Not now": not asked again until the server restarts.
    pub(super) fn not_now(&mut self, id: &AdapterId) {
        self.not_now.insert(id.clone());
    }

    /// The Add about `id` failed: its question counts as not asked, so the next detection by
    /// process asks again. "Not now" and "Never" are untouched.
    pub(super) fn add_failed(&mut self, id: &AdapterId) {
        self.asked.remove(id);
    }

    /// The integration was written.
    pub(super) fn added(&mut self, id: &AdapterId) {
        self.not_now.remove(id);
        self.remember(id, ConsentState::Added);
    }

    /// The question about `adapter`'s global integration for an agent found in `terminal`, if
    /// the integration is missing from its file and the user may be asked; asking counts as the
    /// one question of this run. The caller asks only for an agent detected by process: a
    /// profile launch has per-process hooks and a status record alone is not trusted.
    pub(super) fn offer(
        &mut self,
        terminal: TerminalId,
        adapter: &Registered,
    ) -> Option<AgentEvent> {
        let id = adapter.id.clone();
        if !self.may_ask(&id) {
            return None;
        }
        let integration = guarded("integration", || adapter.adapter.integration())??;
        let global = guarded("global integration", || integration.global_integration())??;
        let current = read_settings(Path::new(&global.path))
            .inspect_err(|e| {
                tracing::debug!(adapter = %id, error = %e, "settings unreadable; not asking");
            })
            .ok()?;
        // An adapter that panics here asks nothing.
        if guarded("integration present", || {
            integration.integration_present(current.as_deref())
        }) != Some(false)
        {
            return None;
        }
        self.asked.insert(id.clone());
        self.pending.insert(id.clone());
        Some(AgentEvent::ConsentNeeded {
            terminal,
            adapter: id,
            agent_name: adapter.name.clone(),
            integration: global,
        })
    }
}

/// A settings file's bytes (following a symlink, never waiting on a FIFO), `None` if it does
/// not exist; anything but a regular file is an error.
fn read_settings(path: &Path) -> io::Result<Option<Vec<u8>>> {
    match read_regular(path, Symlink::Follow) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::tests::{mkfifo, within_5s};
    use jetty_core::StoreError;
    use std::sync::{Arc, Mutex};

    /// Refuses every save as a newer file refuses it.
    struct NewerStore;

    impl ConsentStore for NewerStore {
        fn load(&self) -> Result<Vec<(AdapterId, ConsentState)>, StoreError> {
            Ok(Vec::new())
        }
        fn save(&self, _: &[(AdapterId, ConsentState)]) -> Result<(), StoreError> {
            Err(StoreError::Newer {
                path: "consent.json".into(),
                found: 9,
                supported: 1,
            })
        }
    }

    #[test]
    fn a_newer_store_file_is_warned_about_once() {
        #[derive(Clone, Default)]
        struct Buf(Arc<Mutex<Vec<u8>>>);
        impl io::Write for Buf {
            fn write(&mut self, b: &[u8]) -> io::Result<usize> {
                self.0.lock().unwrap().extend_from_slice(b);
                Ok(b.len())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let buf = Buf::default();
        let sink = buf.clone();
        let subscriber = tracing_subscriber::fmt()
            .with_max_level(tracing::Level::DEBUG)
            .with_ansi(false)
            .with_writer(move || sink.clone())
            .finish();
        tracing::subscriber::with_default(subscriber, || {
            let mut consent = Consent::new(Box::new(NewerStore));
            let id = AdapterId::new("claude-code").unwrap();
            consent.remember(&id, ConsentState::Never);
            consent.remember(&id, ConsentState::Added);
        });
        let log = String::from_utf8(buf.0.lock().unwrap().clone()).unwrap();
        assert_eq!(log.matches("WARN").count(), 1, "{log}");
        assert_eq!(log.matches("DEBUG").count(), 1, "{log}");
    }

    /// The settings file is read through a symlink (dotfiles keep it elsewhere), but a FIFO at
    /// its path never stalls the host thread: it is unreadable, so nothing is asked.
    #[test]
    fn read_settings_follows_symlinks_and_never_waits_on_a_fifo() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("target.json");
        std::fs::write(&target, "{}").unwrap();
        let link = dir.path().join("settings.json");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        assert_eq!(read_settings(&link).unwrap(), Some(b"{}".to_vec()));
        assert_eq!(read_settings(&dir.path().join("none")).unwrap(), None);

        let fifo = dir.path().join("fifo.json");
        mkfifo(&fifo);
        let answer = within_5s(move || read_settings(&fifo).map_err(|e| e.kind()));
        assert_eq!(answer, Err(io::ErrorKind::InvalidInput));
    }
}
