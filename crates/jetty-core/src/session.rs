//! Session records and the Recently closed list.

use crate::agent::{AdapterId, AgentSessionId};
use std::collections::HashSet;

use crate::ids::{ID_LIMIT, SessionId};
use crate::time::UnixSeconds;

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
    pub closed_at_unix: UnixSeconds,
    /// The trusted command that was still running at close time, for re-run.
    pub last_command: Option<String>,
    /// The agent session that ran in the terminal, when one was known at
    /// close time (for resuming it later).
    pub agent: Option<AgentSessionRef>,
    /// The name of the profile the terminal was launched from, for starting
    /// it again on reopen (the client resolves the name).
    pub profile: Option<String>,
}

/// Names an agent's own session: the adapter that knows it, and its id.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentSessionRef {
    /// The adapter.
    pub adapter: AdapterId,
    /// The agent session.
    pub session: AgentSessionId,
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

    /// Drops damaged loaded records (`items` is newest first): an id at or
    /// above [`ID_LIMIT`], or an id an earlier (newer) record already has.
    /// Runs before the cut to the cap, so good records behind bad ones stay.
    #[must_use]
    pub(crate) fn sanitize_loaded(items: Vec<SessionRecord>) -> Vec<SessionRecord> {
        let mut seen = HashSet::new();
        items
            .into_iter()
            .filter(|r| r.id.get() < ID_LIMIT && seen.insert(r.id))
            .collect()
    }

    /// A list seeded with `items` (newest first), truncated to `cap`. The caller has run
    /// [`sanitize_loaded`](Self::sanitize_loaded) over them.
    #[must_use]
    pub(crate) fn from_loaded(cap: usize, mut items: Vec<SessionRecord>) -> Self {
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
            closed_at_unix: UnixSeconds(id),
            last_command: None,
            agent: None,
            profile: None,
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
    fn record_carries_agent_session() {
        use crate::agent::{AdapterId, AgentSessionId};
        use crate::ids::WindowId;
        use crate::lifecycle::Model;
        use crate::model::AgentInfo;

        let mut m = Model::new(Vec::new());
        let (ws, _) = m.attach_window(WindowId::from(1)).unwrap();
        m.new_tab(ws, None);
        let wk = m.workspace(ws).expect("workspace");
        let (plain, agent) = (
            wk.tabs[0].layout.terminals()[0],
            wk.tabs[1].layout.terminals()[0],
        );
        m.set_detected_agent(
            agent,
            Some(AgentInfo {
                adapter: AdapterId::new("claude-code").expect("adapter id"),
                name: "Claude Code".into(),
                title: None,
                session: None,
            }),
        );
        m.set_agent_title(agent, "fix the build".into());
        let session = AgentSessionId::new("s-1").expect("session id");
        m.set_agent_session(agent, session.clone());
        let info = m.terminal(agent).and_then(|i| i.detected.clone());
        assert_eq!(
            info.as_ref().and_then(|a| a.title.as_deref()),
            Some("fix the build")
        );

        m.close_terminal(agent, UnixSeconds(2));
        m.close_terminal(plain, UnixSeconds(3));
        let recs = m.recently_closed();
        assert_eq!(recs[0].agent, None, "no agent detected, no agent session");
        assert_eq!(
            recs[1].agent,
            Some(AgentSessionRef {
                adapter: AdapterId::new("claude-code").expect("adapter id"),
                session,
            })
        );
    }

    #[test]
    fn sanitize_loaded_drops_over_limit_and_repeated_ids_and_keeps_order() {
        let mut newest_9 = rec(9);
        newest_9.title = "newest".into();
        let loaded = vec![
            rec(ID_LIMIT),
            newest_9.clone(),
            rec(4),
            rec(9),
            rec(u64::MAX),
            rec(2),
            rec(4),
        ];
        let ids: Vec<u64> = RecentlyClosed::sanitize_loaded(loaded)
            .iter()
            .map(|r| r.id.get())
            .collect();
        assert_eq!(ids, [9, 4, 2]);
        let kept = RecentlyClosed::sanitize_loaded(vec![newest_9.clone(), rec(9)]);
        assert_eq!(
            kept,
            [newest_9],
            "the first (newest) record of an id is kept"
        );
    }

    #[test]
    fn take_removes_only_the_match() {
        let mut r = RecentlyClosed::from_loaded(5, vec![rec(2), rec(1)]);
        assert_eq!(r.take(SessionId::from(1)), Some(rec(1)));
        assert_eq!(r.take(SessionId::from(1)), None);
        assert_eq!(r.items().len(), 1);
    }
}
