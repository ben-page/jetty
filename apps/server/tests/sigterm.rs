//! `SIGTERM` ends the server gracefully (ADR-0015): it exits with success
//! instead of dying on the signal's default action.
//!
//! The server runs with every XDG directory and `HOME` in temp dirs, so it
//! can never reach a server the user is running; the test signals only the
//! child it spawned, through a pidfd.
#![allow(clippy::expect_used)]

use std::os::unix::fs::PermissionsExt;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use jetty_platform::{PidFd, Signal};

const LIVENESS: Duration = Duration::from_secs(20);

/// A child process killed and reaped on drop, so a test that panics leaves
/// nothing running.
struct ChildGuard(std::process::Child);

impl Drop for ChildGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn sigterm_ends_the_server_gracefully() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let runtime = tmp.path().join("run");
    std::fs::create_dir(&runtime).expect("runtime dir");
    std::fs::set_permissions(&runtime, std::fs::Permissions::from_mode(0o700))
        .expect("chmod runtime dir");
    let mut child = Command::new(env!("CARGO_BIN_EXE_jetty-server"))
        .arg("--foreground")
        .env("XDG_RUNTIME_DIR", &runtime)
        .env("XDG_STATE_HOME", tmp.path().join("state"))
        .env("XDG_CONFIG_HOME", tmp.path().join("config"))
        .env("HOME", tmp.path())
        .env("SHELL", "/bin/sh")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(ChildGuard)
        .expect("spawn jetty-server");
    let pidfd = PidFd::open(child.0.id()).expect("pidfd");

    // Listening means the handler is installed (it is set first).
    let sock = runtime.join("jetty").join("server.sock");
    let deadline = Instant::now() + LIVENESS;
    while !sock.exists() {
        if Instant::now() >= deadline || pidfd.has_exited() {
            let _ = pidfd.send_signal(Signal::Kill);
            let _ = child.0.wait();
            panic!("the server did not start listening");
        }
        std::thread::sleep(Duration::from_millis(10));
    }

    pidfd.send_signal(Signal::Term).expect("SIGTERM");
    if !pidfd.wait_exit(LIVENESS).expect("wait") {
        let _ = pidfd.send_signal(Signal::Kill);
        let _ = child.0.wait();
        panic!("the server did not exit after SIGTERM");
    }
    let status = child.0.wait().expect("reap");
    assert!(status.success(), "exited by {status}, not gracefully");
    assert!(!sock.exists(), "socket file removed on exit");
}
