//! Integration tests against real PTYs.
#![allow(clippy::expect_used)]

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, Sender, unbounded};
use jetty_core::TerminalId;
use jetty_pty::{PtySpawner, SpawnSpec, TerminalIo, TerminalSink, TerminalSpawner};
use jetty_term::TermEvent;

const ID: u64 = 7;

struct TestSink {
    damaged: AtomicUsize,
    exited_tx: Sender<Option<i32>>,
    events_tx: Sender<Vec<TermEvent>>,
}

impl TerminalSink for TestSink {
    fn damaged(&self, t: TerminalId) {
        assert_eq!(t.get(), ID);
        self.damaged.fetch_add(1, Ordering::SeqCst);
    }
    fn events(&self, _t: TerminalId, ev: Vec<TermEvent>) {
        assert!(!matches!(ev.as_slice(), []), "sink got empty events");
        let _ = self.events_tx.send(ev);
    }
    fn exited(&self, _t: TerminalId, code: Option<i32>) {
        let _ = self.exited_tx.send(code);
    }
}

struct Harness {
    io: Box<dyn TerminalIo>,
    sink: Arc<TestSink>,
    exited: Receiver<Option<i32>>,
    events: Receiver<Vec<TermEvent>>,
}

fn start(shell: &[&str]) -> Harness {
    start_sized(shell, 80, 24)
}

fn start_sized(shell: &[&str], cols: u16, rows: u16) -> Harness {
    let (exited_tx, exited) = unbounded();
    let (events_tx, events) = unbounded();
    let sink = Arc::new(TestSink {
        damaged: AtomicUsize::new(0),
        exited_tx,
        events_tx,
    });
    let spec = SpawnSpec {
        shell: shell.iter().map(|s| (*s).to_string()).collect(),
        cols,
        rows,
        scrollback: 1000,
        ..SpawnSpec::default()
    };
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

fn screen(io: &dyn TerminalIo) -> String {
    let s = io.state().lock();
    // Whole viewport: from the top row to the last, any column.
    s.text_between((0, 0), (23, 999), false)
}

fn wait_until(what: &str, timeout: Duration, mut cond: impl FnMut() -> bool) {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if cond() {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("timed out waiting for {what}");
}

#[test]
fn echo_output_reaches_state() {
    let h = start(&["sh", "-c", "printf hi"]);
    wait_until("row 0 to start with hi", Duration::from_secs(2), || {
        screen(&*h.io).starts_with("hi")
    });
}

#[test]
fn writer_delivers_input() {
    let h = start(&["sh", "-c", "stty -echo; read x; printf 'got:%s' \"$x\""]);
    h.io.write(b"ping\n".to_vec());
    wait_until("input echoed by program", Duration::from_secs(2), || {
        screen(&*h.io).contains("got:ping")
    });
}

#[test]
fn large_paste_into_flooding_program_does_not_deadlock() {
    // `yes` floods output and never reads stdin: a big paste fills the tty input buffer.
    // Writing input on the thread that drains PTY output would block it forever.
    let h = start(&["sh", "-c", "stty raw -echo; yes"]);
    wait_until("flood to start", Duration::from_secs(2), || {
        h.sink.damaged.load(Ordering::SeqCst) > 0
    });
    h.io.write(b"x\n".repeat(256 * 1024));
    std::thread::sleep(Duration::from_secs(2)); // let the input buffer fill
    let before = h.sink.damaged.load(Ordering::SeqCst);
    wait_until(
        "output to keep flowing after the paste",
        Duration::from_secs(3),
        || h.sink.damaged.load(Ordering::SeqCst) > before + 5,
    );
    h.io.kill();
}

#[test]
fn exit_reported_with_code() {
    let h = start(&["sh", "-c", "exit 3"]);
    let code = h
        .exited
        .recv_timeout(Duration::from_secs(3))
        .expect("exited");
    assert_eq!(code, Some(3));
    assert!(h.exited.recv_timeout(Duration::from_millis(200)).is_err());
}

#[test]
fn killed_by_signal_reports_none() {
    let h = start(&["sh", "-c", "sleep 30"]);
    std::thread::sleep(Duration::from_millis(100));
    h.io.kill();
    h.io.kill(); // idempotent
    let code = h
        .exited
        .recv_timeout(Duration::from_secs(3))
        .expect("exited");
    assert_eq!(code, None);
}

#[test]
fn foreground_is_shell_false_while_sleep_runs() {
    let h = start(&["sh", "-i"]);
    wait_until("shell to be foreground", Duration::from_secs(2), || {
        h.io.foreground_is_shell()
    });
    h.io.write(b"sleep 2\n".to_vec());
    wait_until(
        "sleep to take the foreground",
        Duration::from_secs(1),
        || !h.io.foreground_is_shell(),
    );
    wait_until(
        "shell to regain the foreground",
        Duration::from_secs(3),
        || h.io.foreground_is_shell(),
    );
    h.io.kill();
}

#[test]
fn damaged_is_coalesced() {
    let bytes = 1_000_000usize;
    let h = start(&["sh", "-c", "head -c 1000000 /dev/zero | tr '\\0' y"]);
    h.exited
        .recv_timeout(Duration::from_secs(10))
        .expect("exited");
    let n = h.sink.damaged.load(Ordering::SeqCst);
    assert!(n > 0, "no damage reported");
    assert!(n < bytes / 4096, "damaged called {n} times");
}

#[test]
fn resize_reaches_pty_and_state() {
    // The program reports the PTY size after the resize landed.
    let h = start_sized(&["sh", "-c", "read x; stty size"], 80, 24);
    h.io.resize(100, 30).expect("resize");
    h.io.write(b"\n".to_vec());
    wait_until("PTY size reported", Duration::from_secs(2), || {
        screen(&*h.io).contains("30 100")
    });
}

#[test]
fn title_event_is_delivered_and_query_reply_goes_to_pty() {
    // OSC 2 title -> events(); DSR cursor-position query -> reply written back to the program.
    let h = start(&[
        "sh",
        "-c",
        "stty raw -echo; printf '\\033]2;hello\\007\\033[6n'; dd bs=1 count=6 2>/dev/null | od -c | head -1",
    ]);
    let ev = h
        .events
        .recv_timeout(Duration::from_secs(2))
        .expect("events");
    assert!(ev.contains(&TermEvent::Title("hello".into())));
    assert!(!ev.iter().any(|e| matches!(e, TermEvent::PtyWrite(_))));
    wait_until("DSR reply echoed", Duration::from_secs(3), || {
        screen(&*h.io).contains("033")
    });
}

#[test]
fn empty_shell_is_an_error() {
    let (exited_tx, _r) = unbounded();
    let (events_tx, _e) = unbounded();
    let sink = Arc::new(TestSink {
        damaged: AtomicUsize::new(0),
        exited_tx,
        events_tx,
    });
    assert!(
        PtySpawner
            .spawn(TerminalId::from(ID), SpawnSpec::default(), sink)
            .is_err()
    );
}
