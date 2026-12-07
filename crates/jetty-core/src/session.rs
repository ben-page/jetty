//! Session records and the Recently closed list.

use crate::ids::SessionId;

/// Maximum number of Recently closed entries.
pub const RECENTLY_CLOSED_CAP: usize = 50;

/// What is remembered about a closed terminal's session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionRecord {
    /// The session's id.
    pub id: SessionId,
    /// Working folder at close time.
    pub cwd: Option<String>,
    /// Last title at close time.
    pub title: String,
    /// Unix time of closing.
    pub closed_at_unix: u64,
    /// The trusted command that was still running at close time, for re-run.
    pub last_command: Option<String>,
}

/// Bounded list of closed sessions, newest first.
#[derive(Clone, Debug)]
pub struct RecentlyClosed {
    cap: usize,
    items: Vec<SessionRecord>,
}

impl RecentlyClosed {
    /// An empty list holding at most `cap` records.
    #[must_use]
    pub fn new(cap: usize) -> Self {
        Self {
            cap,
            items: Vec::new(),
        }
    }

    /// A list seeded with `items` (newest first), truncated to `cap`.
    #[must_use]
    pub fn from_loaded(cap: usize, mut items: Vec<SessionRecord>) -> Self {
        items.truncate(cap);
        Self { cap, items }
    }

    /// Adds `r` as the newest record, evicting the oldest beyond the cap.
    pub fn push(&mut self, r: SessionRecord) {
        self.items.insert(0, r);
        self.items.truncate(self.cap);
    }

    /// Removes and returns the record with `id`.
    pub fn take(&mut self, id: SessionId) -> Option<SessionRecord> {
        let i = self.items.iter().position(|r| r.id == id)?;
        Some(self.items.remove(i))
    }

    /// The records, newest first.
    #[must_use]
    pub fn items(&self) -> &[SessionRecord] {
        &self.items
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(id: u64) -> SessionRecord {
        SessionRecord {
            id: SessionId::from(id),
            cwd: None,
            title: format!("t{id}"),
            closed_at_unix: id,
            last_command: None,
        }
    }

    #[test]
    fn push_is_newest_first_and_evicts_oldest() {
        let mut r = RecentlyClosed::new(2);
        r.push(rec(1));
        r.push(rec(2));
        r.push(rec(3));
        let ids: Vec<u64> = r.items().iter().map(|s| s.id.get()).collect();
        assert_eq!(ids, [3, 2]);
    }

    #[test]
    fn take_removes_only_the_match() {
        let mut r = RecentlyClosed::from_loaded(5, vec![rec(2), rec(1)]);
        assert_eq!(r.take(SessionId::from(1)), Some(rec(1)));
        assert_eq!(r.take(SessionId::from(1)), None);
        assert_eq!(r.items().len(), 1);
    }
}
