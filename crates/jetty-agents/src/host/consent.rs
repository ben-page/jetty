//! The consent question (D5, R15): when to ask about an adapter's global integration, and the
//! user's answers.

use std::collections::HashSet;
use std::fs::File;
use std::io::{self, Read};
use std::path::Path;

use jetty_core::agent::{AdapterId, AgentAdapter};
use jetty_core::ids::TerminalId;
use jetty_core::ports::{ConsentState, ConsentStore};

use crate::files::MAX_READ;
use crate::service::AgentEvent;

/// The user's consent answers: stored (`Added`, `Never`) and for this run ("not now", asked,
/// and the questions not yet answered).
pub(super) struct Consent {
    store: Box<dyn ConsentStore + Send>,
    stored: Vec<(AdapterId, ConsentState)>,
    not_now: HashSet<AdapterId>,
    asked: HashSet<AdapterId>,
    pending: HashSet<AdapterId>,
}

impl Consent {
    pub(super) fn new(store: Box<dyn ConsentStore + Send>) -> Self {
        let stored = store.load().unwrap_or_else(|e| {
            tracing::warn!(error = %e, "agent consent not loaded; asking again");
            Vec::new()
        });
        Self {
            store,
            stored,
            not_now: HashSet::new(),
            asked: HashSet::new(),
            pending: HashSet::new(),
        }
    }

    /// Whether the user may be asked about `id` now: not `Never`, not "not now", not asked
    /// already in this run. A stored `Added` does not stop a question: the caller asks only when
    /// the integration is missing, and then it was removed or went stale (R15).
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
            tracing::warn!(adapter = %id, error = %e, "agent consent not saved");
        }
    }

    /// "Not now": not asked again until the server restarts.
    pub(super) fn not_now(&mut self, id: &AdapterId) {
        self.not_now.insert(id.clone());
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
        adapter: &dyn AgentAdapter,
    ) -> Option<AgentEvent> {
        let id = adapter.id();
        if !self.may_ask(&id) {
            return None;
        }
        let integration = adapter.global_integration()?;
        let current = read_settings(Path::new(&integration.path))
            .inspect_err(|e| {
                tracing::debug!(adapter = %id, error = %e, "settings unreadable; not asking");
            })
            .ok()?;
        if adapter.integration_present(current.as_deref()) {
            return None;
        }
        self.asked.insert(id.clone());
        self.pending.insert(id.clone());
        Some(AgentEvent::ConsentNeeded {
            terminal,
            adapter: id,
            agent_name: adapter.display_name(),
            integration,
        })
    }
}

/// A settings file's bytes (following a symlink), `None` if it does not exist.
fn read_settings(path: &Path) -> io::Result<Option<Vec<u8>>> {
    match std::fs::metadata(path) {
        Ok(m) if m.is_file() => {}
        Ok(_) => return Err(io::Error::from(io::ErrorKind::InvalidInput)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    }
    let mut bytes = Vec::new();
    File::open(path)?.take(MAX_READ).read_to_end(&mut bytes)?;
    Ok(Some(bytes))
}
