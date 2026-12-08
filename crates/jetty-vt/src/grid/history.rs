//! `History`: the rows that scrolled off the top of a screen, oldest first.

use std::collections::VecDeque;

use super::Row;

/// Scrollback: a bounded queue of rows, the oldest evicted first.
#[derive(Debug)]
pub struct History {
    rows: VecDeque<Row>,
    cap: usize,
}

impl History {
    pub(crate) fn new(cap: usize) -> Self {
        Self {
            rows: VecDeque::new(),
            cap,
        }
    }

    /// The number of rows held.
    #[must_use]
    pub fn len(&self) -> usize {
        self.rows.len()
    }

    /// Whether no row is held.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// The most rows kept.
    #[must_use]
    pub fn cap(&self) -> usize {
        self.cap
    }

    /// The row `i` places after the oldest.
    #[must_use]
    pub fn get(&self, i: usize) -> Option<&Row> {
        self.rows.get(i)
    }

    /// The rows from the oldest to the newest.
    pub fn iter(&self) -> impl DoubleEndedIterator<Item = &Row> {
        self.rows.iter()
    }

    /// Adds `row` as the newest. Returns a row whose buffer the caller can reuse: the evicted oldest row, or `row`
    /// itself when the history keeps nothing.
    pub(crate) fn push(&mut self, row: Row) -> Option<Row> {
        if self.cap == 0 {
            return Some(row);
        }
        let evicted = if self.rows.len() == self.cap {
            self.rows.pop_front()
        } else {
            None
        };
        self.rows.push_back(row);
        evicted
    }

    #[expect(dead_code, reason = "used by plan 04")]
    /// Removes and returns the newest row.
    pub(crate) fn pop_newest(&mut self) -> Option<Row> {
        self.rows.pop_back()
    }

    #[expect(dead_code, reason = "used by plan 04")]
    /// Drops every row.
    pub(crate) fn clear(&mut self) {
        self.rows.clear();
    }
}
