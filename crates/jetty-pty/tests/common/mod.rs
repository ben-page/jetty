//! Helpers shared by the real-PTY integration tests.
#![allow(clippy::expect_used, dead_code)]

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, Sender, unbounded};
use jetty_core::TerminalId;
use jetty_protocol::{Pos, PosRange};
use jetty_pty::{PtySpawner, SpawnSpec, TerminalIo, TerminalSink, TerminalSpawner};
use jetty_term::TermEvent;

pub const ID: u64 = 7;

pub struct TestSink {
    pub damaged: AtomicUsize,
    /// When each damage signal arrived (the flood-paste progress trace).
    pub stamps: Mutex<Vec<Instant>>,
    pub exited_tx: Sender<Option<i32>>,
    pub events_tx: Sender<Vec<TermEvent>>,
}

impl TestSink {
    /// A sink plus the receivers for its exit and event notifications.
    pub fn new() -> (Arc<Self>, Receiver<Option<i32>>, Receiver<Vec<TermEvent>>) {
        let (exited_tx, exited) = unbounded();
        let (events_tx, events) = unbounded();
        let sink = Arc::new(Self {
            damaged: AtomicUsize::new(0),
            stamps: Mutex::new(Vec::new()),
            exited_tx,
            events_tx,
        });
        (sink, exited, events)
    }
}

impl TerminalSink for TestSink {
    fn damaged(&self, t: TerminalId) {
        assert_eq!(t.get(), ID);
        self.damaged.fetch_add(1, Ordering::SeqCst);
        self.stamps.lock().expect("stamps").push(Instant::now());
    }
    fn events(&self, _t: TerminalId, ev: Vec<TermEvent>) {
        assert!(!matches!(ev.as_slice(), []), "sink got empty events");
        let _ = self.events_tx.send(ev);
    }
    fn exited(&self, _t: TerminalId, code: Option<i32>) {
        let _ = self.exited_tx.send(code);
    }
}

pub struct Harness {
    pub io: Box<dyn TerminalIo>,
    pub sink: Arc<TestSink>,
    pub exited: Receiver<Option<i32>>,
    pub events: Receiver<Vec<TermEvent>>,
}

pub fn start(shell: &[&str]) -> Harness {
    start_sized(shell, 80, 24)
}

pub fn start_sized(shell: &[&str], cols: u16, rows: u16) -> Harness {
    start_spec(SpawnSpec {
        shell: shell.iter().map(|s| (*s).to_string()).collect(),
        cols,
        rows,
        scrollback: 1000,
        ..SpawnSpec::default()
    })
}

pub fn start_spec(spec: SpawnSpec) -> Harness {
    let (sink, exited, events) = TestSink::new();
    let io = PtySpawner
        .spawn(TerminalId::from(ID), spec, sink.clone())
        .expect("spawn");
    Harness {
        io,
        sink,
        exited,
        events,
    }
}

pub fn screen(io: &dyn TerminalIo) -> String {
    viewport_text(&io.state().lock())
}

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

pub fn wait_until(what: &str, timeout: Duration, mut cond: impl FnMut() -> bool) {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if cond() {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("timed out waiting for {what}");
}
