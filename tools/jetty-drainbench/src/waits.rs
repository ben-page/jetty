//! What the run waits for, separate from the socket: a [`Waiter`] reads a channel of [`Seen`] values and keeps the
//! latest known state, so a wait answers from what is known and does not depend on which message came first.

use std::collections::HashMap;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use jetty_protocol::{DecodedCell, TermUpdate, decode_row};

/// What the client's reader thread tells the run.
pub enum Seen {
    /// Terminals of the active tab, and how many tabs there are.
    Workspace(Vec<u64>, usize),
    /// A terminal's screen update. The reader acknowledges it and passes it on undecoded, so decoding never
    /// delays an acknowledgement inside the timed window.
    Update(Box<TermUpdate>),
}

/// A wait that did not end well.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum WaitError {
    /// The time ran out.
    #[error("timed out waiting for {0}")]
    TimedOut(&'static str),
    /// The server closed the connection first.
    #[error("server closed while waiting for {0}")]
    Closed(&'static str),
    /// The workload finished but its end-of-run line never showed on screen.
    #[error("the end-of-run line {0:?} never showed on the screen within {1:?}")]
    SentinelMissing(String, Duration),
}

/// One terminal's screen as the updates have built it: the text of every row, padded to the grid's width.
#[derive(Default)]
struct Screen {
    rows: Vec<String>,
}

impl Screen {
    fn apply(&mut self, u: &TermUpdate, scratch: &mut Vec<DecodedCell>) {
        let rows = usize::from(u.rows);
        let width = usize::from(u.cols);
        if u.full || self.rows.len() != rows {
            self.rows = vec![" ".repeat(width); rows];
        }
        for row in &u.changed {
            decode_row(row, u.cols, scratch);
            if let Some(slot) = self.rows.get_mut(usize::from(row.index)) {
                slot.clear();
                // A wide character's spacer cell has no text; every other cell is one cell wide.
                slot.extend(scratch.iter().map(|c| c.text.as_str()));
            }
        }
    }

    /// Whether `needle` shows. The rows are joined with no separator and each is padded to the grid's width, so
    /// a line that wrapped at the grid's edge still matches.
    fn shows(&self, needle: &str) -> bool {
        self.rows.concat().contains(needle)
    }
}

/// Reads [`Seen`] values and answers the run's waits from the latest state.
pub struct Waiter {
    seen: Receiver<Seen>,
    timeout: Duration,
    terms: Vec<u64>,
    tabs: usize,
    sizes: HashMap<u64, (u16, u16)>,
    screens: HashMap<u64, Screen>,
    scratch: Vec<DecodedCell>,
}

impl Waiter {
    /// A waiter whose every wait gives up after `timeout`.
    pub fn new(seen: Receiver<Seen>, timeout: Duration) -> Self {
        Self {
            seen,
            timeout,
            terms: Vec::new(),
            tabs: 0,
            sizes: HashMap::new(),
            screens: HashMap::new(),
            scratch: Vec::new(),
        }
    }

    fn absorb(&mut self, s: Seen) {
        match s {
            Seen::Workspace(terms, tabs) => {
                self.terms = terms;
                self.tabs = tabs;
            }
            Seen::Update(u) => {
                self.sizes.insert(u.term.0, (u.cols, u.rows));
                self.screens
                    .entry(u.term.0)
                    .or_default()
                    .apply(&u, &mut self.scratch);
            }
        }
    }

    /// Reads messages until `ready` holds of the state; the state is checked before anything is read.
    fn until(
        &mut self,
        what: &'static str,
        ready: impl Fn(&Self) -> bool,
    ) -> Result<(), WaitError> {
        let deadline = Instant::now() + self.timeout;
        while !ready(self) {
            let left = deadline.saturating_duration_since(Instant::now());
            match self.seen.recv_timeout(left) {
                Ok(s) => self.absorb(s),
                Err(RecvTimeoutError::Timeout) => return Err(WaitError::TimedOut(what)),
                Err(RecvTimeoutError::Disconnected) => return Err(WaitError::Closed(what)),
            }
        }
        Ok(())
    }

    /// The first terminal of the active tab.
    pub fn wait_terminal(&mut self) -> Result<u64, WaitError> {
        self.until("a terminal", |w| !w.terms.is_empty())?;
        Ok(self.terms[0])
    }

    /// Waits until the workspace has `n` tabs.
    pub fn wait_tabs(&mut self, n: usize) -> Result<(), WaitError> {
        self.until("the tabs", |w| w.tabs >= n)
    }

    /// Waits until `term` shows at `cols` x `rows`.
    pub fn wait_size(&mut self, term: u64, cols: u16, rows: u16) -> Result<(), WaitError> {
        self.until("the resize", |w| w.sizes.get(&term) == Some(&(cols, rows)))
    }

    /// Waits until the screen `term` shows holds `sentinel`. The screen is whichever the updates carry: with a
    /// workload that ends in the alternate screen, the line must have been printed there.
    pub fn wait_sentinel(&mut self, term: u64, sentinel: &str) -> Result<(), WaitError> {
        self.until("the end-of-run line", |w| {
            w.screens.get(&term).is_some_and(|s| s.shows(sentinel))
        })
        .map_err(|e| match e {
            WaitError::TimedOut(_) => WaitError::SentinelMissing(sentinel.to_owned(), self.timeout),
            other => other,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;
    use std::thread;

    use jetty_protocol::{EncodedRow, RowBuilder, Style, TerminalId};

    use super::*;

    const SHORT: Duration = Duration::from_millis(100);

    fn row(index: u16, text: &str) -> EncodedRow {
        let mut b = RowBuilder::new();
        for c in text.chars() {
            b.push_cell(c, &[], Style::default());
        }
        b.finish(index)
    }

    fn update(term: u64, cols: u16, rows: u16, lines: &[(u16, &str)], alt: bool) -> Seen {
        let mut u = TermUpdate::default();
        u.term = TerminalId::from(term);
        u.cols = cols;
        u.rows = rows;
        u.full = true;
        u.changed = lines.iter().map(|&(i, t)| row(i, t)).collect();
        u.modes.alt_screen = alt;
        Seen::Update(Box::new(u))
    }

    fn waiter(msgs: Vec<Seen>) -> (Waiter, mpsc::Sender<Seen>) {
        let (tx, rx) = mpsc::channel();
        for m in msgs {
            tx.send(m).unwrap();
        }
        (Waiter::new(rx, SHORT), tx)
    }

    /// Review focus 4: the only workspace message comes before the size message; the tab count is reached over
    /// several messages; the server closes mid-wait.
    #[test]
    fn waits_do_not_depend_on_message_order() {
        // Workspace first, then the size: the terminal wait must not need a later message, and the size wait
        // must not need the workspace again.
        let (mut w, _tx) = waiter(vec![
            Seen::Workspace(vec![7], 1),
            update(7, 103, 28, &[], false),
        ]);
        assert_eq!(w.wait_size(7, 103, 28), Ok(()));
        assert_eq!(w.wait_terminal(), Ok(7));
        assert_eq!(w.wait_tabs(1), Ok(()));

        // The size first, then the workspace.
        let (mut w, _tx) = waiter(vec![
            update(7, 103, 28, &[], false),
            Seen::Workspace(vec![7], 1),
        ]);
        assert_eq!(w.wait_terminal(), Ok(7));
        assert_eq!(w.wait_size(7, 103, 28), Ok(()));

        // The tabs were counted by earlier waits' messages: a later wait for fewer tabs answers at once.
        let (mut w, _tx) = waiter(vec![
            Seen::Workspace(vec![1], 1),
            Seen::Workspace(vec![1], 2),
            Seen::Workspace(vec![1], 3),
        ]);
        assert_eq!(w.wait_terminal(), Ok(1));
        assert_eq!(w.wait_tabs(2), Ok(()));
        assert_eq!(w.wait_tabs(3), Ok(()));

        // The tab count arrives over several messages while the wait is in progress.
        let (tx, rx) = mpsc::channel();
        let mut w = Waiter::new(rx, Duration::from_secs(5));
        let feeder = thread::spawn(move || {
            for n in 1..=4 {
                tx.send(Seen::Workspace(vec![1], n)).unwrap();
                thread::sleep(Duration::from_millis(5));
            }
        });
        assert_eq!(w.wait_tabs(4), Ok(()));
        feeder.join().unwrap();

        // The server closes mid-wait: a typed error at once, not the timeout.
        let (mut w, tx) = waiter(vec![Seen::Workspace(vec![1], 1)]);
        drop(tx);
        assert_eq!(w.wait_tabs(2), Err(WaitError::Closed("the tabs")));
        // A wait the state already answers still succeeds after the close.
        assert_eq!(w.wait_tabs(1), Ok(()));

        // Nothing arrives: the timeout, typed.
        let (mut w, _tx) = waiter(vec![]);
        assert_eq!(w.wait_size(1, 2, 3), Err(WaitError::TimedOut("the resize")));
    }

    const SENTINEL: &str = "JETTY-DRAINBENCH-DONE";

    /// The run fails, typed, when the line never shows: other output, a screen of the wrong terminal, and an
    /// alternate screen without the line do not count.
    #[test]
    fn drain_fails_when_the_sentinel_never_shows() {
        let (mut w, _tx) = waiter(vec![
            update(1, 40, 3, &[(0, "lots of output"), (1, "more")], false),
            // The sentinel on another terminal's screen is not this terminal's.
            update(2, 40, 3, &[(2, SENTINEL)], false),
            // An alternate screen without it.
            update(1, 40, 3, &[(0, "editor")], true),
        ]);
        assert_eq!(
            w.wait_sentinel(1, SENTINEL),
            Err(WaitError::SentinelMissing(SENTINEL.into(), SHORT))
        );
    }

    #[test]
    fn the_sentinel_is_found_on_the_screen() {
        // Plain.
        let (mut w, _tx) = waiter(vec![update(1, 40, 3, &[(0, "x"), (2, SENTINEL)], false)]);
        assert_eq!(w.wait_sentinel(1, SENTINEL), Ok(()));

        // A narrow grid wraps it across rows.
        let (mut w, _tx) = waiter(vec![update(
            1,
            8,
            4,
            &[
                (0, "output"),
                (1, "JETTY-DR"),
                (2, "AINBENCH"),
                (3, "-DONE"),
            ],
            false,
        )]);
        assert_eq!(w.wait_sentinel(1, SENTINEL), Ok(()));

        // A workload that ends in the alternate screen: the line was printed there, and the update shows it.
        let (mut w, _tx) = waiter(vec![update(1, 40, 3, &[(1, SENTINEL)], true)]);
        assert_eq!(w.wait_sentinel(1, SENTINEL), Ok(()));

        // Partial updates build up the screen: the line arrives in a later update that changes one row.
        let mut part = TermUpdate::default();
        part.term = TerminalId::from(1);
        part.cols = 40;
        part.rows = 3;
        part.changed = vec![row(2, SENTINEL)];
        let (mut w, _tx) = waiter(vec![
            update(1, 40, 3, &[(0, "output")], false),
            Seen::Update(Box::new(part)),
        ]);
        assert_eq!(w.wait_sentinel(1, SENTINEL), Ok(()));
    }
}
