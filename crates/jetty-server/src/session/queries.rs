//! The session's queries (`crate::query`): kept in the order the router handed
//! them over and answered in that order, with at most one step between two
//! looks at the session's other inputs (every message ready at a look is
//! handled first), so other messages for the window overtake a running query.
//! A newer search supersedes one of the same terminal not yet answered, and a
//! visible-match search one of its own kind: the older is answered at once,
//! empty (`Gone` for a search), and dropped.
//!
//! Queries still pending when the window is closed get no answer: the
//! connection is ending.
//!
//! A query counts against the window's queue budget from its hand-over
//! (`Outbox::query`) until its answer is written here.
//!
//! A panic in a query's step is contained (standards §2): the query is
//! answered empty, the session never reads the terminal again, and the router
//! is told once, so it stops the terminal.

use std::any::Any;
use std::collections::VecDeque;
use std::io;
use std::panic::{self, AssertUnwindSafe};
use std::sync::Arc;

use jetty_core::TerminalId;
use jetty_term::TermState;

use super::{Session, lock_responsive, write_or_drop};
use crate::client::{Latest, SharedStream};
use crate::query::{Answer, Query};

/// The queries waiting for their answer, oldest first. Each has an id for its
/// time here, so a step that waited for a lock can tell whether its query is
/// still the next.
pub(super) struct Queries {
    waiting: VecDeque<(u64, Query)>,
    last_id: u64,
}

impl Queries {
    pub(super) fn new() -> Self {
        Self {
            waiting: VecDeque::new(),
            last_id: 0,
        }
    }

    pub(super) fn is_empty(&self) -> bool {
        self.waiting.is_empty()
    }

    /// The id of the query answered next.
    pub(super) fn next_id(&self) -> Option<u64> {
        self.waiting.front().map(|(id, _)| *id)
    }

    /// Takes in query `q`, just handed over. An unanswered query it supersedes
    /// is answered at once and dropped (at most one: each arrival drops the
    /// one before it).
    pub(super) fn arrive(
        &mut self,
        q: Query,
        stream: &mut SharedStream,
        latest: &Latest,
    ) -> io::Result<()> {
        if let Some(i) = self.waiting.iter().position(|(_, old)| q.supersedes(old))
            && let Some((_, old)) = self.waiting.remove(i)
        {
            write_answer(&old, old.empty(), stream, latest)?;
        }
        self.last_id += 1;
        self.waiting.push_back((self.last_id, q));
        Ok(())
    }

    /// Answers the next query with `answer` (`None`: empty) and drops it.
    fn answer_next(
        &mut self,
        answer: Option<Answer>,
        stream: &mut SharedStream,
        latest: &Latest,
    ) -> io::Result<()> {
        let Some((_, q)) = self.waiting.pop_front() else {
            return Ok(());
        };
        let answer = answer.unwrap_or_else(|| q.empty());
        write_answer(&q, answer, stream, latest)
    }
}

/// Writes `answer` to `q` and stops counting `q` against the window's budget.
fn write_answer(
    q: &Query,
    answer: Answer,
    stream: &mut SharedStream,
    latest: &Latest,
) -> io::Result<()> {
    let (reply, notice) = q.reply(answer);
    let written = write_or_drop(stream, &reply)
        .and_then(|()| notice.map_or(Ok(()), |n| write_or_drop(stream, &n)));
    latest.uncount_query(q);
    written
}

impl Session {
    /// Spends at most one step, `step`, on the next query (`Query::step`; a
    /// test may pass another, so a panic in it can be tested).
    /// The terminal's lock is awaited as for a push, writing the
    /// router's messages meanwhile; a query superseded while it waits is not
    /// stepped.
    pub(super) fn query_step_with(
        &mut self,
        step: &mut impl FnMut(&mut Query, &TermState) -> Option<Answer>,
    ) -> io::Result<()> {
        let Some((id, q)) = self.queries.waiting.front_mut() else {
            return Ok(());
        };
        let (id, term) = (*id, q.term());
        let Some(state) = q
            .state()
            .filter(|_| !self.panicked.contains(&term))
            .map(Arc::clone)
        else {
            // Refused by the router, or a terminal this session no longer reads.
            return self.answer_next(None);
        };
        // Contained as the step below is: a panic leaves only this query half
        // changed, and it is answered empty and dropped.
        match panic::catch_unwind(AssertUnwindSafe(|| q.prepare())) {
            Ok(None) => {}
            Ok(Some(answer)) => return self.answer_next(Some(answer)),
            Err(p) => return self.query_panicked(term, &*p),
        }
        let Some(guard) = lock_responsive(
            &state,
            &mut self.stream,
            &self.out,
            &mut self.deferred,
            &mut self.queries,
            Some(id),
        )?
        else {
            // Superseded while it waited, and answered then.
            return Ok(());
        };
        let Some((_, q)) = self.queries.waiting.front_mut() else {
            return Ok(());
        };
        // Contained so one terminal's bug does not end this window's session.
        // What a panic leaves is safe to touch: the terminal's lock is a
        // `parking_lot` mutex, which unlocks on unwind and does not poison; a
        // step only reads the terminal (`&TermState`); the query, half done,
        // is answered empty and dropped; and this session never reads the
        // terminal again.
        let stepped = panic::catch_unwind(AssertUnwindSafe(|| step(q, &guard)));
        drop(guard);
        match stepped {
            Ok(None) => Ok(()),
            Ok(Some(answer)) => self.answer_next(Some(answer)),
            Err(p) => self.query_panicked(term, &*p),
        }
    }

    fn answer_next(&mut self, answer: Option<Answer>) -> io::Result<()> {
        self.queries
            .answer_next(answer, &mut self.stream, &self.out.latest)
    }

    /// After the next query's step on terminal `t` panicked: stops reading
    /// `t` (the router is told) and answers the query empty.
    fn query_panicked(&mut self, t: TerminalId, panic: &(dyn Any + Send)) -> io::Result<()> {
        self.stop_reading(t, "query", panic);
        self.answer_next(None)
    }
}

#[cfg(test)]
mod tests;
