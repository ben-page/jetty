//! Helpers shared by the real-git and fake-git tests.
#![allow(dead_code, clippy::unwrap_used, clippy::expect_used)]

use std::ffi::OsString;
use std::io::ErrorKind;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use jetty_context::GitConfig;

/// The test process's environment without any `GIT_*` variable.
pub fn clean_env() -> Vec<(OsString, OsString)> {
    std::env::vars_os()
        .filter(|(k, _)| !k.to_string_lossy().starts_with("GIT_"))
        .collect()
}

/// Runs the real `git` in `dir` with test identity and branch settings given
/// through `-c` (never global config); panics unless it succeeds. Returns
/// stdout without its trailing newline.
pub fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .env_clear()
        .envs(clean_env())
        .args([
            "-c",
            "user.name=Jetty Test",
            "-c",
            "user.email=test@example.invalid",
            "-c",
            "init.defaultBranch=main",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "core.hooksPath=/dev/null",
        ])
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?} in {}: {}",
        dir.display(),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout)
        .unwrap()
        .trim_end_matches('\n')
        .to_owned()
}

/// A new repo at `dir` (created) with one commit on `main`.
pub fn repo_with_commit(dir: &Path) {
    std::fs::create_dir_all(dir).unwrap();
    git(dir, &["init", "-q"]);
    git(dir, &["commit", "-q", "--allow-empty", "-m", "first"]);
}

/// `path` canonicalised, as a `String`.
pub fn canon(path: &Path) -> String {
    std::fs::canonicalize(path)
        .unwrap()
        .into_os_string()
        .into_string()
        .unwrap()
}

/// Writes an executable shell script at `path`. Every script starts with a
/// `--probe` escape that exits at once; it is run here until the kernel no
/// longer reports the file busy (another test thread that forked while the
/// file was open for writing holds it until its child execs), so the provider
/// never sees `ETXTBSY`.
pub fn install_script(path: &Path, body: &str) {
    let text = format!("#!/bin/sh\n[ \"$1\" = --probe ] && exit 0\n{body}\n");
    std::fs::write(path, text).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        match Command::new(path).arg("--probe").status() {
            Ok(s) => {
                assert!(s.success());
                return;
            }
            Err(e) if e.kind() == ErrorKind::ExecutableFileBusy && Instant::now() < deadline => {
                std::thread::yield_now();
            }
            Err(e) => panic!("probe {}: {e}", path.display()),
        }
    }
}

/// A script that appends one line to `count` and then runs the real `git`.
pub fn counting_git(dir: &Path, count: &Path) -> PathBuf {
    let path = dir.join("counting-git");
    install_script(
        &path,
        &format!("echo \"$*\" >> '{}'\nexec git \"$@\"", count.display()),
    );
    path
}

/// The number of lines in `path` (0 if it does not exist).
pub fn line_count(path: &Path) -> usize {
    std::fs::read_to_string(path).map_or(0, |s| s.lines().count())
}

/// A clock the test moves by hand.
#[derive(Clone)]
pub struct FakeClock {
    base: Instant,
    offset_ms: Arc<AtomicU64>,
}

impl FakeClock {
    pub fn new() -> Self {
        Self {
            base: Instant::now(),
            offset_ms: Arc::new(AtomicU64::new(0)),
        }
    }

    /// Sets the time to `ms` milliseconds after the start.
    pub fn set_ms(&self, ms: u64) {
        self.offset_ms.store(ms, Ordering::SeqCst);
    }

    pub fn now_fn(&self) -> Arc<dyn Fn() -> Instant + Send + Sync> {
        let c = self.clone();
        Arc::new(move || c.base + Duration::from_millis(c.offset_ms.load(Ordering::SeqCst)))
    }
}

/// A config running `program` with the test's clean environment and `clock`.
/// The timeout stays at its 2 s default, so a loaded machine never turns a
/// working fake into a timeout; the hang test sets its own.
pub fn config(program: &Path, clock: &FakeClock) -> GitConfig {
    let mut cfg = GitConfig::from_env();
    cfg.program = program.to_path_buf();
    cfg.env = clean_env();
    cfg.now = clock.now_fn();
    cfg
}
