//! The reader's loop: wait for output, the child's exit or the pending
//! synchronized-update deadline; read, parse, route events, signal damage.
//!
//! It runs against a [`Source`], so the loop and the batch contract are
//! tested with a scripted source and a time the test controls instead of a
//! real PTY and clock. `io` owns the descriptors, the threads and the child.

use std::io;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use crossbeam_channel::Sender;
use jetty_core::TerminalId;
use jetty_term::{EventBatch, TermEvent, TermState};
use parking_lot::Mutex;

use crate::TerminalSink;

/// Most bytes read (and parsed) per batch, that is per damage signal.
pub(crate) const BATCH: usize = 1024 * 1024;
/// Most output drained after the child has exited (a background job may keep
/// the PTY open and flooding).
pub(crate) const EXIT_DRAIN_LIMIT: usize = 4 * BATCH;
/// Most terminal-generated reply bytes (DA/DSR answers) queued for the PTY.
/// A batch's replies are queued whole as one message or dropped whole; user
/// input is never dropped.
pub(crate) const MAX_PENDING_REPLY_BYTES: usize = 64 * 1024;

/// What the writer thread sends to the PTY.
pub(crate) enum WriterMsg {
    /// User input; never dropped.
    Input(Vec<u8>),
    /// The replies of one batch to terminal queries; counted in `pending_reply`.
    Reply(Vec<u8>),
}

/// What a [`Source::wait`] saw.
#[derive(Debug)]
pub(crate) enum Wait {
    /// Output is readable (or the PTY hung up: a read reports it), the child
    /// has exited, or both. At least one is true.
    Ready { pty: bool, child: bool },
    /// The timeout passed with neither.
    TimedOut,
    /// The wait itself failed (an interrupted wait is retried, not this).
    Failed(io::Error),
}

/// Why [`Feeder::run`] returned.
#[derive(Debug)]
pub(crate) enum End {
    /// The stream ended (EOF, or EIO once the slave closed).
    Eof,
    /// The child exited and its remaining output was drained, up to
    /// [`EXIT_DRAIN_LIMIT`].
    ChildExited,
    /// The wait failed; the child may still be running.
    WaitFailed(io::Error),
}

/// Where the reader gets PTY output, the child's exit and the time.
pub(crate) trait Source {
    /// One read. Called only when output is readable: the first read of a
    /// batch follows a [`wait`](Self::wait) that saw output, later ones a
    /// [`ready`](Self::ready) that returned true. It never blocks: the PTY is
    /// non-blocking, so a read after a raced readiness reports `WouldBlock`,
    /// which ends the batch (not the stream).
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize>;
    /// More output can be read now without blocking.
    fn ready(&mut self) -> bool;
    /// Waits until output is readable or the child has exited, or `timeout`
    /// passes (`None` waits without a timeout). An interrupted wait is
    /// retried with the time that remains.
    fn wait(&mut self, timeout: Option<Duration>) -> Wait;
    /// The time now, given to the terminal with every parse and used for the
    /// wait's timeout.
    fn now(&self) -> Instant;
    /// Once the child has exited and the PTY reads empty: waits briefly for
    /// late output (the kernel moves PTY data to the master asynchronously)
    /// and says whether some came.
    fn recheck(&mut self) -> bool;
}

/// What one batch did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Batch {
    /// Bytes read and parsed.
    pub(crate) bytes: usize,
    /// The stream ended (EOF, or EIO once the slave closed).
    pub(crate) eof: bool,
    /// The pending synchronized-update deadline after the last parse; only
    /// meaningful when `bytes > 0`.
    pub(crate) deadline: Option<Instant>,
}

/// The emulator side of a reader: parses output and tells the sink.
pub(crate) struct Feeder {
    pub(crate) id: TerminalId,
    pub(crate) state: Arc<Mutex<TermState>>,
    pub(crate) sink: Arc<dyn TerminalSink>,
    pub(crate) writer_tx: Sender<WriterMsg>,
    pub(crate) pending_reply: Arc<AtomicUsize>,
}

/// What the reader does once the child has been seen to exit.
enum AfterExit {
    /// Read another batch.
    Drain,
    /// Stop reading; the exit is reported.
    Finish,
}

/// Decides whether to keep reading after the child exited. `recheck` waits
/// briefly for late output and is asked only when the PTY reads empty.
fn after_exit(pty_ready: bool, drained: usize, recheck: impl FnOnce() -> bool) -> AfterExit {
    if drained >= EXIT_DRAIN_LIMIT {
        return AfterExit::Finish;
    }
    if pty_ready || recheck() {
        AfterExit::Drain
    } else {
        AfterExit::Finish
    }
}

impl Feeder {
    /// The reader's loop: reads batches until the stream ends, the child has
    /// exited and its output is drained, or a wait fails. Never writes to the
    /// PTY itself.
    ///
    /// The wait lasts no longer than the pending synchronized-update deadline,
    /// and without a timeout when none is pending. The terminal ends an
    /// overdue update itself when output is parsed, so steady output needs no
    /// timeout; when the wait times out the reader ends the update and
    /// signals damage once, so an idle program's held frame is shown.
    pub(crate) fn run(&self, src: &mut impl Source) -> End {
        let mut buf = vec![0u8; BATCH];
        let mut events = EventBatch::new();
        // Pending synchronized-update deadline, read under the same lock that fed.
        let mut deadline: Option<Instant> = self.state.lock().sync_deadline();
        // Output still drained after the child has been seen to exit.
        let mut drained = 0usize;
        loop {
            let timeout = deadline.map(|d| d.saturating_duration_since(src.now()));
            let (pty, child) = match src.wait(timeout) {
                Wait::Ready { pty, child } => (pty, child),
                Wait::TimedOut => {
                    {
                        let mut s = self.state.lock();
                        s.flush_sync();
                        deadline = s.sync_deadline();
                    }
                    self.sink.damaged(self.id);
                    continue;
                }
                Wait::Failed(e) => return End::WaitFailed(e),
            };
            if child {
                let next = after_exit(pty, drained, || src.recheck());
                if matches!(next, AfterExit::Finish) {
                    return End::ChildExited;
                }
            }
            let batch = self.batch(src, &mut buf, &mut events);
            if child {
                drained += batch.bytes;
            }
            if batch.bytes > 0 {
                deadline = batch.deadline;
            }
            if batch.eof {
                return End::Eof;
            }
        }
    }

    /// One batch (R52): read once (`src` is readable) and parse that read
    /// under the state lock; read and parse again while more is immediately
    /// available, up to [`BATCH`] bytes. Then route the batch's events and
    /// replies and signal damage once.
    ///
    /// `events` is cleared first, and every read of the batch is fed into it,
    /// so its bounds hold for the whole batch whatever the reads.
    ///
    /// Parsing each read at once lets the program refill the PTY while we
    /// parse; reading everything first left the parser idle while the reader
    /// paced itself to the kernel's PTY delivery (Plan A gate diagnosis).
    /// The lock is taken per read, so a session snapshot can come in between.
    fn batch(&self, src: &mut impl Source, buf: &mut [u8], events: &mut EventBatch) -> Batch {
        events.clear();
        let mut out = Batch {
            bytes: 0,
            eof: false,
            deadline: None,
        };
        while out.bytes < BATCH {
            if out.bytes > 0 && !src.ready() {
                break;
            }
            let want = buf.len().min(BATCH - out.bytes);
            let n = match src.read(&mut buf[..want]) {
                Ok(0) => {
                    out.eof = true;
                    break;
                }
                Ok(n) => n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                // The readiness raced: nothing to read after all. Back to waiting.
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) => {
                    // EIO is the normal "slave closed" signal on Linux.
                    tracing::debug!(terminal = self.id.get(), error = %e, "pty read ended");
                    out.eof = true;
                    break;
                }
            };
            out.bytes += n;
            let mut s = self.state.lock();
            s.feed(&buf[..n], src.now(), events);
            out.deadline = s.sync_deadline();
        }
        if out.bytes > 0 {
            self.route(events);
            self.sink.damaged(self.id);
        }
        out
    }

    /// Sends the batch's replies to the writer as one message and its events
    /// to the sink, and logs once what the bounds dropped. The count includes
    /// a bell, title or working directory replaced by a later one of its kind,
    /// and a status report a later one supersedes ([`EventBatch::dropped`]).
    fn route(&self, batch: &mut EventBatch) {
        let queue_full = !batch.replies().is_empty() && !self.queue_replies(batch.replies());
        let events: Vec<TermEvent> = batch.drain_events().collect();
        if !events.is_empty() {
            self.sink.events(self.id, events);
        }
        if batch.dropped() > 0 || queue_full {
            tracing::debug!(
                terminal = self.id.get(),
                dropped = batch.dropped(),
                queue_full,
                "dropped terminal events or replies over their bounds \
                 (a bell, title, working directory or status report replaced by a later one counts)"
            );
        }
    }

    /// Queues a batch's reply bytes for the writer unless they would take the
    /// pending replies past [`MAX_PENDING_REPLY_BYTES`] (a program flooding
    /// queries without reading stdin would otherwise grow memory without
    /// bound). Whole or not at all, so no reply is cut. `false` when dropped.
    fn queue_replies(&self, bytes: &[u8]) -> bool {
        let len = bytes.len();
        if self.pending_reply.load(Ordering::Relaxed) + len > MAX_PENDING_REPLY_BYTES {
            return false;
        }
        self.pending_reply.fetch_add(len, Ordering::Relaxed);
        if self
            .writer_tx
            .send(WriterMsg::Reply(bytes.to_vec()))
            .is_err()
        {
            self.pending_reply.fetch_sub(len, Ordering::Relaxed);
        }
        true
    }
}

#[cfg(test)]
#[allow(clippy::expect_used)] // test code may expect on channel and thread results
mod tests {
    use std::collections::VecDeque;

    use crossbeam_channel::{Receiver, unbounded};

    use jetty_term::DamageKind;

    use super::*;

    #[derive(Default)]
    struct CountingSink {
        damaged: AtomicUsize,
        events: Mutex<Vec<TermEvent>>,
    }

    impl TerminalSink for CountingSink {
        fn damaged(&self, _t: TerminalId) {
            self.damaged.fetch_add(1, Ordering::SeqCst);
        }
        fn events(&self, _t: TerminalId, ev: Vec<TermEvent>) {
            self.events.lock().extend(ev);
        }
        fn exited(&self, _t: TerminalId, _code: Option<i32>) {}
    }

    /// What the scripted wait answers; output is queued for the reads.
    enum Answer {
        /// Output is readable.
        Output(&'static [u8]),
        /// The child exited; this output (if any) is still readable.
        Exited(&'static [u8]),
        /// The timeout passed.
        TimedOut,
        /// The stream ends: the PTY is readable and reads 0.
        End,
        /// Output looks readable, but the read would block (a raced readiness).
        Spurious,
        /// The wait itself failed.
        Failed,
    }

    /// One scripted wait: it returns at `start + at` with `answer`.
    struct Step {
        at: Duration,
        answer: Answer,
        /// Before answering, a session takes the damage at the new time, as
        /// the server's snapshot does between the reader's waits.
        session_takes: bool,
    }

    fn step(at_ms: u64, answer: Answer) -> Step {
        Step {
            at: Duration::from_millis(at_ms),
            answer,
            session_takes: false,
        }
    }

    /// Plays back chunks: each read returns the next chunk (`Ok(0)` once
    /// they run out, if `eof`), and `ready` says whether one is left.
    /// Every read first checks that the state is not locked across reads
    /// and, for short plain-text scripts (`check`), that every earlier chunk
    /// is already on screen, i.e. was parsed before this read.
    ///
    /// Each wait records its timeout, moves the time to the next step's and
    /// answers it; a wait past the last step panics, so a loop that spins
    /// fails. The time is a value the test controls.
    struct Script {
        chunks: VecDeque<Vec<u8>>,
        /// Reads that report `WouldBlock` once the chunks run out, before any EOF.
        would_block: usize,
        eof: bool,
        reads: usize,
        state: Arc<Mutex<TermState>>,
        check: bool,
        fed: String,
        steps: VecDeque<Step>,
        start: Instant,
        now: Instant,
        timeouts: Vec<Option<Duration>>,
        rechecks: usize,
    }

    impl Source for Script {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let s = self.state.try_lock().expect("state unlocked between reads");
            let screen = s.viewport_text();
            assert!(
                !self.check || screen.contains(self.fed.trim_end()),
                "read {} before {:?} was parsed; screen {screen:?}",
                self.reads,
                self.fed
            );
            drop(s);
            self.reads += 1;
            match self.chunks.pop_front() {
                Some(mut c) => {
                    // A short read when `buf` is smaller; the rest stays queued.
                    let n = c.len().min(buf.len());
                    let rest = c.split_off(n);
                    if !rest.is_empty() {
                        self.chunks.push_front(rest);
                    }
                    buf[..n].copy_from_slice(&c);
                    self.fed.push_str(&String::from_utf8_lossy(&c));
                    Ok(n)
                }
                None if self.would_block > 0 => {
                    self.would_block -= 1;
                    Err(io::ErrorKind::WouldBlock.into())
                }
                None if self.eof => Ok(0),
                None => panic!("read would block"),
            }
        }

        fn ready(&mut self) -> bool {
            !self.chunks.is_empty() || self.would_block > 0 || self.eof
        }

        fn wait(&mut self, timeout: Option<Duration>) -> Wait {
            assert!(
                self.state.try_lock().is_some(),
                "state unlocked while waiting"
            );
            self.timeouts.push(timeout);
            let step = self
                .steps
                .pop_front()
                .unwrap_or_else(|| panic!("wait {} was not scripted", self.timeouts.len()));
            self.now = self.start + step.at;
            if step.session_takes {
                let _ = self.state.lock().take_damage(self.now, &mut Vec::new());
            }
            match step.answer {
                Answer::Output(b) => {
                    self.chunks.push_back(b.to_vec());
                    Wait::Ready {
                        pty: true,
                        child: false,
                    }
                }
                Answer::Exited(b) => {
                    if !b.is_empty() {
                        self.chunks.push_back(b.to_vec());
                    }
                    Wait::Ready {
                        pty: !b.is_empty(),
                        child: true,
                    }
                }
                Answer::TimedOut => Wait::TimedOut,
                Answer::End => {
                    self.eof = true;
                    Wait::Ready {
                        pty: true,
                        child: false,
                    }
                }
                Answer::Spurious => {
                    self.would_block += 1;
                    Wait::Ready {
                        pty: true,
                        child: false,
                    }
                }
                Answer::Failed => Wait::Failed(io::Error::other("scripted wait failure")),
            }
        }

        fn now(&self) -> Instant {
            self.now
        }

        fn recheck(&mut self) -> bool {
            self.rechecks += 1;
            false
        }
    }

    struct Fixture {
        feeder: Feeder,
        sink: Arc<CountingSink>,
        replies: Receiver<WriterMsg>,
        buf: Vec<u8>,
        events: EventBatch,
    }

    fn fixture() -> Fixture {
        let sink = Arc::new(CountingSink::default());
        let (writer_tx, replies) = unbounded();
        Fixture {
            feeder: Feeder {
                id: TerminalId::from(1),
                state: Arc::new(Mutex::new(TermState::new(80, 24, 100))),
                sink: Arc::clone(&sink) as Arc<dyn TerminalSink>,
                writer_tx,
                pending_reply: Arc::new(AtomicUsize::new(0)),
            },
            sink,
            replies,
            buf: vec![0; BATCH],
            events: EventBatch::new(),
        }
    }

    impl Fixture {
        fn script(&self, chunks: &[&[u8]], eof: bool) -> Script {
            let plain = chunks
                .iter()
                .flat_map(|c| c.iter())
                .all(|&b| b == b' ' || b.is_ascii_graphic());
            let short = chunks.iter().map(|c| c.len()).sum::<usize>() < 80;
            let start = Instant::now();
            Script {
                chunks: chunks.iter().map(|c| c.to_vec()).collect(),
                would_block: 0,
                eof,
                reads: 0,
                state: Arc::clone(&self.feeder.state),
                check: plain && short,
                fed: String::new(),
                steps: VecDeque::new(),
                start,
                now: start,
                timeouts: Vec::new(),
                rechecks: 0,
            }
        }

        /// A script for the reader's loop: nothing is readable until a wait
        /// answers.
        fn waits(&self, steps: Vec<Step>) -> Script {
            let mut src = self.script(&[], false);
            src.check = false;
            src.steps = steps.into();
            src
        }

        fn batch(&mut self, src: &mut Script) -> Batch {
            self.feeder.batch(src, &mut self.buf, &mut self.events)
        }

        fn run(&self, src: &mut Script) -> End {
            self.feeder.run(src)
        }

        fn damaged(&self) -> usize {
            self.sink.damaged.load(Ordering::SeqCst)
        }

        /// What a session's damage take at `at` reports.
        fn take(&self, at: Instant) -> DamageKind {
            self.feeder.state.lock().take_damage(at, &mut Vec::new())
        }

        fn screen(&self) -> String {
            self.feeder.state.lock().viewport_text()
        }
    }

    #[test]
    fn each_read_is_parsed_before_the_next_and_damage_is_signalled_once() {
        let mut f = fixture();
        let mut src = f.script(&[b"one ", b"two ", b"three"], false);
        let b = f.batch(&mut src);
        assert_eq!(src.reads, 3);
        assert_eq!(b.bytes, 13);
        assert!(!b.eof);
        assert!(f.screen().starts_with("one two three"), "{}", f.screen());
        assert_eq!(f.sink.damaged.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn events_and_replies_from_every_read_are_routed_once_per_batch() {
        let mut f = fixture();
        // A title in the first read, a cursor-position query in the second.
        let mut src = f.script(&[b"\x1b]2;hi\x07a", b"b\x1b[6n"], false);
        f.batch(&mut src);
        assert_eq!(*f.sink.events.lock(), vec![TermEvent::Title("hi".into())]);
        match f.replies.try_recv() {
            Ok(WriterMsg::Reply(r)) => assert_eq!(r, b"\x1b[1;3R"),
            _ => panic!("expected one DSR reply"),
        }
        assert!(f.replies.try_recv().is_err());
        assert_eq!(f.sink.damaged.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn a_batch_ends_when_nothing_more_is_ready() {
        let mut f = fixture();
        let mut src = f.script(&[b"a"], false);
        assert_eq!(f.batch(&mut src).bytes, 1);
        src.chunks.push_back(b"b".to_vec());
        assert_eq!(f.batch(&mut src).bytes, 1);
        assert_eq!(f.sink.damaged.load(Ordering::SeqCst), 2);
        assert!(f.screen().starts_with("ab"), "{}", f.screen());
    }

    #[test]
    fn a_batch_ends_at_the_byte_budget() {
        let mut f = fixture();
        let chunk = vec![b'x'; BATCH / 2 + 1];
        let mut src = f.script(&[&chunk, &chunk, &chunk], false);
        let b = f.batch(&mut src);
        assert_eq!(b.bytes, BATCH, "a batch never exceeds the budget");
        assert_eq!(f.batch(&mut src).bytes, 3 * chunk.len() - BATCH);
        assert_eq!(f.sink.damaged.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn eof_ends_the_batch_after_parsing_what_came_before() {
        let mut f = fixture();
        let mut src = f.script(&[b"bye"], true);
        let b = f.batch(&mut src);
        assert_eq!((b.bytes, b.eof), (3, true));
        assert!(f.screen().starts_with("bye"));
        assert_eq!(f.sink.damaged.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn a_read_that_would_block_ends_the_batch_but_not_the_stream() {
        let mut f = fixture();
        // EOF is scripted after the read that would block, which ends the batch first.
        let mut src = f.script(&[b"a"], true);
        src.would_block = 1;
        let b = f.batch(&mut src);
        assert_eq!((b.bytes, b.eof), (1, false));
        assert_eq!(src.reads, 2);
        assert!(f.screen().starts_with('a'), "{}", f.screen());
        assert_eq!(f.damaged(), 1);
    }

    #[test]
    fn a_raced_readiness_goes_back_to_waiting() {
        let f = fixture();
        let mut src = f.waits(vec![
            step(0, Answer::Spurious),
            step(10, Answer::Output(b"data")),
            step(20, Answer::End),
        ]);
        assert!(matches!(f.run(&mut src), End::Eof));
        assert_eq!(src.reads, 3, "the read that would block, the data, the EOF");
        assert_eq!(src.timeouts.len(), 3);
        assert!(f.screen().starts_with("data"), "{}", f.screen());
        assert_eq!(f.damaged(), 1, "the empty batch signals nothing");
    }

    #[test]
    fn eof_with_nothing_read_signals_nothing() {
        let mut f = fixture();
        let mut src = f.script(&[], true);
        let b = f.batch(&mut src);
        assert_eq!((b.bytes, b.eof), (0, true));
        assert_eq!(f.sink.damaged.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn the_sync_deadline_comes_from_the_last_parse() {
        let mut f = fixture();
        // Begin a synchronized update (mode 2026) in the second read.
        let mut src = f.script(&[b"a", b"\x1b[?2026h"], false);
        let b = f.batch(&mut src);
        assert!(b.deadline.is_some());
    }

    const BEGIN: &[u8] = b"\x1b[?2026h";
    const SECOND: Duration = Duration::from_secs(1);

    #[test]
    fn a_wait_that_times_out_releases_the_update_and_signals_damage() {
        let f = fixture();
        let mut src = f.waits(vec![
            step(0, Answer::Output(b"\x1b[?2026hheld")),
            step(1000, Answer::TimedOut),
            step(1000, Answer::End),
        ]);
        assert!(matches!(f.run(&mut src), End::Eof));
        assert_eq!(f.damaged(), 2, "one for the batch, one for the timeout");
        assert_eq!(src.timeouts, vec![None, Some(SECOND), None]);
        assert_eq!(f.feeder.state.lock().sync_deadline(), None);
        // A take before the old deadline shows the frame: the hold was released.
        assert_ne!(f.take(src.start), DamageKind::None);
    }

    #[test]
    fn steady_output_past_the_deadline_is_released_without_a_timeout() {
        let f = fixture();
        let mut src = f.waits(vec![
            step(0, Answer::Output(b"\x1b[?2026hframe")),
            step(600, Answer::Output(b" more")),
            step(1200, Answer::Output(b" more")),
            step(1800, Answer::End),
        ]);
        assert!(matches!(f.run(&mut src), End::Eof));
        assert_eq!(f.damaged(), 3, "one per batch, no timeout");
        assert_eq!(
            src.timeouts,
            vec![None, Some(SECOND), Some(Duration::from_millis(400)), None],
            "the batch at 1.2 s released the hold"
        );
        assert_eq!(f.feeder.state.lock().sync_deadline(), None);
        assert_ne!(f.take(src.start), DamageKind::None);
    }

    #[test]
    fn no_pending_update_means_a_wait_without_a_timeout() {
        let f = fixture();
        let mut src = f.waits(vec![
            step(0, Answer::Output(b"hello")),
            // An update that ends in the same output leaves nothing pending.
            step(10, Answer::Output(b"\x1b[?2026h world\x1b[?2026l")),
            step(5000, Answer::End),
        ]);
        assert!(matches!(f.run(&mut src), End::Eof));
        assert_eq!(src.timeouts, vec![None, None, None]);
        assert_eq!(f.damaged(), 2);
    }

    #[test]
    fn a_timeout_after_the_deadline_was_cleared_waits_without_a_timeout() {
        let f = fixture();
        let mut src = f.waits(vec![
            step(0, Answer::Output(b"\x1b[?2026hheld")),
            // A session's take past the deadline ends the hold before the
            // reader's wait times out.
            Step {
                session_takes: true,
                ..step(1000, Answer::TimedOut)
            },
            step(3000, Answer::End),
        ]);
        assert!(matches!(f.run(&mut src), End::Eof));
        assert_eq!(src.timeouts, vec![None, Some(SECOND), None]);
        assert_eq!(f.damaged(), 2);
    }

    #[test]
    fn a_deadline_already_past_at_the_first_wait_is_released_at_once() {
        let f = fixture();
        let mut src = f.waits(vec![step(5000, Answer::TimedOut), step(5000, Answer::End)]);
        // The update began 2 s before the reader's first wait: its deadline
        // passed a second ago.
        src.now = src.start + Duration::from_secs(2);
        f.feeder
            .state
            .lock()
            .feed(BEGIN, src.start, &mut EventBatch::new());
        assert!(matches!(f.run(&mut src), End::Eof));
        assert_eq!(src.timeouts, vec![Some(Duration::ZERO), None]);
        assert_eq!(f.damaged(), 1);
        assert_eq!(f.feeder.state.lock().sync_deadline(), None);
    }

    #[test]
    fn the_child_exiting_during_a_held_update_drains_and_ends() {
        let f = fixture();
        let mut src = f.waits(vec![
            step(0, Answer::Output(b"\x1b[?2026hheld")),
            step(100, Answer::Exited(b" last")),
            step(100, Answer::Exited(b"")),
        ]);
        assert!(matches!(f.run(&mut src), End::ChildExited));
        assert_eq!(src.timeouts.len(), 3);
        assert!(src.timeouts.iter().skip(1).all(Option::is_some));
        assert_eq!(src.rechecks, 1, "asked only once the PTY read empty");
        assert_eq!(f.damaged(), 2);
        assert!(f.screen().starts_with("held last"), "{}", f.screen());
    }

    #[test]
    fn output_after_the_exit_is_drained_across_batches_up_to_the_limit() {
        let f = fixture();
        // One batch per wait: each chunk is a whole batch.
        let full: &'static [u8] = vec![b'x'; BATCH].leak();
        let mut src = f.waits(vec![
            step(0, Answer::Output(b"before")),
            step(10, Answer::Exited(full)),
            step(10, Answer::Exited(full)),
            step(10, Answer::Exited(full)),
            step(10, Answer::Exited(full)),
            // The limit is reached: this output is never read.
            step(10, Answer::Exited(b"after")),
        ]);
        assert_eq!(EXIT_DRAIN_LIMIT, 4 * BATCH);
        assert!(matches!(f.run(&mut src), End::ChildExited));
        assert_eq!(src.reads, 1 + 4, "one read per batch, none past the limit");
        assert_eq!(src.chunks, [b"after".to_vec()]);
        assert_eq!(src.rechecks, 0, "readable output never asks for a recheck");
        assert_eq!(f.damaged(), 1 + 4);
    }

    #[test]
    fn exit_with_late_output_is_drained() {
        assert!(matches!(after_exit(false, 0, || true), AfterExit::Drain));
    }

    #[test]
    fn exit_without_output_finishes_after_recheck() {
        let mut asked = false;
        assert!(matches!(
            after_exit(false, 0, || {
                asked = true;
                false
            }),
            AfterExit::Finish
        ));
        assert!(asked);
    }

    #[test]
    fn drain_limit_wins_without_recheck() {
        assert!(matches!(
            after_exit(true, EXIT_DRAIN_LIMIT, || panic!("no recheck")),
            AfterExit::Finish
        ));
    }

    const DA1: &[u8] = b"\x1b[?62;22c";

    /// The writer's queue, oldest first, without writing it.
    fn queued(f: &Fixture) -> Vec<WriterMsg> {
        f.replies.try_iter().collect()
    }

    fn reply_bytes(msg: &WriterMsg) -> &[u8] {
        match msg {
            WriterMsg::Reply(r) => r,
            WriterMsg::Input(_) => panic!("expected a reply, got input"),
        }
    }

    #[test]
    fn a_megabyte_of_bells_reaches_the_sink_as_one_event() {
        let mut f = fixture();
        let bells = vec![0x07; BATCH];
        let mut src = f.script(&[&bells], false);
        assert_eq!(f.batch(&mut src).bytes, BATCH);
        let events = f.sink.events.lock();
        assert_eq!(
            (events.len(), events.first()),
            (1, Some(&TermEvent::Bell)),
            "events"
        );
        assert_eq!(f.events.dropped(), BATCH - 1);
    }

    #[test]
    fn bounds_span_the_reads_of_one_batch() {
        let mut f = fixture();
        let queries = b"\x1b[c".repeat(1000);
        let mut reads: Vec<&[u8]> = vec![b"\x07"; 4096];
        reads.extend(std::iter::repeat_n(b"\x1b]133;A\x07".as_slice(), 65));
        reads.extend([queries.as_slice(), queries.as_slice()]);
        let mut src = f.script(&reads, false);
        f.batch(&mut src);
        assert_eq!(src.reads, 4096 + 65 + 2, "one batch");
        let prompt = TermEvent::Shell(jetty_core::ShellMark {
            kind: jetty_core::MarkKind::PromptStart,
            nonce: None,
        });
        let mut want = vec![TermEvent::Bell];
        want.extend(std::iter::repeat_n(
            prompt,
            jetty_term::MAX_BATCH_SHELL_MARKS,
        ));
        assert_eq!(*f.sink.events.lock(), want);
        let msgs = queued(&f);
        assert_eq!(msgs.len(), 1, "one reply message per batch");
        assert_eq!(reply_bytes(&msgs[0]), DA1.repeat(1820));
        // The next batch starts with its own bounds.
        src.chunks.push_back(b"\x07".to_vec());
        f.batch(&mut src);
        assert_eq!(f.sink.events.lock().last(), Some(&TermEvent::Bell));
        assert_eq!(f.sink.events.lock().len(), want.len() + 1);
    }

    /// One batch of 2000 DA1 queries: 1820 answers (16380 bytes) fit its budget.
    fn query_flood(f: &mut Fixture) {
        let flood = b"\x1b[c".repeat(2000);
        let mut src = f.script(&[&flood], false);
        f.batch(&mut src);
    }

    #[test]
    fn a_query_flood_stays_under_the_pending_cap() {
        // Nothing drains the writer's channel, as when the program never reads its input.
        let mut f = fixture();
        for _ in 0..6 {
            query_flood(&mut f);
            let pending = f.feeder.pending_reply.load(Ordering::Relaxed);
            assert!(
                pending <= MAX_PENDING_REPLY_BYTES,
                "{pending} bytes pending"
            );
        }
        let msgs = queued(&f);
        assert_eq!(msgs.len(), MAX_PENDING_REPLY_BYTES / (1820 * DA1.len()));
        for msg in &msgs {
            assert_eq!(reply_bytes(msg), DA1.repeat(1820), "whole replies");
        }
        assert_eq!(
            f.feeder.pending_reply.load(Ordering::Relaxed),
            msgs.iter().map(|m| reply_bytes(m).len()).sum::<usize>()
        );
    }

    #[test]
    fn input_is_queued_while_replies_are_dropped() {
        let mut f = fixture();
        for _ in 0..5 {
            query_flood(&mut f);
        }
        let pending = f.feeder.pending_reply.load(Ordering::Relaxed);
        // User input goes on the writer's channel as `TerminalHandle::write` sends it.
        f.feeder
            .writer_tx
            .send(WriterMsg::Input(b"ls\r".to_vec()))
            .expect("the writer's channel is open");
        query_flood(&mut f);
        assert_eq!(
            f.feeder.pending_reply.load(Ordering::Relaxed),
            pending,
            "replies are dropped and input is not counted"
        );
        let msgs = queued(&f);
        assert_eq!(msgs.len(), 4 + 1);
        assert!(matches!(&msgs[4], WriterMsg::Input(b) if b == b"ls\r"));
        // Once the writer drains the queue, the next batch's replies are queued again.
        f.feeder.pending_reply.store(0, Ordering::Relaxed);
        query_flood(&mut f);
        assert_eq!(queued(&f).len(), 1);
    }

    #[test]
    fn a_notification_finished_by_the_last_byte_of_a_batch_is_delivered() {
        let mut f = fixture();
        let mut src = f.script(
            &[
                b"\x1b]99;i=1:d=0;T\x1b\\",
                b"\x1b]99;i=1:p=body;B\x1b",
                b"\\",
            ],
            false,
        );
        f.batch(&mut src);
        assert_eq!(src.reads, 3);
        let events = f.sink.events.lock();
        assert!(
            matches!(events.as_slice(), [TermEvent::Notification(n)] if n.body == "B"),
            "{events:?}"
        );
    }

    #[test]
    fn a_failed_wait_ends_the_loop_as_failed() {
        let f = fixture();
        let mut src = f.waits(vec![step(0, Answer::Failed)]);
        assert!(matches!(f.run(&mut src), End::WaitFailed(_)));
        assert_eq!(f.damaged(), 0);
    }

    #[test]
    fn a_failed_wait_during_a_held_update_ends_the_loop_as_failed() {
        let f = fixture();
        let mut src = f.waits(vec![
            step(0, Answer::Output(b"\x1b[?2026hheld")),
            step(10, Answer::Failed),
        ]);
        assert!(matches!(f.run(&mut src), End::WaitFailed(_)));
        assert_eq!(src.timeouts.len(), 2);
        // The reader does not release the update on its way out: the held content stays held
        // (a session's take shows nothing new) until its deadline passes or the terminal ends.
        assert!(f.feeder.state.lock().sync_deadline().is_some());
        assert_eq!(
            f.take(src.start + Duration::from_millis(10)),
            DamageKind::None
        );
        assert_eq!(f.damaged(), 1, "only the batch signalled damage");
    }
}
