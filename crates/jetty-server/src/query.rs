//! Running a chunked terminal query without holding the terminal's lock for longer than one chunk.

use std::ops::Deref;

use jetty_protocol::Pos;
use jetty_term::{Chunk, TermState};

/// The rows one query step may visit under one lock.
pub(crate) const QUERY_BUDGET_ROWS: usize = 512;

/// Calls `step` from `from` until it is done, taking `lock` afresh for every call: the guard of one chunk is
/// dropped before the next is taken, so the PTY reader is never kept waiting for a whole range.
///
/// # Errors
///
/// The first error `step` returns.
pub(crate) fn run_chunked<G, T, E>(
    mut lock: impl FnMut() -> G,
    mut from: Pos,
    mut step: impl FnMut(&TermState, Pos) -> Result<Chunk<T>, E>,
) -> Result<T, E>
where
    G: Deref<Target = TermState>,
{
    loop {
        let guard = lock();
        match step(&guard, from)? {
            Chunk::Done(done) => return Ok(done),
            Chunk::More(next) => from = next,
        }
    }
}

#[cfg(test)]
mod tests;
