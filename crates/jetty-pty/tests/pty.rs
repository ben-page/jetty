//! Integration tests against real PTYs.
#![allow(clippy::expect_used)]

mod common;

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use common::{ID, TestSink, screen, start, start_sized, wait_until};
use crossbeam_channel::{Sender, unbounded};
use jetty_core::TerminalId;
use jetty_platform::{PidFd, Signal};
use jetty_pty::{
    KILL_GRACE, PtySpawner, SpawnSpec, TerminalHandle, TerminalIo, TerminalSink, TerminalSpawner,
};
use jetty_term::TermEvent;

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
    let h = start(&["sh", "-c", "echo ready; sleep 30"]);
    wait_until("the program to start", Duration::from_secs(5), || {
        screen(&*h.io).contains("ready")
    });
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
fn foreground_pid_follows_child() {
    // `exec` keeps the pid, so the printed `$$` is the shell's real pid.
    let h = start(&["sh", "-c", "echo shellpid=$$; exec sh -i"]);
    let mut shell = 0u32;
    wait_until("the shell to print its pid", Duration::from_secs(2), || {
        screen(&*h.io)
            .lines()
            .find_map(|l| l.strip_prefix("shellpid="))
            .and_then(|n| n.trim().parse().ok())
            .is_some_and(|n| {
                shell = n;
                true
            })
    });
    wait_until("shell to be foreground", Duration::from_secs(2), || {
        h.io.foreground_is_shell()
    });
    assert_eq!(h.io.foreground_pid(), Some(shell));
    h.io.write(b"sleep 5\r".to_vec());
    wait_until(
        "sleep to take the foreground",
        Duration::from_secs(2),
        || h.io.foreground_pid().is_some_and(|p| p != shell),
    );
    let fg = h.io.foreground_pid().expect("foreground pid");
    let id = jetty_platform::proc_identity(fg).expect("identity of foreground");
    assert_eq!(id.name, "sleep");
    h.io.kill();
}

#[test]
fn shell_pid_is_the_started_process_and_the_prompt_foreground() {
    // `exec` keeps the pid, so the printed `$$` is the started process's pid.
    let h = start(&["sh", "-c", "echo shellpid=$$; exec sh -i"]);
    let mut shell = 0u32;
    wait_until("the shell to print its pid", Duration::from_secs(2), || {
        screen(&*h.io)
            .lines()
            .find_map(|l| l.strip_prefix("shellpid="))
            .and_then(|n| n.trim().parse().ok())
            .is_some_and(|n| {
                shell = n;
                true
            })
    });
    assert_eq!(h.io.shell_pid(), shell);
    wait_until("shell to be foreground", Duration::from_secs(2), || {
        h.io.foreground_pid() == Some(h.io.shell_pid())
    });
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
    wait_until("DSR reply echoed", Duration::from_secs(3), || {
        screen(&*h.io).contains("033")
    });
}

#[test]
fn empty_shell_is_an_error() {
    let (sink, _exited, _events) = TestSink::new();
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
    // The marker prints after the trap is set, so SIGHUP is ignored from here on.
    let h = start(&["sh", "-c", "trap '' HUP; echo ready; sleep 30"]);
    wait_until("the trap to be set", Duration::from_secs(5), || {
        screen(&*h.io).contains("ready")
    });
    let sent = Instant::now();
    h.io.kill();
    let code = h
        .exited
        .recv_timeout(KILL_GRACE + Duration::from_secs(5))
        .expect("exited");
    assert_eq!(code, None);
    let waited = sent.elapsed();
    assert!(
        waited >= KILL_GRACE,
        "SIGHUP alone ended the child after {waited:?}, before the {KILL_GRACE:?} grace"
    );
}

#[test]
fn reply_flood_is_bounded() {
    // The program floods DA/DSR queries and never reads its stdin, so replies pile up.
    let (sink, _exited, _events) = TestSink::new();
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
    let mut max = 0;
    wait_until("the first reply to queue", Duration::from_secs(10), || {
        max = max.max(h.pending_reply_bytes());
        max > 0
    });
    // Only now sample the bound, for a window in which the flood keeps going. The 1 s window is
    // time-based on purpose: "the bound is never passed" is a negative property, so no event can
    // end the sampling; a longer window only makes the check stronger.
    let end = Instant::now() + Duration::from_secs(1);
    wait_until("the sampling window", Duration::from_secs(10), || {
        max = max.max(h.pending_reply_bytes());
        Instant::now() >= end
    });
    assert!(max <= 64 * 1024, "pending replies reached {max} bytes");
}

/// The one writer of a FIFO that a test's processes read (`cat`) instead of sleeping: opened
/// before the terminal is spawned, so however the test ends (a panic before a pid is known, or
/// the test process dying) the kernel closes it and they see EOF and exit.
struct Lifeline {
    fifo: std::path::PathBuf,
    _file: std::fs::File,
    _dir: tempfile::TempDir,
}

impl Lifeline {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        let fifo = dir.path().join("lifeline");
        let made = std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .expect("run mkfifo");
        assert!(made.success(), "mkfifo failed");
        // Read and write: opening a FIFO so never waits for the other end (Linux), and std opens
        // it close-on-exec, so no child inherits a writer.
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&fifo)
            .expect("open the lifeline");
        Self {
            fifo,
            _file: file,
            _dir: dir,
        }
    }
}

/// A process that holds a terminal's slave open after its shell is gone: it ignores SIGHUP and
/// never reads the tty. Killed on drop; its lifeline ends it however the test ends.
struct SlaveHolder {
    pidfd: PidFd,
    _lifeline: Lifeline,
}

impl Drop for SlaveHolder {
    fn drop(&mut self) {
        let _ = self.pidfd.send_signal(Signal::Kill);
    }
}

/// What a process's stdout is, read from `/proc`.
fn stdout_of(pid: u32) -> std::path::PathBuf {
    std::fs::read_link(format!("/proc/{pid}/fd/1")).expect("read the process's stdout link")
}

/// A terminal whose program never reads and whose slave a background process holds open after
/// the shell has gone, with its writer blocked on a full tty input queue. With
/// `shell_ignores_hup`, the shell outlives SIGHUP and ends only at the kill's SIGKILL.
fn blocked_writer(
    shell_ignores_hup: bool,
) -> (
    TerminalHandle,
    crossbeam_channel::Receiver<Option<i32>>,
    std::thread::JoinHandle<()>,
    SlaveHolder,
) {
    let lifeline = Lifeline::new();
    let (sink, exited, _events) = TestSink::new();
    // The holder is a subshell that ignores SIGHUP (the session leader's exit sends the
    // foreground group one); its stdout and stderr are the slave. Neither it nor the shell ever
    // reads the tty: both read the lifeline, so they end when the test does. The period ends
    // the pid, so a half-parsed line is never taken for it.
    let trap = if shell_ignores_hup {
        "trap '' HUP; "
    } else {
        ""
    };
    let script = format!(
        "stty -echo; {trap}(trap '' HUP; exec cat \"$1\") & echo \"holder=$!.\"; exec cat \"$1\""
    );
    let spec = SpawnSpec {
        shell: vec![
            "sh".into(),
            "-c".into(),
            script,
            "sh".into(),
            lifeline.fifo.to_str().expect("a UTF-8 temp path").into(),
        ],
        cols: 80,
        rows: 24,
        scrollback: 100,
        ..SpawnSpec::default()
    };
    let h = TerminalHandle::spawn(TerminalId::from(ID), spec, sink).expect("spawn");
    let mut pid = None;
    wait_until("the holder's pid", Duration::from_secs(10), || {
        let text = screen(&h);
        pid = text
            .split_once("holder=")
            .and_then(|(_, rest)| rest.split_once('.'))
            .and_then(|(digits, _)| digits.parse::<u32>().ok());
        pid.is_some()
    });
    let pid = pid.expect("parsed above");
    let holder = SlaveHolder {
        pidfd: PidFd::open(pid).expect("open the holder's pidfd"),
        _lifeline: lifeline,
    };
    assert_eq!(
        stdout_of(pid),
        stdout_of(h.shell_pid()),
        "the holder holds the terminal's slave"
    );
    let writer = h.take_writer_thread().expect("the writer thread");
    // Far more than the tty input queue (4 KiB) and the PTY buffer (64 KiB) hold: nothing reads
    // it, so the writer blocks.
    h.write(b"x\n".repeat(256 * 1024));
    (h, exited, writer, holder)
}

#[test]
fn dropping_the_terminal_ends_a_blocked_writer() {
    // The shell ignores SIGHUP, so it lives until the kill's SIGKILL, `KILL_GRACE` after the
    // drop, and the reader cannot have woken the writer before then: only the drop can.
    let (h, exited, writer, holder) = blocked_writer(true);
    drop(h);
    wait_until(
        "the writer thread to end after the drop",
        Duration::from_secs(5),
        || writer.is_finished(),
    );
    assert!(
        exited.try_recv().is_err(),
        "the writer ended only after the shell exited: the reader woke it, not the drop"
    );
    assert!(
        !holder.pidfd.has_exited(),
        "the slave was still held when the writer ended"
    );
}

#[test]
fn the_shell_exiting_ends_a_blocked_writer() {
    let (h, exited, writer, holder) = blocked_writer(false);
    // SIGHUP ends the shell; the handle (and its sender to the writer) stays alive.
    h.kill();
    exited
        .recv_timeout(Duration::from_secs(5))
        .expect("the shell exited");
    wait_until(
        "the writer thread to end after the shell exited",
        Duration::from_secs(5),
        || writer.is_finished(),
    );
    assert!(
        !holder.pidfd.has_exited(),
        "the slave was still held when the writer ended"
    );
    drop(h);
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

fn spec_in(shell: &[&str], cwd: Option<String>) -> SpawnSpec {
    SpawnSpec {
        shell: shell.iter().map(|s| (*s).to_string()).collect(),
        cwd,
        cols: 80,
        rows: 24,
        scrollback: 100,
        ..SpawnSpec::default()
    }
}

fn spawn_result(spec: SpawnSpec) -> Result<Box<dyn jetty_pty::TerminalIo>, jetty_pty::PtyError> {
    let (sink, _, _) = TestSink::new();
    PtySpawner.spawn(TerminalId::from(ID), spec, sink)
}

#[test]
fn the_child_sees_term_program_jetty() {
    let mut spec = spec_in(
        &["sh", "-c", "printf 'tp=%s;%s' \"$TERM_PROGRAM\" \"$TERM\""],
        None,
    );
    spec.env = vec![("TERM_PROGRAM".into(), "other".into())];
    let h = common::start_spec(spec);
    wait_until("the variables", Duration::from_secs(2), || {
        screen(&*h.io).contains("tp=jetty;xterm-256color")
    });
}

#[test]
fn a_missing_folder_is_an_error() {
    let dir = tempfile::tempdir().expect("tempdir");
    let gone = dir.path().join("gone");
    let spec = spec_in(
        &["sh", "-c", "true"],
        Some(gone.to_str().expect("utf-8").into()),
    );
    match spawn_result(spec) {
        Err(jetty_pty::PtyError::NotAFolder { path, .. }) => assert_eq!(path, gone),
        Err(other) => panic!("wrong error: {other}"),
        Ok(_) => panic!("a missing folder spawned"),
    }
}

#[test]
fn a_path_that_names_a_file_is_an_error() {
    let dir = tempfile::tempdir().expect("tempdir");
    let file = dir.path().join("f");
    std::fs::write(&file, b"x").expect("write");
    let spec = spec_in(
        &["sh", "-c", "true"],
        Some(file.to_str().expect("utf-8").into()),
    );
    assert!(matches!(
        spawn_result(spec),
        Err(jetty_pty::PtyError::NotAFolder { .. })
    ));
}

#[test]
fn a_folder_is_where_the_shell_starts() {
    let dir = tempfile::tempdir().expect("tempdir");
    let real = std::fs::canonicalize(dir.path()).expect("canonicalize");
    let spec = spec_in(
        &["sh", "-c", "printf 'at=%s;' \"$(pwd -P)\""],
        Some(real.to_str().expect("utf-8").into()),
    );
    let h = common::start_spec(spec);
    let want = format!("at={};", real.display());
    wait_until("the folder", Duration::from_secs(2), || {
        screen(&*h.io).replace('\n', "").contains(&want)
    });
}

#[test]
fn no_folder_starts_in_the_home_folder() {
    let Some(home) = jetty_platform::home_dir().and_then(|h| std::fs::canonicalize(h).ok()) else {
        eprintln!("skipped: no usable home folder in this environment");
        return;
    };
    let h = common::start_spec(spec_in(
        &["sh", "-c", "printf 'at=%s;' \"$(pwd -P)\""],
        None,
    ));
    let want = format!("at={};", home.display());
    wait_until("the home folder", Duration::from_secs(2), || {
        screen(&*h.io).replace('\n', "").contains(&want)
    });
}
