//! Two servers never share a state folder (#299): a server whose state folder
//! another server holds exits with an error before it listens, and the first
//! server keeps running. Started the usual way (no `--foreground`), the
//! second server's daemonizing parent says why on stderr (#344).
//!
//! Each server runs with every XDG directory and `HOME` in temp dirs, so it can
//! never reach a server the user is running; the test signals only the
//! children it spawned.
#![allow(clippy::expect_used)]

use std::io::Read as _;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

/// How long each step waits: twice this stays under the 30 s after which the
/// first server, with no client, exits on its own.
const LIVENESS: Duration = Duration::from_secs(12);

/// A child process killed and reaped on drop, so a test that panics leaves
/// nothing running.
struct ChildGuard(Child);

impl Drop for ChildGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// A private runtime directory `<tmp>/<name>`.
fn runtime_dir(tmp: &Path, name: &str) -> PathBuf {
    let dir = tmp.join(name);
    std::fs::create_dir(&dir).expect("runtime dir");
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))
        .expect("chmod runtime dir");
    dir
}

/// `jetty-server` with its own runtime directory and the state, config and
/// home directories under `tmp`, stdin and stdout closed.
fn server_command(tmp: &Path, runtime: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_jetty-server"));
    cmd.env("XDG_RUNTIME_DIR", runtime)
        .env("XDG_STATE_HOME", tmp.join("state"))
        .env("XDG_CONFIG_HOME", tmp.join("config"))
        .env("HOME", tmp)
        .env("SHELL", "/bin/sh")
        .env_remove("JETTY_LOG")
        .stdin(Stdio::null())
        .stdout(Stdio::null());
    cmd
}

/// [`server_command`] with `--foreground`; its stderr goes to `log`.
fn server(tmp: &Path, runtime: &Path, log: &Path) -> ChildGuard {
    let err = std::fs::File::create(log).expect("log file");
    server_command(tmp, runtime)
        .arg("--foreground")
        .stderr(err)
        .spawn()
        .map(ChildGuard)
        .expect("spawn jetty-server")
}

/// Waits for `child` to exit, failing after [`LIVENESS`].
fn exit_of(child: &mut ChildGuard, what: &str) -> ExitStatus {
    let deadline = Instant::now() + LIVENESS;
    loop {
        if let Some(status) = child.0.try_wait().expect("try_wait") {
            return status;
        }
        assert!(Instant::now() < deadline, "{what} kept running");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Waits until `path` exists, failing if `child` exits first.
fn wait_for(path: &Path, child: &mut ChildGuard) {
    let deadline = Instant::now() + LIVENESS;
    while !path.exists() {
        if let Some(status) = child.0.try_wait().expect("try_wait") {
            panic!("the server exited ({status}) before {}", path.display());
        }
        assert!(Instant::now() < deadline, "no {}", path.display());
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn a_second_server_on_the_same_state_folder_refuses_to_start() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let run_a = runtime_dir(tmp.path(), "run-a");
    let run_b = runtime_dir(tmp.path(), "run-b");
    let mut a = server(tmp.path(), &run_a, &tmp.path().join("a.log"));
    let sock_a = run_a.join("jetty").join("server.sock");
    wait_for(&sock_a, &mut a);

    let mut b = server(tmp.path(), &run_b, &tmp.path().join("b.log"));
    let status = exit_of(&mut b, "the second server");
    let log = std::fs::read_to_string(tmp.path().join("b.log")).expect("read log");
    assert!(!status.success(), "exited with {status}; log:\n{log}");
    assert!(log.contains("state folder"), "log:\n{log}");
    assert!(
        !run_b.join("jetty").join("server.sock").exists(),
        "the second server listened"
    );
    assert!(
        a.0.try_wait().expect("try_wait").is_none(),
        "the first server stopped"
    );
}

#[test]
fn a_second_server_started_in_the_background_says_why_it_did_not_start() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let run_a = runtime_dir(tmp.path(), "run-a");
    let run_b = runtime_dir(tmp.path(), "run-b");
    let mut a = server(tmp.path(), &run_a, &tmp.path().join("a.log"));
    wait_for(&run_a.join("jetty").join("server.sock"), &mut a);

    let started = Instant::now();
    let mut b = server_command(tmp.path(), &run_b)
        .stderr(Stdio::piped())
        .spawn()
        .map(ChildGuard)
        .expect("spawn jetty-server");
    let status = exit_of(&mut b, "the daemonizing server");
    let took = started.elapsed();
    let mut err = String::new();
    b.0.stderr
        .take()
        .expect("piped stderr")
        .read_to_string(&mut err)
        .expect("read stderr");
    // The parent fails only once it has reaped a server that exited, so none
    // outlives the test.
    assert!(!status.success(), "exited with {status}; stderr:\n{err}");
    let state = tmp.path().join("state").join("jetty");
    assert_eq!(
        err,
        format!(
            "another server uses the state folder ({})\n",
            state.display()
        ),
        "stderr"
    );
    assert!(took < Duration::from_secs(5), "took {took:?}");
    let log = std::fs::read_to_string(tmp.path().join("state/jetty/server.log"))
        .expect("read the background server's log");
    assert!(log.contains("refusing to start"), "log:\n{log}");
    assert!(
        !run_b.join("jetty").join("server.sock").exists(),
        "the second server listened"
    );
    assert!(
        a.0.try_wait().expect("try_wait").is_none(),
        "the first server stopped"
    );
}
