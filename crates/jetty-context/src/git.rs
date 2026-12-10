//! The git context provider: a folder's repo (through git's common dir),
//! worktree and branch.
//!
//! Discovery runs one `git rev-parse` through [`GitRunner`] and is cached per
//! folder. The branch is read from `<git dir>/HEAD`, which also revalidates
//! the cache, so a folder already known costs one small file read and no
//! process. Only reftable's placeholder `HEAD` asks git for the branch.

mod parse;
mod runner;

use std::collections::HashMap;
use std::ffi::OsString;
use std::fmt;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use jetty_core::{Branch, ContextFact, ContextProvider, ContextRetry, GitContext, RepoId};

use parse::{Discovery, HeadRef, output_lines, parse_head, parse_rev_parse, repo_name};
use runner::{GitRunner, RunOutcome};

/// After this long a `git` child is killed and reaped.
pub(crate) const GIT_TIMEOUT: Duration = Duration::from_secs(2);
/// The most of a `git` child's stdout that is kept; the rest is ignored.
pub(crate) const MAX_GIT_OUTPUT: usize = 64 * 1024;
/// The first suspension after a failure; it doubles per consecutive failure.
pub(crate) const BACKOFF_START: Duration = Duration::from_secs(5);
/// The longest suspension after failures.
pub(crate) const BACKOFF_MAX: Duration = Duration::from_secs(300);
/// How long spawning stays off after `git` could not be started.
pub(crate) const GIT_RECHECK: Duration = Duration::from_secs(60);
/// A `HEAD` file longer than this is not understood.
pub(crate) const MAX_HEAD_BYTES: usize = 4096;
/// The most `git` children alive at once. Held by structure, not counted:
/// [`GitRunner::run`] takes `&mut self` and returns only after its child has
/// exited and been reaped, and the context host runs providers one after
/// another on its single thread.
pub(crate) const MAX_GIT_CHILDREN: usize = 1;
const _: () = assert!(MAX_GIT_CHILDREN == 1, "GitRunner runs one child at a time");
/// Discovered folders kept; the cache is cleared when it reaches this.
const MAX_DISCOVERIES: usize = 256;

/// The discovery call's arguments after `rev-parse`.
const DISCOVER_ARGS: [&str; 6] = [
    "--path-format=absolute",
    "--git-dir",
    "--git-common-dir",
    "--is-bare-repository",
    "--is-inside-work-tree",
    "--show-toplevel",
];

/// How [`GitProvider`] runs `git`.
#[derive(Clone)]
#[non_exhaustive]
pub struct GitConfig {
    /// The `git` program: a name looked up on `env`'s `PATH`, or a path.
    pub program: PathBuf,
    /// After this long a child is killed and reaped.
    pub timeout: Duration,
    /// The environment children start from; every `GIT_*` variable is dropped
    /// from it and the wrapper's fixed variables are added.
    pub env: Vec<(OsString, OsString)>,
    /// The first suspension after a failure.
    pub backoff_start: Duration,
    /// The longest suspension after consecutive failures.
    pub backoff_max: Duration,
    /// How long spawning stays off after `git` could not be started.
    pub recheck: Duration,
    /// The clock for back-off and recheck times.
    pub now: Arc<dyn Fn() -> Instant + Send + Sync>,
}

impl GitConfig {
    /// `git` from `PATH`, the server's environment, the wrapper's constants
    /// and the real clock.
    #[must_use]
    pub fn from_env() -> Self {
        Self {
            program: PathBuf::from("git"),
            timeout: GIT_TIMEOUT,
            env: std::env::vars_os().collect(),
            backoff_start: BACKOFF_START,
            backoff_max: BACKOFF_MAX,
            recheck: GIT_RECHECK,
            now: Arc::new(Instant::now),
        }
    }
}

impl fmt::Debug for GitConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GitConfig")
            .field("program", &self.program)
            .field("timeout", &self.timeout)
            .field("env", &format_args!("[{} variables]", self.env.len()))
            .field("backoff_start", &self.backoff_start)
            .field("backoff_max", &self.backoff_max)
            .field("recheck", &self.recheck)
            .finish_non_exhaustive()
    }
}

/// Resolves a folder's git context by running only `git rev-parse`, under the
/// defensive wrapper, and reading `HEAD`.
///
/// Blocking: a call may wait for one `git` child for up to the configured
/// timeout. Run it only on the context host's thread.
pub struct GitProvider {
    runner: GitRunner,
    /// Discoveries by folder.
    discoveries: HashMap<String, Discovery>,
    /// The git dir behind each reported (repo, worktree), for `watch`.
    git_dirs: HashMap<(RepoId, Option<String>), String>,
}

impl GitProvider {
    /// A provider with [`GitConfig::from_env`].
    #[must_use]
    pub fn new() -> Self {
        Self::with_config(GitConfig::from_env())
    }

    /// A provider with `cfg`.
    #[must_use]
    pub fn with_config(cfg: GitConfig) -> Self {
        Self {
            runner: GitRunner::new(cfg),
            discoveries: HashMap::new(),
            git_dirs: HashMap::new(),
        }
    }

    /// Unknown, to be asked again when the runner would run git for `key`.
    fn unknown(&self, key: &str) -> ContextRetry {
        ContextRetry {
            after: self.runner.retry_after(key),
        }
    }

    /// The folder's discovery and `HEAD`: from the cache while its `HEAD` is
    /// readable, otherwise from git. `Ok(None)`: not a repository. `Err`:
    /// git could not tell.
    fn discover(&mut self, cwd: &str) -> Result<Option<(Discovery, HeadRef)>, ContextRetry> {
        if let Some(d) = self.discoveries.get(cwd)
            && let Some(head) = read_head(&d.git_dir)
        {
            return Ok(Some((d.clone(), parse_head(&head))));
        }
        let key = self
            .discoveries
            .get(cwd)
            .map_or(cwd, |d| d.common_dir.as_str())
            .to_owned();
        if !Path::new(cwd).is_dir() {
            self.discoveries.remove(cwd);
            return Ok(None);
        }
        let RunOutcome::Output { code, stdout } = self.runner.run(&key, cwd, &DISCOVER_ARGS) else {
            return Err(self.unknown(&key));
        };
        if code == 128 && output_lines(&stdout).count() < 4 {
            // Not a repository (or one git refuses, such as another user's):
            // an answer, not a failure.
            tracing::debug!(cwd, "not in a git repository");
            self.runner.succeeded(&key);
            self.discoveries.remove(cwd);
            return Ok(None);
        }
        let Some(d) = parse_rev_parse(&stdout) else {
            tracing::debug!(cwd, code, "git rev-parse output not understood");
            self.runner.failed(&key);
            return Err(self.unknown(&key));
        };
        self.runner.succeeded(&key);
        if self.discoveries.len() >= MAX_DISCOVERIES {
            self.discoveries.clear();
        }
        self.discoveries.insert(cwd.to_owned(), d.clone());
        let head = read_head(&d.git_dir).map_or(HeadRef::Unknown, |h| parse_head(&h));
        Ok(Some((d, head)))
    }

    /// The branch `head` names; reftable's placeholder asks git.
    fn branch(&mut self, cwd: &str, key: &str, head: HeadRef) -> Result<Branch, ContextRetry> {
        Ok(match head {
            HeadRef::Branch(name) => Branch::Named(name),
            HeadRef::Detached(id) => Branch::Detached(id.chars().take(7).collect()),
            HeadRef::Placeholder => self.ask_branch(cwd, key)?,
            HeadRef::Unknown => Branch::Unknown,
        })
    }

    /// `git rev-parse --abbrev-ref HEAD`: a branch name, or `HEAD` when
    /// detached (then the short id). An unborn branch exits 128: `Unknown`.
    fn ask_branch(&mut self, cwd: &str, key: &str) -> Result<Branch, ContextRetry> {
        match self.runner.run(key, cwd, &["--abbrev-ref", "HEAD"]) {
            RunOutcome::Output { code: 0, stdout } => match one_word(&stdout) {
                Some("HEAD") => self.ask_short_id(cwd, key),
                Some(name) => {
                    self.runner.succeeded(key);
                    Ok(Branch::Named(name.to_owned()))
                }
                None => {
                    self.runner.failed(key);
                    Err(self.unknown(key))
                }
            },
            RunOutcome::Output { .. } => {
                self.runner.succeeded(key);
                Ok(Branch::Unknown)
            }
            _ => Err(self.unknown(key)),
        }
    }

    /// `git rev-parse --short=7 HEAD`: the detached `HEAD`'s short id.
    fn ask_short_id(&mut self, cwd: &str, key: &str) -> Result<Branch, ContextRetry> {
        match self.runner.run(key, cwd, &["--short=7", "HEAD"]) {
            RunOutcome::Output { code: 0, stdout } => match one_word(&stdout) {
                Some(id) if is_short_id(id) => {
                    self.runner.succeeded(key);
                    Ok(Branch::Detached(id.to_owned()))
                }
                _ => {
                    self.runner.failed(key);
                    Err(self.unknown(key))
                }
            },
            RunOutcome::Output { .. } => {
                self.runner.succeeded(key);
                Ok(Branch::Unknown)
            }
            _ => Err(self.unknown(key)),
        }
    }

    fn remember_git_dir(&mut self, repo: RepoId, worktree: Option<String>, git_dir: String) {
        let key = (repo, worktree);
        if self.git_dirs.len() >= MAX_DISCOVERIES && !self.git_dirs.contains_key(&key) {
            self.git_dirs.clear();
        }
        self.git_dirs.insert(key, git_dir);
    }
}

impl Default for GitProvider {
    fn default() -> Self {
        Self::new()
    }
}

impl ContextProvider for GitProvider {
    fn id(&self) -> &'static str {
        "git"
    }

    fn resolve(&mut self, cwd: &str) -> Result<Option<ContextFact>, ContextRetry> {
        if !Path::new(cwd).is_absolute() {
            return Ok(None);
        }
        let Some((d, head)) = self.discover(cwd)? else {
            return Ok(None);
        };
        let branch = self.branch(cwd, &d.common_dir, head)?;
        let repo = RepoId::new(d.common_dir.clone());
        self.remember_git_dir(repo.clone(), d.worktree.clone(), d.git_dir);
        Ok(Some(ContextFact::Git(GitContext {
            repo,
            repo_name: repo_name(&d.common_dir),
            worktree: d.worktree,
            branch,
        })))
    }

    /// `<git dir>/HEAD` for a context this provider reported, plus the
    /// reftable stack lists that exist: `<git dir>/reftable/tables.list` (a
    /// linked worktree keeps its own `HEAD` there, and in reftable its `HEAD`
    /// file never changes) and `<common dir>/reftable/tables.list` (the
    /// branches). The two are one file in the main worktree, listed once.
    fn watch(&self, fact: &ContextFact) -> Vec<String> {
        let ContextFact::Git(g) = fact else {
            return Vec::new();
        };
        let mut files = Vec::new();
        let git_dir = self.git_dirs.get(&(g.repo.clone(), g.worktree.clone()));
        if let Some(git_dir) = git_dir {
            files.push(format!("{git_dir}/HEAD"));
        }
        let stacks = git_dir
            .map(String::as_str)
            .into_iter()
            .chain([g.repo.as_str()]);
        for dir in stacks {
            let tables = format!("{dir}/reftable/tables.list");
            if !files.contains(&tables) && Path::new(&tables).is_file() {
                files.push(tables);
            }
        }
        files
    }
}

/// The bytes of `<git_dir>/HEAD`, at most one past [`MAX_HEAD_BYTES`] (so an
/// over-long file is seen as such); `None` if it is not a readable file.
fn read_head(git_dir: &str) -> Option<Vec<u8>> {
    let path = Path::new(git_dir).join("HEAD");
    // Before the open: a FIFO or device is never opened (its open can have effects).
    if !std::fs::metadata(&path).ok()?.is_file() {
        return None;
    }
    // One non-blocking open (never waits), then a check of the open file: it narrows the window
    // after the check above and guards what is read (a file swapped in is checked again).
    let file = jetty_platform::open_read_nonblocking(&path).ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let limit = u64::try_from(MAX_HEAD_BYTES + 1).unwrap_or(u64::MAX);
    let mut bytes = Vec::new();
    file.take(limit).read_to_end(&mut bytes).ok()?;
    Some(bytes)
}

/// The output's only line when it is one word (no spaces or control
/// characters), else `None`.
fn one_word(stdout: &str) -> Option<&str> {
    let line = stdout.strip_suffix('\n').unwrap_or(stdout);
    let ok = !line.is_empty() && !line.chars().any(|c| c.is_whitespace() || c.is_control());
    ok.then_some(line)
}

/// An abbreviated object id: 4 to 64 hex digits.
fn is_short_id(id: &str) -> bool {
    (4..=64).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_hexdigit())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_defaults_match_the_constants() {
        let cfg = GitConfig::from_env();
        assert_eq!(cfg.program, PathBuf::from("git"));
        assert_eq!(cfg.timeout, Duration::from_secs(2));
        assert_eq!(cfg.backoff_start, Duration::from_secs(5));
        assert_eq!(cfg.backoff_max, Duration::from_secs(300));
        assert_eq!(cfg.recheck, Duration::from_secs(60));
        assert_eq!(MAX_GIT_OUTPUT, 65_536);
        assert_eq!(MAX_HEAD_BYTES, 4096);
        assert_eq!(MAX_GIT_CHILDREN, 1);
        assert_eq!(MAX_DISCOVERIES, 256);
        assert_eq!(GitProvider::new().id(), "git");
    }

    #[test]
    fn one_word_takes_a_single_clean_line() {
        assert_eq!(one_word("topic\n"), Some("topic"));
        assert_eq!(one_word("feat/x"), Some("feat/x"));
        assert_eq!(one_word(""), None);
        assert_eq!(one_word("\n"), None);
        assert_eq!(one_word("a\nb\n"), None);
        assert_eq!(one_word("a b\n"), None);
        assert!(is_short_id("abc1234"));
        assert!(!is_short_id("abc"));
        assert!(!is_short_id("xyz1234"));
    }
}
