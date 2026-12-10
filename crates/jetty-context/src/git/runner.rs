//! The defensive wrapper around the `git` program, and the only place that
//! spawns it.
//!
//! Every rule here keeps a broken or slow `git` away from the terminals: only
//! `rev-parse` runs, with no stdin, no stderr, no inherited `GIT_*` variables
//! and a hard timeout after which the child is killed and reaped. Failures
//! suspend spawning per key with a doubling back-off, and a missing `git`
//! turns spawning off until the recheck time.

use std::collections::HashMap;
use std::ffi::OsString;
use std::io::{self, ErrorKind, Read};
use std::process::{Child, ChildStdout, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

use jetty_platform::{PidFd, Signal, poll_pty_and_child, poll_readable};

use super::{GitConfig, MAX_GIT_OUTPUT};

/// Options before the subcommand on every invocation.
const GLOBAL_ARGS: [&str; 5] = [
    "--no-pager",
    "-c",
    "core.fsmonitor=false",
    "-c",
    "color.ui=false",
];

/// Variables set on every invocation, after the inherited ones.
const FIXED_ENV: [(&str, &str); 4] = [
    ("GIT_TERMINAL_PROMPT", "0"),
    ("GIT_OPTIONAL_LOCKS", "0"),
    ("GIT_PAGER", "cat"),
    ("LC_ALL", "C"),
];

/// Most keys with a back-off held at once; past it, expired ones are dropped.
const MAX_BACKOFF_KEYS: usize = 256;

/// What one `git rev-parse` run gave.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum RunOutcome {
    /// It exited with 0 or 128; `stdout` is what it printed, up to
    /// [`MAX_GIT_OUTPUT`] bytes and cut back to whole lines. The caller
    /// reports whether it parsed ([`GitRunner::succeeded`] or
    /// [`GitRunner::failed`]).
    Output {
        /// The exit code: 0 or 128.
        code: i32,
        /// Standard output.
        stdout: String,
    },
    /// Not run: this key is backing off after a failure.
    Suspended,
    /// Not run: `git` could not be started (missing or not executable) and
    /// the recheck time has not come.
    Unavailable,
    /// It ran and failed: a timeout, a death by signal, another exit code,
    /// output that is not UTF-8, or an error while waiting. The key backs off.
    Failed,
}

/// Why waiting for a child gave no exit status.
#[derive(Debug, thiserror::Error)]
enum WaitError {
    /// The child outlived the timeout; it was killed and reaped.
    #[error("git did not exit within {0:?}")]
    TimedOut(Duration),
    /// Polling, reading or reaping failed; the child was killed and reaped.
    #[error("waiting for git: {0}")]
    Io(#[from] io::Error),
}

/// One key's back-off: how long the last suspension was, and its end.
#[derive(Clone, Copy, Debug)]
struct Backoff {
    delay: Duration,
    until: Instant,
}

/// Runs `git rev-parse` under the wrapper rules. At most
/// [`MAX_GIT_CHILDREN`](super::MAX_GIT_CHILDREN) (one) child at a time: `run` takes `&mut self` and
/// returns only after the child has exited and been reaped.
pub(crate) struct GitRunner {
    cfg: GitConfig,
    /// The environment for every child: `cfg.env` without `GIT_*`.
    env: Vec<(OsString, OsString)>,
    backoff: HashMap<String, Backoff>,
    /// Spawning is off until then because `git` could not be started.
    off_until: Option<Instant>,
    /// The missing-`git` line has been logged (once per runner).
    told_missing: bool,
}

impl GitRunner {
    pub(crate) fn new(cfg: GitConfig) -> Self {
        let env = cfg
            .env
            .iter()
            .filter(|(k, _)| !k.as_encoded_bytes().starts_with(b"GIT_"))
            .cloned()
            .collect();
        Self {
            cfg,
            env,
            backoff: HashMap::new(),
            off_until: None,
            told_missing: false,
        }
    }

    /// Runs `git … -C <cwd> rev-parse <args>`. `key` names the back-off
    /// bucket (a repo's common dir, else the folder).
    pub(crate) fn run(&mut self, key: &str, cwd: &str, args: &[&str]) -> RunOutcome {
        let now = (self.cfg.now)();
        if self.off_until.is_some_and(|t| now < t) {
            return RunOutcome::Unavailable;
        }
        if self.backoff.get(key).is_some_and(|b| now < b.until) {
            return RunOutcome::Suspended;
        }
        let mut cmd = Command::new(&self.cfg.program);
        cmd.args(GLOBAL_ARGS)
            .arg("-C")
            .arg(cwd)
            .arg("rev-parse")
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .env_clear()
            .envs(self.env.iter().map(|(k, v)| (k, v)))
            .envs(FIXED_ENV);
        let mut child = match cmd.spawn() {
            Ok(child) => child,
            Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::PermissionDenied) => {
                self.git_missing(now, &e);
                return RunOutcome::Unavailable;
            }
            Err(e) => {
                tracing::debug!(error = %e, "git could not be started");
                self.failed(key);
                return RunOutcome::Failed;
            }
        };
        let (status, mut stdout) = match wait_and_read(&mut child, self.cfg.timeout) {
            Ok(done) => done,
            Err(e) => {
                tracing::debug!(error = %e, cwd, "git failed");
                self.failed(key);
                return RunOutcome::Failed;
            }
        };
        if stdout.len() >= MAX_GIT_OUTPUT {
            // Capped: drop the line the cap cut through.
            let whole = stdout
                .iter()
                .rposition(|&b| b == b'\n')
                .map_or(0, |i| i + 1);
            stdout.truncate(whole);
        }
        match (status.code(), String::from_utf8(stdout)) {
            (Some(code @ (0 | 128)), Ok(stdout)) => RunOutcome::Output { code, stdout },
            (code, out) => {
                tracing::debug!(?code, utf8 = out.is_ok(), cwd, "git failed");
                self.failed(key);
                RunOutcome::Failed
            }
        }
    }

    /// Records a failure for `key`: spawning for it is suspended for
    /// `backoff_start`, doubling per consecutive failure up to `backoff_max`.
    pub(crate) fn failed(&mut self, key: &str) {
        let now = (self.cfg.now)();
        if self.backoff.len() >= MAX_BACKOFF_KEYS && !self.backoff.contains_key(key) {
            self.backoff.retain(|_, b| now < b.until);
            if self.backoff.len() >= MAX_BACKOFF_KEYS {
                self.backoff.clear();
            }
        }
        let start = self.cfg.backoff_start;
        let max = self.cfg.backoff_max;
        let b = self.backoff.entry(key.to_owned()).or_insert(Backoff {
            delay: Duration::ZERO,
            until: now,
        });
        b.delay = if b.delay.is_zero() {
            start
        } else {
            b.delay.saturating_mul(2).min(max)
        };
        b.until = now.checked_add(b.delay).unwrap_or(now);
    }

    /// The time left until [`run`](Self::run) would start `git` again for
    /// `key`: the later of the missing-`git` recheck and the key's back-off.
    /// Zero when nothing holds it back.
    pub(crate) fn retry_after(&self, key: &str) -> Duration {
        let now = (self.cfg.now)();
        let left = |t: Instant| t.saturating_duration_since(now);
        let off = self.off_until.map_or(Duration::ZERO, left);
        let backoff = self
            .backoff
            .get(key)
            .map_or(Duration::ZERO, |b| left(b.until));
        off.max(backoff)
    }

    /// Records an answer for `key`, ending any back-off.
    pub(crate) fn succeeded(&mut self, key: &str) {
        self.backoff.remove(key);
    }

    fn git_missing(&mut self, now: Instant, e: &io::Error) {
        self.off_until = now.checked_add(self.cfg.recheck);
        if !self.told_missing {
            self.told_missing = true;
            tracing::info!(
                program = %self.cfg.program.display(),
                error = %e,
                "git could not be started: terminals show no git context; trying again every {:?}",
                self.cfg.recheck
            );
        }
    }
}

/// Waits up to `timeout` for `child` to exit while reading its stdout, then
/// reaps it. On a timeout or an error the child is killed and reaped.
fn wait_and_read(child: &mut Child, timeout: Duration) -> Result<(ExitStatus, Vec<u8>), WaitError> {
    let (Some(mut stdout), Ok(pidfd)) = (child.stdout.take(), PidFd::open(child.id())) else {
        // Neither happens in practice (stdout is piped; the kernel has
        // pidfds since 5.3), but without both there is no bounded wait.
        let _ = child.kill();
        let _ = child.wait();
        return Err(io::Error::other("cannot watch the git child").into());
    };
    match read_until_exit(&pidfd, &mut stdout, timeout) {
        Ok(out) => Ok((child.wait()?, out)),
        Err(e) => {
            // Unreaped until the `wait`, so the pidfd still names this child.
            let _ = pidfd.send_signal(Signal::Kill);
            let _ = child.wait();
            Err(e)
        }
    }
}

/// Reads `stdout` (keeping at most [`MAX_GIT_OUTPUT`] bytes, discarding the
/// rest so the child never blocks on a full pipe) until the child exits.
fn read_until_exit(
    pidfd: &PidFd,
    stdout: &mut ChildStdout,
    timeout: Duration,
) -> Result<Vec<u8>, WaitError> {
    let start = Instant::now();
    let mut out = Vec::new();
    let mut chunk = [0u8; 8192];
    let mut open = true;
    loop {
        let left = timeout.saturating_sub(start.elapsed());
        if left.is_zero() {
            return Err(WaitError::TimedOut(timeout));
        }
        if open {
            let ready = poll_pty_and_child(&*stdout, pidfd, Some(left))?;
            if ready.pty {
                open = read_chunk(stdout, &mut chunk, &mut out)?;
            }
            if ready.child {
                break;
            }
        } else if pidfd.wait_exit(left)? {
            break;
        }
    }
    // Everything the child wrote is in the pipe now. Take it without waiting:
    // a process it left behind may hold the pipe open.
    while open && out.len() < MAX_GIT_OUTPUT && poll_readable(&*stdout, Some(Duration::ZERO))? {
        open = read_chunk(stdout, &mut chunk, &mut out)?;
    }
    Ok(out)
}

/// Reads one chunk, appending what fits under [`MAX_GIT_OUTPUT`] to `out`.
/// `Ok(false)` at end of file.
fn read_chunk(stdout: &mut ChildStdout, chunk: &mut [u8], out: &mut Vec<u8>) -> io::Result<bool> {
    match stdout.read(chunk) {
        Ok(0) => Ok(false),
        Ok(n) => {
            let room = MAX_GIT_OUTPUT.saturating_sub(out.len());
            out.extend_from_slice(&chunk[..n.min(room)]);
            Ok(true)
        }
        Err(e) if e.kind() == ErrorKind::Interrupted => Ok(true),
        Err(e) => Err(e),
    }
}
