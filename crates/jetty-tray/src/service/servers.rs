//! Which notification server the loop trusts with an id: the one that owns the notification service as the loop
//! knows it (the client's owner at start, then each `ServerChanged`). Ids are each server's own, so a show is
//! tracked only when the server that answered it is that one; whatever the timing, an id of another server never
//! reveals or closes anything.
//!
//! The answer to a show and the change that names its server travel on different channels, so the answer may come
//! first. Every server answers only after it took over, and takeovers are reported in the order they happened,
//! so an answer from a server the loop has not yet heard of is from one whose takeover is on its way: it waits for
//! it. An answer from a server that has been replaced is stale (a server's name is never reused) and is settled at
//! once. The answers after a waiting one wait behind it, so the loop still takes them in the order the shows were
//! decided.

use std::collections::VecDeque;

use jetty_protocol::TerminalId;

/// The most replaced servers remembered. An answer from one forgotten waits like one from a server not yet heard
/// of, until the notifications are switched off or the helper exits.
const PAST: usize = 16;

/// The notification worker's answer to a show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Answer {
    /// Shown for `term` with `id` by `server`.
    Shown {
        term: TerminalId,
        id: u32,
        server: String,
    },
    /// Not shown.
    Failed { term: TerminalId },
}

/// What becomes of an answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Settled {
    /// Shown by the current server: tracked.
    Ours {
        term: TerminalId,
        id: u32,
        server: String,
    },
    /// Shown by a server that has been replaced: never tracked, never closed.
    Stale { term: TerminalId, id: u32 },
    /// Not shown.
    Failed { term: TerminalId },
}

/// The current server, the replaced ones and the answers waiting for their server's takeover.
#[derive(Debug)]
pub(super) struct Servers {
    /// The server that owns the notification service as the loop knows it; `None`: none.
    current: Option<String>,
    /// The replaced servers, the most recent last.
    past: VecDeque<String>,
    /// Answers that wait: the first for its server's takeover, the rest behind it.
    held: VecDeque<Answer>,
}

impl Servers {
    /// Starting from `owner`, the server that owned the service when the client subscribed.
    pub(super) fn new(owner: Option<String>) -> Self {
        Self {
            current: owner,
            past: VecDeque::new(),
            held: VecDeque::new(),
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

    /// The service has a new owner (`None`: none); returns the waiting answers it settles, in order.
    pub(super) fn changed(&mut self, owner: Option<String>) -> Vec<Settled> {
        if let Some(old) = std::mem::replace(&mut self.current, owner) {
            if self.past.len() == PAST {
                self.past.pop_front();
            }
            self.past.push_back(old);
        }
        self.settle()
    }

    /// Every answer still waiting, in order: the client is going away, so no takeover will settle them.
    pub(super) fn drain(&mut self) -> Vec<Answer> {
        self.held.drain(..).collect()
    }

    /// Settles waiting answers from the front until one whose server has not been heard of yet.
    fn settle(&mut self) -> Vec<Settled> {
        let mut out = Vec::new();
        while let Some(a) = self.held.front() {
            let settled = match a {
                Answer::Failed { term } => Settled::Failed { term: *term },
                Answer::Shown { term, id, server } if Some(server) == self.current.as_ref() => {
                    Settled::Ours {
                        term: *term,
                        id: *id,
                        server: server.clone(),
                    }
                }
                Answer::Shown { term, id, server } if self.past.contains(server) => {
                    Settled::Stale {
                        term: *term,
                        id: *id,
                    }
                }
                Answer::Shown { .. } => break,
            };
            self.held.pop_front();
            out.push(settled);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::tid;

    fn shown(term: u64, id: u32, server: &str) -> Answer {
        Answer::Shown {
            term: tid(term),
            id,
            server: server.into(),
        }
    }

    fn ours(term: u64, id: u32, server: &str) -> Settled {
        Settled::Ours {
            term: tid(term),
            id,
            server: server.into(),
        }
    }

    #[test]
    fn an_answer_from_the_current_server_is_ours_at_once() {
        let mut s = Servers::new(Some(":1.1".into()));
        assert_eq!(s.answer(shown(1, 1, ":1.1")), [ours(1, 1, ":1.1")]);
        assert_eq!(
            s.answer(Answer::Failed { term: tid(2) }),
            [Settled::Failed { term: tid(2) }]
        );
    }

    #[test]
    fn an_answer_from_a_server_not_heard_of_waits_for_its_takeover() {
        let mut s = Servers::new(Some(":1.1".into()));
        assert_eq!(s.answer(shown(1, 1, ":1.2")), []);
        // Whatever comes after it waits behind it, in order.
        assert_eq!(s.answer(Answer::Failed { term: tid(2) }), []);
        assert_eq!(s.answer(shown(3, 2, ":1.2")), []);
        // The old server leaving settles nothing; the new one taking over settles all three.
        assert_eq!(s.changed(None), []);
        assert_eq!(
            s.changed(Some(":1.2".into())),
            [
                ours(1, 1, ":1.2"),
                Settled::Failed { term: tid(2) },
                ours(3, 2, ":1.2"),
            ]
        );
        assert_eq!(s.current(), Some(":1.2"));
    }

    #[test]
    fn an_answer_from_a_replaced_server_is_stale() {
        let mut s = Servers::new(Some(":1.1".into()));
        assert_eq!(s.changed(Some(":1.2".into())), []);
        assert_eq!(
            s.answer(shown(1, 4, ":1.1")),
            [Settled::Stale {
                term: tid(1),
                id: 4
            }]
        );
    }

    #[test]
    fn answers_wait_in_order_across_two_takeovers() {
        let mut s = Servers::new(Some(":1.1".into()));
        assert_eq!(s.answer(shown(1, 1, ":1.2")), []);
        assert_eq!(s.answer(shown(2, 1, ":1.3")), []);
        assert_eq!(s.changed(Some(":1.2".into())), [ours(1, 1, ":1.2")]);
        assert_eq!(s.changed(Some(":1.3".into())), [ours(2, 1, ":1.3")]);
    }

    #[test]
    fn what_still_waits_is_drained_in_order() {
        let mut s = Servers::new(None);
        assert_eq!(s.answer(shown(1, 1, ":1.2")), []);
        assert_eq!(s.answer(Answer::Failed { term: tid(2) }), []);
        assert_eq!(
            s.drain(),
            [shown(1, 1, ":1.2"), Answer::Failed { term: tid(2) }]
        );
        assert_eq!(s.drain(), []);
    }

    #[test]
    fn only_the_last_replaced_servers_are_remembered() {
        let mut s = Servers::new(Some(":1.0".into()));
        for n in 1..=PAST + 1 {
            assert_eq!(s.changed(Some(format!(":1.{n}"))), []);
        }
        // `:1.0` was pushed out: its answer waits (and is drained at the end); `:1.1` is still known as replaced.
        assert_eq!(s.answer(shown(1, 1, ":1.0")), []);
        assert_eq!(s.drain(), [shown(1, 1, ":1.0")]);
        assert_eq!(
            s.answer(shown(1, 1, ":1.1")),
            [Settled::Stale {
                term: tid(1),
                id: 1
            }]
        );
    }
}
