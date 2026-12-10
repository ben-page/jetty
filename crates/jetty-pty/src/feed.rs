//! One batch of PTY output: read, parse, route events, signal damage.
//!
//! Split from the reader thread's loop (`io`) so the batch contract can be
//! tested with a scripted [`Source`] instead of a real PTY.

use std::io;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use crossbeam_channel::Sender;
use jetty_core::TerminalId;
use jetty_platform::poll_readable;
use jetty_term::{TermEvent, TermState};
use parking_lot::Mutex;

use crate::TerminalSink;

/// Most bytes read (and parsed) per batch, that is per damage signal.
pub(crate) const BATCH: usize = 1024 * 1024;
/// Most terminal-generated reply bytes (DA/DSR answers) queued for the PTY.
/// Further replies are dropped; user input is never dropped.
pub(crate) const MAX_PENDING_REPLY_BYTES: usize = 64 * 1024;

/// What the writer thread sends to the PTY.
pub(crate) enum WriterMsg {
    /// User input; never dropped.
    Input(Vec<u8>),
    /// A reply to a terminal query; counted in `pending_reply`.
    Reply(Vec<u8>),
}

/// Where the reader gets PTY output.
pub(crate) trait Source {
    /// One read. Called only when output is readable: the first read of a
    /// batch follows the reader's poll, later ones a [`ready`](Self::ready)
    /// that returned true, so it does not block.
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize>;
    /// More output can be read now without blocking.
    fn ready(&mut self) -> bool;
}

/// The PTY master, read without `O_NONBLOCK` (R3): readiness comes from a
/// zero-timeout poll.
pub(crate) struct PtySource<'a>(pub(crate) &'a std::fs::File);

impl Source for PtySource<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        io::Read::read(&mut &*self.0, buf)
    }

    fn ready(&mut self) -> bool {
        matches!(poll_readable(self.0, Some(Duration::ZERO)), Ok(true))
    }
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

impl Feeder {
    /// One batch (R52): read once (`src` is readable) and parse that read
    /// under the state lock; read and parse again while more is immediately
    /// available, up to [`BATCH`] bytes. Then route the batch's events and
    /// signal damage once.
    ///
    /// Parsing each read at once lets the program refill the PTY while we
    /// parse; reading everything first left the parser idle while the reader
    /// paced itself to the kernel's PTY delivery (Plan A gate diagnosis).
    /// The lock is taken per read, so a session snapshot can come in between.
    pub(crate) fn batch(
        &self,
        src: &mut impl Source,
        buf: &mut [u8],
        events: &mut Vec<TermEvent>,
    ) -> Batch {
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
                Err(e) => {
                    // EIO is the normal "slave closed" signal on Linux.
                    tracing::debug!(terminal = self.id.get(), error = %e, "pty read ended");
                    out.eof = true;
                    break;
                }
            };
            out.bytes += n;
            let mut s = self.state.lock();
            s.feed(&buf[..n], Instant::now(), events);
            out.deadline = s.sync_deadline();
        }
        if out.bytes > 0 {
            self.route(events);
            self.sink.damaged(self.id);
        }
        out
    }

    /// Sends query replies to the writer and everything else to the sink.
    fn route(&self, events: &mut Vec<TermEvent>) {
        let mut others: Vec<TermEvent> = Vec::new();
        for ev in events.drain(..) {
            match ev {
                TermEvent::PtyWrite(b) => self.queue_reply(b),
                other => others.push(other),
            }
        }
        if !others.is_empty() {
            self.sink.events(self.id, others);
        }
    }

    /// Queues a terminal reply for the writer unless too many are pending (a
    /// program flooding queries without reading stdin would otherwise grow
    /// memory without bound).
    fn queue_reply(&self, bytes: Vec<u8>) {
        if self.pending_reply.load(Ordering::Relaxed) + bytes.len() > MAX_PENDING_REPLY_BYTES {
            tracing::debug!(
                terminal = self.id.get(),
                "dropping terminal reply: queue full"
            );
            return;
        }
        self.pending_reply.fetch_add(bytes.len(), Ordering::Relaxed);
        let len = bytes.len();
        if self.writer_tx.send(WriterMsg::Reply(bytes)).is_err() {
            self.pending_reply.fetch_sub(len, Ordering::Relaxed);
        }
    }
}

#[cfg(test)]
#[allow(clippy::expect_used)] // test code may expect on channel and thread results
mod tests {
    use std::collections::VecDeque;

    use crossbeam_channel::{Receiver, unbounded};

    use jetty_protocol::{Pos, PosRange};

    use super::*;

    /// The text of the whole viewport, rows joined by newlines.
    fn viewport_text(state: &jetty_term::TermState) -> String {
        let mut starts = Vec::new();
        state.row_starts(&mut starts);
        let (Some(first), Some(last)) = (starts.first(), starts.last()) else {
            return String::new();
        };
        let range = PosRange::new(*first, Pos::new(last.screen, last.line, u32::MAX));
        let mut out = String::new();
        let read = state.text_chunk(range, false, usize::MAX, &mut out);
        assert_eq!(read, Ok(jetty_term::Chunk::Done(())));
        out
    }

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

    /// Plays back chunks: each read returns the next chunk (`Ok(0)` once
    /// they run out, if `eof`), and `ready` says whether one is left.
    /// Every read first checks that the state is not locked across reads
    /// and, for short plain-text scripts (`check`), that every earlier chunk
    /// is already on screen, i.e. was parsed before this read.
    struct Script {
        chunks: VecDeque<Vec<u8>>,
        eof: bool,
        reads: usize,
        state: Arc<Mutex<TermState>>,
        check: bool,
        fed: String,
    }

    impl Source for Script {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let s = self.state.try_lock().expect("state unlocked between reads");
            let screen = viewport_text(&s);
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
                None if self.eof => Ok(0),
                None => panic!("read would block"),
            }
        }

        fn ready(&mut self) -> bool {
            !self.chunks.is_empty() || self.eof
        }
    }

    struct Fixture {
        feeder: Feeder,
        sink: Arc<CountingSink>,
        replies: Receiver<WriterMsg>,
        buf: Vec<u8>,
        events: Vec<TermEvent>,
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
            events: Vec::new(),
        }
    }

    impl Fixture {
        fn script(&self, chunks: &[&[u8]], eof: bool) -> Script {
            let plain = chunks
                .iter()
                .flat_map(|c| c.iter())
                .all(|&b| b == b' ' || b.is_ascii_graphic());
            let short = chunks.iter().map(|c| c.len()).sum::<usize>() < 80;
            Script {
                chunks: chunks.iter().map(|c| c.to_vec()).collect(),
                eof,
                reads: 0,
                state: Arc::clone(&self.feeder.state),
                check: plain && short,
                fed: String::new(),
            }
        }

        fn batch(&mut self, src: &mut Script) -> Batch {
            self.feeder.batch(src, &mut self.buf, &mut self.events)
        }

        fn screen(&self) -> String {
            viewport_text(&self.feeder.state.lock())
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
}
