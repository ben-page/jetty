//! Integration tests against real PTYs.
#![allow(clippy::expect_used)]

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, Sender, unbounded};
use jetty_core::TerminalId;
use jetty_pty::{PtySpawner, SpawnSpec, TerminalHandle, TerminalIo, TerminalSink, TerminalSpawner};
use jetty_term::TermEvent;

const ID: u64 = 7;

struct TestSink {
    damaged: AtomicUsize,
    stamps: Mutex<Vec<Instant>>,
    exited_tx: Sender<Option<i32>>,
    events_tx: Sender<Vec<TermEvent>>,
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
        stamps: Mutex::new(Vec::new()),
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
    wait_until("flood to start", Duration::from_secs(30), || {
        h.sink.damaged.load(Ordering::SeqCst) > 0
    });
    // 512 KiB into a program that never reads fills the tty input queue (about 4 KiB) at once, so
    // no wait is needed. The deadline only a real deadlock reaches; load merely slows the rate.
    h.io.write(b"x\n".repeat(256 * 1024));
    // Wait for progress, not a rate. A deadlock stops output for good; a slow
    // reader only slows it: damage is signalled once per batch (up to 1 MiB
    // of `yes` output), which is about 3 a second in an unoptimized build and
    // fewer on a loaded machine. Two more batches can't be one already in
    // flight finishing; the generous timeout only bounds a real hang.
    let before = h.sink.damaged.load(Ordering::SeqCst);
    wait_until(
        "output to keep flowing after the paste",
        Duration::from_secs(30),
        || h.sink.damaged.load(Ordering::SeqCst) >= before + 2,
    );
    h.io.kill();
}

/// Diagnostic for issue #12: runs the flood-paste scenario for 20 s and reports damage-signal gaps.
#[test]
#[ignore = "diagnostic: 20 s; run with --ignored --nocapture"]
fn large_paste_flood_progress_trace() {
    let h = start(&["sh", "-c", "stty raw -echo; yes"]);
    wait_until("flood to start", Duration::from_secs(5), || {
        h.sink.damaged.load(Ordering::SeqCst) > 0
    });
    let paste_at = Instant::now();
    h.io.write(b"x\n".repeat(256 * 1024));
    std::thread::sleep(Duration::from_secs(20));
    let stamps = h.sink.stamps.lock().expect("stamps").clone();
    let (mut longest, mut at) = (Duration::ZERO, Duration::ZERO);
    for w in stamps.windows(2) {
        let gap = w[1] - w[0];
        if gap > longest {
            longest = gap;
            at = w[0].saturating_duration_since(paste_at);
        }
    }
    // The trailing gap counts too: a stall that never ends has no closing signal.
    if let Some(last) = stamps.last() {
        let tail = last.elapsed();
        if tail > longest {
            longest = tail;
            at = last.saturating_duration_since(paste_at);
        }
    }
    eprintln!(
        "signals={} longest gap={longest:?} starting {at:?} after the paste",
        stamps.len()
    );
    if longest > Duration::from_secs(3) {
        for entry in std::fs::read_dir("/proc/self/task")
            .expect("task dir")
            .flatten()
        {
            let p = entry.path();
            let rd = |n: &str| {
                std::fs::read_to_string(p.join(n))
                    .unwrap_or_default()
                    .trim()
                    .to_string()
            };
            eprintln!(
                "gap thread {} comm={} wchan={}",
                entry.file_name().to_string_lossy(),
                rd("comm"),
                rd("wchan")
            );
        }
    }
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
        stamps: Mutex::new(Vec::new()),
        exited_tx,
        events_tx,
    });
    assert!(
        PtySpawner
            .spawn(TerminalId::from(ID), SpawnSpec::default(), sink)
            .is_err()
    );
}

#[test]
fn background_job_does_not_block_exit() {
    // A background job keeps the slave open, so the master never sees EOF.
    let h = start(&["sh", "-i"]);
    wait_until("shell to be foreground", Duration::from_secs(2), || {
        h.io.foreground_is_shell()
    });
    h.io.write(b"sleep 30 & exit\n".to_vec());
    h.exited
        .recv_timeout(Duration::from_secs(3))
        .expect("exited despite background job");
}

#[test]
fn kill_escalates_when_hup_ignored() {
    let h = start(&["sh", "-c", "trap '' HUP; sleep 30"]);
    std::thread::sleep(Duration::from_millis(300)); // let the trap install
    h.io.kill();
    let code = h
        .exited
        .recv_timeout(Duration::from_secs(4))
        .expect("exited");
    assert_eq!(code, None);
}

#[test]
fn reply_flood_is_bounded() {
    // The program floods DA/DSR queries and never reads its stdin, so replies pile up.
    let (exited_tx, _exited) = unbounded();
    let (events_tx, _events) = unbounded();
    let sink = Arc::new(TestSink {
        damaged: AtomicUsize::new(0),
        stamps: Mutex::new(Vec::new()),
        exited_tx,
        events_tx,
    });
    let spec = SpawnSpec {
        shell: vec![
            "sh".into(),
            "-c".into(),
            "stty raw -echo; while :; do printf '\\033[c\\033[6n'; done".into(),
        ],
        cols: 80,
        rows: 24,
        scrollback: 100,
        ..SpawnSpec::default()
    };
    let h = TerminalHandle::spawn(TerminalId::from(ID), spec, sink).expect("spawn");
    let end = Instant::now() + Duration::from_secs(1);
    let mut max = 0;
    while Instant::now() < end {
        max = max.max(h.pending_reply_bytes());
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(max > 0, "flood never queued a reply");
    assert!(max <= 64 * 1024, "pending replies reached {max} bytes");
}

struct PanicSink {
    exited_tx: Sender<Option<i32>>,
}

impl TerminalSink for PanicSink {
    fn damaged(&self, _t: TerminalId) {
        panic!("injected sink panic");
    }
    fn events(&self, _t: TerminalId, _ev: Vec<TermEvent>) {}
    fn exited(&self, _t: TerminalId, code: Option<i32>) {
        let _ = self.exited_tx.send(code);
    }
}

#[test]
fn reader_panic_kills_child_and_reports_exit_once() {
    let (exited_tx, exited) = unbounded();
    let spec = SpawnSpec {
        shell: vec!["sh".into(), "-c".into(), "printf hi; sleep 30".into()],
        cols: 80,
        rows: 24,
        scrollback: 100,
        ..SpawnSpec::default()
    };
    let _h = PtySpawner
        .spawn(
            TerminalId::from(ID),
            spec,
            Arc::new(PanicSink { exited_tx }),
        )
        .expect("spawn");
    let code = exited.recv_timeout(Duration::from_secs(3)).expect("exited");
    assert_eq!(code, None);
    assert!(exited.recv_timeout(Duration::from_millis(200)).is_err());
}

#[test]
fn cwd_follows_the_shell_without_osc7() {
    // `sh` reports nothing (no OSC 7): the folder comes from /proc.
    let h = start(&["sh"]);
    wait_until("a starting folder", Duration::from_secs(2), || {
        h.io.cwd().is_some()
    });
    let tmp = std::fs::canonicalize("/tmp").expect("canonical /tmp");
    h.io.write(b"cd /tmp\n".to_vec());
    wait_until("the shell to cd", Duration::from_secs(2), || {
        h.io.cwd().as_deref() == tmp.to_str()
    });
    h.io.kill();
    h.exited
        .recv_timeout(Duration::from_secs(5))
        .expect("exited");
    assert_eq!(h.io.cwd(), None, "no folder once the shell is gone");
}
