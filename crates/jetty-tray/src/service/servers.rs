//! Which notification server the loop trusts with an id: the one that owns the notification service as the loop
//! knows it (the client's owner at start, then each `ServerChanged`). Ids are each server's own, so a show is
//! tracked only when the server that answered it is that one; whatever the timing, an id of another server never
//! reveals or closes anything.
//!
//! The answer to a show and the change that names its server travel on different channels, so the answer may come
//! first. Every server answers only after it took over, and takeovers are reported in the order they happened,
//! so an answer from a server the loop has not yet heard of is from one whose takeover is on its way: it waits for
//! it. An answer from a server that has been replaced is stale and is settled at once: every replaced server is
//! remembered, so such an answer never waits. A unique name never names another connection, but one connection
//! may take the name back (A, then S, then A again); an answer A gives before the loop hears of its return is
//! conservatively dropped as stale. The answers after a waiting one wait behind it, so the loop still takes them in
//! the order the shows were decided.
//!
//! Notifications shown by a server that is no longer current (stale answers, and ids forgotten at a change) are
//! never tracked, but are remembered with their server: when the client goes away (switch-off, exit) they are
//! closed there, where only that notification has that id.

use std::collections::{HashSet, VecDeque};

use super::Subject;

/// The most notifications of servers no longer current remembered for the close when the client goes away; the
/// oldest goes first (it is the least likely to be on screen still).
const LEFTOVERS: usize = 64;

/// The notification worker's answer to a show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Answer {
    /// Shown for `subject` with `id` by `server`.
    Shown {
        subject: Subject,
        id: u32,
        server: String,
    },
    /// Not shown.
    Failed { subject: Subject },
}

/// What becomes of an answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Settled {
    /// Shown by the current server: tracked.
    Ours {
        subject: Subject,
        id: u32,
        server: String,
    },
    /// Shown by a server that has been replaced: never tracked; closed at that server only when the client goes
    /// away ([`Servers::leftovers`]).
    Stale { subject: Subject, id: u32 },
    /// Not shown.
    Failed { subject: Subject },
}

/// The current server, the replaced ones, the answers waiting for their server's takeover, and the notifications
/// of servers no longer current.
#[derive(Debug)]
pub(super) struct Servers {
    /// The server that owns the notification service as the loop knows it; `None`: none.
    current: Option<String>,
    /// Every replaced server (a few bytes per change).
    past: HashSet<String>,
    /// Answers that wait: the first for its server's takeover, the rest behind it.
    held: VecDeque<Answer>,
    /// Notifications shown by servers no longer current, with their server; the most recent last.
    leftovers: VecDeque<(u32, String)>,
}

impl Servers {
    /// Starting from `owner`, the server that owned the service when the client subscribed.
    pub(super) fn new(owner: Option<String>) -> Self {
        Self {
            current: owner,
            past: HashSet::new(),
            held: VecDeque::new(),
            leftovers: VecDeque::new(),
        }
    }

    /// The server that owns the notification service as the loop knows it: every tracked id is its own.
    pub(super) fn current(&self) -> Option<&str> {
        self.current.as_deref()
    }

    /// Takes the worker's next answer; returns the answers settled now, in the order the shows were decided.
    pub(super) fn answer(&mut self, a: Answer) -> Vec<Settled> {
        self.held.push_back(a);
        self.settle()
    }

    /// The service has a new owner (`None`: none); `forgotten` are the ids of the old one's notifications that were
    /// on screen. Returns the waiting answers the change settles, in order.
    pub(super) fn changed(&mut self, owner: Option<String>, forgotten: &[u32]) -> Vec<Settled> {
        if let Some(old) = std::mem::replace(&mut self.current, owner) {
            for &id in forgotten {
                self.leave(id, &old);
            }
            self.past.insert(old);
        }
        self.settle()
    }

    /// Every answer still waiting, in order: the client is going away, so no takeover will settle them.
    pub(super) fn drain(&mut self) -> Vec<Answer> {
        self.held.drain(..).collect()
    }

    /// The notifications of servers no longer current, each with its server, oldest first: the client is going
    /// away, so they are closed there.
    pub(super) fn leftovers(&mut self) -> Vec<(u32, String)> {
        self.leftovers.drain(..).collect()
    }

    /// Remembers notification `id` of `server`, which is no longer current.
    fn leave(&mut self, id: u32, server: &str) {
        if self.leftovers.len() == LEFTOVERS {
            self.leftovers.pop_front();
        }
        self.leftovers.push_back((id, server.to_owned()));
    }

    /// Settles waiting answers from the front until one whose server has not been heard of yet.
    fn settle(&mut self) -> Vec<Settled> {
        let mut out = Vec::new();
        while let Some(a) = self.held.pop_front() {
            let settled = match a {
                Answer::Failed { subject } => Settled::Failed { subject },
                Answer::Shown {
                    subject,
                    id,
                    server,
                } if Some(&server) == self.current.as_ref() => Settled::Ours {
                    subject,
                    id,
                    server,
                },
                Answer::Shown {
                    subject,
                    id,
                    server,
                } if self.past.contains(&server) => {
                    self.leave(id, &server);
                    Settled::Stale { subject, id }
                }
                waiting @ Answer::Shown { .. } => {
                    self.held.push_front(waiting);
                    break;
                }
            };
            out.push(settled);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::tid as terminal;

    fn tid(n: u64) -> Subject {
        Subject::Terminal(terminal(n))
    }

    fn shown(term: u64, id: u32, server: &str) -> Answer {
        Answer::Shown {
            subject: tid(term),
            id,
            server: server.into(),
        }
    }

    fn ours(term: u64, id: u32, server: &str) -> Settled {
        Settled::Ours {
            subject: tid(term),
            id,
            server: server.into(),
        }
    }

    #[test]
    fn an_answer_from_the_current_server_is_ours_at_once() {
        let mut s = Servers::new(Some(":1.1".into()));
        assert_eq!(s.answer(shown(1, 1, ":1.1")), [ours(1, 1, ":1.1")]);
        assert_eq!(
            s.answer(Answer::Failed { subject: tid(2) }),
            [Settled::Failed { subject: tid(2) }]
        );
    }

    #[test]
    fn an_answer_from_a_server_not_heard_of_waits_for_its_takeover() {
        let mut s = Servers::new(Some(":1.1".into()));
        assert_eq!(s.answer(shown(1, 1, ":1.2")), []);
        // Whatever comes after it waits behind it, in order.
        assert_eq!(s.answer(Answer::Failed { subject: tid(2) }), []);
        assert_eq!(s.answer(shown(3, 2, ":1.2")), []);
        // The old server leaving settles nothing; the new one taking over settles all three.
        assert_eq!(s.changed(None, &[]), []);
        assert_eq!(
            s.changed(Some(":1.2".into()), &[]),
            [
                ours(1, 1, ":1.2"),
                Settled::Failed { subject: tid(2) },
                ours(3, 2, ":1.2"),
            ]
        );
        assert_eq!(s.current(), Some(":1.2"));
    }

    #[test]
    fn an_answer_from_a_replaced_server_is_stale() {
        let mut s = Servers::new(Some(":1.1".into()));
        assert_eq!(s.changed(Some(":1.2".into()), &[]), []);
        assert_eq!(
            s.answer(shown(1, 4, ":1.1")),
            [Settled::Stale {
                subject: tid(1),
                id: 4
            }]
        );
    }

    #[test]
    fn answers_wait_in_order_across_two_takeovers() {
        let mut s = Servers::new(Some(":1.1".into()));
        assert_eq!(s.answer(shown(1, 1, ":1.2")), []);
        assert_eq!(s.answer(shown(2, 1, ":1.3")), []);
        assert_eq!(s.changed(Some(":1.2".into()), &[]), [ours(1, 1, ":1.2")]);
        assert_eq!(s.changed(Some(":1.3".into()), &[]), [ours(2, 1, ":1.3")]);
    }

    #[test]
    fn what_still_waits_is_drained_in_order() {
        let mut s = Servers::new(None);
        assert_eq!(s.answer(shown(1, 1, ":1.2")), []);
        assert_eq!(s.answer(Answer::Failed { subject: tid(2) }), []);
        assert_eq!(
            s.drain(),
            [shown(1, 1, ":1.2"), Answer::Failed { subject: tid(2) }]
        );
        assert_eq!(s.drain(), []);
    }

    #[test]
    fn a_server_replaced_long_ago_is_still_stale() {
        let mut s = Servers::new(Some(":1.0".into()));
        for n in 1..=1000 {
            assert_eq!(s.changed(Some(format!(":1.{n}")), &[]), []);
        }
        // Its late answer is settled at once, so the next answers do not queue behind it.
        assert_eq!(
            s.answer(shown(1, 1, ":1.0")),
            [Settled::Stale {
                subject: tid(1),
                id: 1
            }]
        );
        assert_eq!(s.answer(shown(2, 2, ":1.1000")), [ours(2, 2, ":1.1000")]);
    }

    #[test]
    fn a_server_that_takes_the_name_back_is_ours_once_its_return_is_reported() {
        let mut s = Servers::new(Some(":1.1".into()));
        assert_eq!(s.changed(Some(":1.2".into()), &[]), []);
        // `:1.1` took the name back, but the loop has not heard: its answer is dropped, conservatively.
        assert_eq!(
            s.answer(shown(1, 1, ":1.1")),
            [Settled::Stale {
                subject: tid(1),
                id: 1
            }]
        );
        assert_eq!(s.changed(Some(":1.1".into()), &[]), []);
        assert_eq!(s.answer(shown(2, 2, ":1.1")), [ours(2, 2, ":1.1")]);
    }

    #[test]
    fn notifications_of_servers_no_longer_current_are_left_for_the_close_at_the_end() {
        let mut s = Servers::new(Some(":1.1".into()));
        // Ids 1 and 2 of `:1.1` were on screen at the change; then `:1.1` answers late with id 3.
        assert_eq!(s.changed(Some(":1.2".into()), &[1, 2]), []);
        assert_eq!(
            s.answer(shown(1, 3, ":1.1")),
            [Settled::Stale {
                subject: tid(1),
                id: 3
            }]
        );
        assert_eq!(
            s.leftovers(),
            [(1, ":1.1".into()), (2, ":1.1".into()), (3, ":1.1".into())]
        );
        assert_eq!(s.leftovers(), []);
        // Only the most recent are kept.
        let ids: Vec<u32> = (0..100).collect();
        assert_eq!(s.changed(Some(":1.3".into()), &ids), []);
        let left = s.leftovers();
        assert_eq!(left.len(), LEFTOVERS);
        assert_eq!(left.first(), Some(&(36, ":1.2".to_owned())));
    }
}
