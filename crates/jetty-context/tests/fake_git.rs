//! The defensive git wrapper, checked with scripted fake gits.
#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

mod common;

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use common::{
    FakeClock, canon, clean_env, config, counting_git, git, install_script, line_count,
    repo_with_commit,
};
use jetty_context::{GitProvider, HostConfig, HostSpawner};
use jetty_core::{
    Branch, ContextFact, ContextKey, ContextProvider, ContextRetry, ContextSink, ContextSpawner,
    TerminalContext, TerminalId,
};

/// A folder `root` holding a git dir `root/.git` whose `HEAD` is `head`.
fn fake_repo(tmp: &Path, name: &str, head: &str) -> (String, String) {
    let root = tmp.join(name);
    std::fs::create_dir_all(root.join(".git")).unwrap();
    std::fs::write(root.join(".git/HEAD"), head).unwrap();
    let root = canon(&root);
    let git_dir = format!("{root}/.git");
    (root, git_dir)
}

/// Shell that prints the five-line discovery of a worktree at `root`.
fn discovery(root: &str, git_dir: &str) -> String {
    format!("printf '%s\\n' '{git_dir}' '{git_dir}' false true '{root}'")
}

fn branch(p: &mut GitProvider, cwd: &str) -> Branch {
    match p.resolve(cwd) {
        Ok(Some(ContextFact::Git(g))) => g.branch,
        other => panic!("no git context for {cwd}: {other:?}"),
    }
}

/// An unknown answer with `n` milliseconds left.
fn unknown(n: u64) -> Result<Option<ContextFact>, ContextRetry> {
    Err(ContextRetry { after: ms(n) })
}

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

/// The subcommand of a logged argv: the first word after the global options.
fn subcommand(argv: &str) -> Option<String> {
    let mut words = argv.split(' ');
    while let Some(w) = words.next() {
        match w {
            "--no-pager" => {}
            "-c" | "-C" => {
                words.next();
            }
            other => return Some(other.to_owned()),
        }
    }
    None
}

#[test]
fn only_rev_parse_is_ever_run() {
    let tmp = tempfile::tempdir().unwrap();
    let log = tmp.path().join("argv");
    let program = counting_git(tmp.path(), &log);
    let mut p = GitProvider::with_config(config(&program, &FakeClock::new()));

    let plain = tmp.path().join("plain");
    repo_with_commit(&plain);
    assert_eq!(branch(&mut p, &canon(&plain)), Branch::Named("main".into()));

    let detached = tmp.path().join("detached");
    repo_with_commit(&detached);
    git(&detached, &["checkout", "-q", "--detach"]);
    assert!(matches!(
        branch(&mut p, &canon(&detached)),
        Branch::Detached(_)
    ));

    let unborn = tmp.path().join("unborn");
    std::fs::create_dir_all(&unborn).unwrap();
    git(&unborn, &["init", "-q"]);
    assert_eq!(
        branch(&mut p, &canon(&unborn)),
        Branch::Named("main".into())
    );

    // Reftable (git 2.45+): the branch, detached and unborn fallbacks.
    let rt = tmp.path().join("rt");
    std::fs::create_dir_all(&rt).unwrap();
    let reftable = std::process::Command::new("git")
        .args([
            "-c",
            "init.defaultBranch=main",
            "init",
            "-q",
            "--ref-format=reftable",
        ])
        .arg(&rt)
        .env_clear()
        .envs(clean_env())
        .status()
        .unwrap()
        .success();
    if reftable {
        assert_eq!(branch(&mut p, &canon(&rt)), Branch::Unknown);
        git(&rt, &["commit", "-q", "--allow-empty", "-m", "first"]);
        assert_eq!(branch(&mut p, &canon(&rt)), Branch::Named("main".into()));
        git(&rt, &["checkout", "-q", "--detach"]);
        assert!(matches!(branch(&mut p, &canon(&rt)), Branch::Detached(_)));
    } else {
        println!("reftable scenario skipped: this git has no reftable format");
    }

    let text = std::fs::read_to_string(&log).unwrap();
    let lines: Vec<&str> = text.lines().collect();
    assert!(lines.len() >= 3, "{lines:?}");
    for argv in &lines {
        assert!(
            argv.starts_with("--no-pager -c core.fsmonitor=false -c color.ui=false -C /"),
            "{argv}"
        );
        assert_eq!(subcommand(argv).as_deref(), Some("rev-parse"), "{argv}");
    }
    if reftable {
        assert!(lines.iter().any(|l| l.contains("--abbrev-ref HEAD")));
        assert!(lines.iter().any(|l| l.contains("--short=7 HEAD")));
    }
}

#[test]
fn git_runs_with_a_clean_environment() {
    let tmp = tempfile::tempdir().unwrap();
    let (root, git_dir) = fake_repo(tmp.path(), "r", "ref: refs/heads/main\n");
    let out = canon(tmp.path());
    let program = tmp.path().join("fake-git");
    install_script(
        &program,
        &format!(
            "env > '{out}/env'\n\
             readlink /proc/$$/fd/0 > '{out}/stdin'\n\
             if read -r line; then echo data; else echo eof; fi > '{out}/stdin-read'\n\
             readlink /proc/$$/fd/2 > '{out}/stderr'\n\
             echo noise >&2\n\
             echo \"$*\" > '{out}/argv'\n\
             {}",
            discovery(&root, &git_dir)
        ),
    );
    let mut cfg = config(&program, &FakeClock::new());
    let replaced = ["HOME", "XDG_CONFIG_HOME", "LC_ALL"];
    let mut env: Vec<(OsString, OsString)> = clean_env()
        .into_iter()
        .filter(|(k, _)| !replaced.iter().any(|r| k == r))
        .collect();
    for (k, v) in [
        ("GIT_DIR", "/bogus"),
        ("GIT_WORK_TREE", "/bogus"),
        ("GIT_PAGER", "less"),
        ("GIT_TERMINAL_PROMPT", "1"),
        ("HOME", "/fake/home"),
        ("XDG_CONFIG_HOME", "/fake/xdg"),
        ("LC_ALL", "de_DE.UTF-8"),
    ] {
        env.push((k.into(), v.into()));
    }
    cfg.env = env;
    let mut p = GitProvider::with_config(cfg);
    assert_eq!(branch(&mut p, &root), Branch::Named("main".into()));

    let read = |f: &str| std::fs::read_to_string(tmp.path().join(f)).unwrap();
    let env = read("env");
    let vars: Vec<&str> = env.lines().collect();
    assert!(!vars.iter().any(|l| l.starts_with("GIT_DIR=")), "{env}");
    assert!(
        !vars.iter().any(|l| l.starts_with("GIT_WORK_TREE=")),
        "{env}"
    );
    for want in [
        "GIT_TERMINAL_PROMPT=0",
        "GIT_OPTIONAL_LOCKS=0",
        "GIT_PAGER=cat",
        "LC_ALL=C",
        "HOME=/fake/home",
        "XDG_CONFIG_HOME=/fake/xdg",
    ] {
        assert!(vars.contains(&want), "missing {want} in {env}");
    }
    let git_vars: Vec<&&str> = vars.iter().filter(|l| l.starts_with("GIT_")).collect();
    assert_eq!(
        git_vars.len(),
        3,
        "only the fixed GIT_ variables: {git_vars:?}"
    );
    assert_eq!(read("stdin").trim(), "/dev/null");
    assert_eq!(read("stdin-read").trim(), "eof");
    assert_eq!(read("stderr").trim(), "/dev/null");
    let argv = read("argv");
    assert!(argv.starts_with("--no-pager "), "{argv}");
    assert!(
        argv.contains(" rev-parse --path-format=absolute "),
        "{argv}"
    );
}

/// Field 19 (nice) of a `/proc/.../stat` line.
fn nice_of(stat: &str) -> i32 {
    let after_comm = &stat[stat.rfind(')').unwrap() + 1..];
    after_comm
        .split_whitespace()
        .nth(16)
        .unwrap()
        .parse()
        .unwrap()
}

#[test]
fn git_runs_at_lower_priority() {
    let tmp = tempfile::tempdir().unwrap();
    let (root, git_dir) = fake_repo(tmp.path(), "r", "ref: refs/heads/main\n");
    let out = canon(tmp.path());
    let program = tmp.path().join("fake-git");
    install_script(
        &program,
        &format!(
            "cat /proc/$$/stat > '{out}/stat'\n{}",
            discovery(&root, &git_dir)
        ),
    );
    let main_nice = nice_of(&std::fs::read_to_string("/proc/thread-self/stat").unwrap());
    let cfg = config(&program, &FakeClock::new());
    std::thread::spawn(move || {
        jetty_platform::lower_thread_priority(10).unwrap();
        let mut p = GitProvider::with_config(cfg);
        assert_eq!(branch(&mut p, &root), Branch::Named("main".into()));
    })
    .join()
    .unwrap();
    let stat = std::fs::read_to_string(tmp.path().join("stat")).unwrap();
    assert_eq!(nice_of(&stat), main_nice.max(10));
}

#[test]
fn hung_git_is_killed_and_reaped() {
    let tmp = tempfile::tempdir().unwrap();
    let (root, _) = fake_repo(tmp.path(), "r", "ref: refs/heads/main\n");
    let pid_file = tmp.path().join("pid");
    let program = tmp.path().join("fake-git");
    install_script(
        &program,
        &format!("echo $$ > '{}'\nexec sleep 30", pid_file.display()),
    );
    // The fake writes its pid before it hangs. A 1 s timeout leaves a loaded
    // machine ample time for `sh` to start and write it (writing it takes
    // milliseconds), and the hang itself is 30 s, far past every bound here.
    let timeout = Duration::from_secs(1);
    let mut cfg = config(&program, &FakeClock::new());
    cfg.timeout = timeout;
    let mut p = GitProvider::with_config(cfg);
    let start = Instant::now();
    assert_eq!(p.resolve(&root), unknown(5_000));
    let took = start.elapsed();
    assert!(took >= timeout, "returned before the timeout: {took:?}");
    assert!(took < timeout + Duration::from_secs(1), "{took:?}");
    let pid = std::fs::read_to_string(&pid_file)
        .expect("the fake did not write its pid within the 1 s timeout");
    assert!(!pid.trim().is_empty(), "empty pid file");
    let proc_dir = PathBuf::from(format!("/proc/{}", pid.trim()));
    assert!(!proc_dir.exists(), "{} still exists", proc_dir.display());
}

/// A fake that reads the word in `mode`, counts its run, then acts on the
/// word: `ok` prints a discovery whose git and common dir are the folder
/// itself (so the back-off key stays the folder) and whose `HEAD` is missing
/// (so every resolve discovers again); anything else runs `fail`. `mode` is
/// read before the count grows, so a run already counted acts on the word it
/// read then, never on one written after.
fn moody_git(tmp: &Path, folder: &str, fail: &str) -> (PathBuf, PathBuf, PathBuf) {
    let count = tmp.join("count");
    let mode = tmp.join("mode");
    let program = tmp.join("fake-git");
    install_script(
        &program,
        &format!(
            "m=\"$(cat '{mode}' 2>/dev/null)\"\n\
             echo x >> '{count}'\n\
             case \"$m\" in\n\
             ok) printf '%s\\n' '{folder}' '{folder}' false false ;;\n\
             *) {fail} ;;\n\
             esac",
            count = count.display(),
            mode = mode.display(),
        ),
    );
    (program, count, mode)
}

#[test]
fn crashing_git_gives_no_context_and_backs_off() {
    let tmp = tempfile::tempdir().unwrap();
    let folder = tmp.path().join("f");
    std::fs::create_dir_all(&folder).unwrap();
    let folder = canon(&folder);
    let (program, count, mode) = moody_git(tmp.path(), &folder, "kill -SEGV $$");
    let clock = FakeClock::new();
    let mut p = GitProvider::with_config(config(&program, &clock));
    let at = |ms: u64, p: &mut GitProvider| {
        clock.set_ms(ms);
        p.resolve(&folder)
    };

    assert_eq!(at(0, &mut p), unknown(5_000));
    assert_eq!(line_count(&count), 1);
    assert_eq!(at(4_999, &mut p), unknown(1));
    assert_eq!(line_count(&count), 1);
    assert_eq!(at(5_000, &mut p), unknown(10_000));
    assert_eq!(line_count(&count), 2);
    assert_eq!(at(5_000, &mut p), unknown(10_000));
    assert_eq!(at(14_999, &mut p), unknown(1));
    assert_eq!(line_count(&count), 2);

    // A success resets the back-off: the next failure waits 5 s again, not 20 s.
    std::fs::write(&mode, "ok").unwrap();
    let fact = at(15_000, &mut p)
        .expect("a working git answers")
        .expect("a working git gives context");
    let ContextFact::Git(g) = fact else {
        panic!("{fact:?}")
    };
    assert_eq!(g.branch, Branch::Unknown);
    assert_eq!(line_count(&count), 3);
    std::fs::write(&mode, "crash").unwrap();
    assert_eq!(at(15_000, &mut p), unknown(5_000));
    assert_eq!(line_count(&count), 4);
    assert_eq!(at(19_999, &mut p), unknown(1));
    assert_eq!(line_count(&count), 4);
    assert_eq!(at(20_000, &mut p), unknown(10_000));
    assert_eq!(line_count(&count), 5);
}

#[test]
fn garbage_output_gives_no_context_and_backs_off() {
    let tmp = tempfile::tempdir().unwrap();
    let folder = tmp.path().join("f");
    std::fs::create_dir_all(&folder).unwrap();
    let folder = canon(&folder);
    let (program, count, mode) = moody_git(
        tmp.path(),
        &folder,
        "if [ \"$(cat \"$0.mode\" 2>/dev/null)\" = two ]; then printf '/a\\n/b\\n'; \
         else head -c 256 /dev/urandom; fi",
    );
    let two = PathBuf::from(format!("{}.mode", program.display()));
    std::fs::write(&mode, "garbage").unwrap();
    let clock = FakeClock::new();
    let mut p = GitProvider::with_config(config(&program, &clock));
    let at = |ms: u64, p: &mut GitProvider| {
        clock.set_ms(ms);
        p.resolve(&folder)
    };

    assert_eq!(at(0, &mut p), unknown(5_000));
    assert_eq!(line_count(&count), 1);
    assert_eq!(at(4_999, &mut p), unknown(1));
    assert_eq!(line_count(&count), 1);
    std::fs::write(&two, "two").unwrap();
    assert_eq!(at(5_000, &mut p), unknown(10_000));
    assert_eq!(line_count(&count), 2);
    assert_eq!(at(14_999, &mut p), unknown(1));
    assert_eq!(line_count(&count), 2);
    assert_eq!(at(15_000, &mut p), unknown(20_000));
    assert_eq!(line_count(&count), 3);
}

// `missing_git_gives_no_context_and_is_rechecked_later` is in
// `tests/missing_git.rs`: it captures `tracing` output, and its `info`
// callsite must not be hit concurrently by another test in the same process
// (tracing caches callsite interest process-wide).

#[test]
fn unexecutable_git_is_treated_as_missing() {
    let tmp = tempfile::tempdir().unwrap();
    let (root, _) = fake_repo(tmp.path(), "r", "ref: refs/heads/main\n");
    let program = tmp.path().join("fake-git");
    std::fs::write(&program, "#!/bin/sh\nexit 0\n").unwrap();
    let count = tmp.path().join("count");
    let clock = FakeClock::new();
    let mut p = GitProvider::with_config(config(&program, &clock));
    assert_eq!(p.resolve(&root), unknown(60_000));
    install_script(
        &program,
        &format!("echo x >> '{}'\nexit 128", count.display()),
    );
    clock.set_ms(59_999);
    assert_eq!(p.resolve(&root), unknown(1));
    assert_eq!(line_count(&count), 0);
    clock.set_ms(60_000);
    assert_eq!(p.resolve(&root), Ok(None));
    assert_eq!(line_count(&count), 1);
}

#[test]
fn not_a_repo_is_not_a_failure() {
    let tmp = tempfile::tempdir().unwrap();
    let (root, _) = fake_repo(tmp.path(), "r", "ref: refs/heads/main\n");
    let count = tmp.path().join("count");
    let program = tmp.path().join("fake-git");
    install_script(
        &program,
        &format!("echo x >> '{}'\nexit 128", count.display()),
    );
    let mut p = GitProvider::with_config(config(&program, &FakeClock::new()));
    assert_eq!(p.resolve(&root), Ok(None));
    assert_eq!(p.resolve(&root), Ok(None));
    assert_eq!(line_count(&count), 2);
}

#[test]
fn reftable_fallback_uses_abbrev_ref() {
    let tmp = tempfile::tempdir().unwrap();
    let (root, git_dir) = fake_repo(tmp.path(), "r", "ref: refs/heads/.invalid\n");
    let mode = tmp.path().join("mode");
    let program = tmp.path().join("fake-git");
    install_script(
        &program,
        &format!(
            "m=$(cat '{mode}')\n\
             case \"$*\" in\n\
             *'--abbrev-ref HEAD'*) case $m in branch) echo topic ;; detached) echo HEAD ;; *) exit 128 ;; esac ;;\n\
             *'--short=7 HEAD'*) echo abc1234 ;;\n\
             *) {} ;;\n\
             esac",
            discovery(&root, &git_dir),
            mode = mode.display(),
        ),
    );
    let mut p = GitProvider::with_config(config(&program, &FakeClock::new()));
    std::fs::write(&mode, "branch").unwrap();
    assert_eq!(branch(&mut p, &root), Branch::Named("topic".into()));
    std::fs::write(&mode, "detached").unwrap();
    assert_eq!(branch(&mut p, &root), Branch::Detached("abc1234".into()));
    std::fs::write(&mode, "unborn").unwrap();
    assert_eq!(branch(&mut p, &root), Branch::Unknown);
}

#[test]
fn a_failed_branch_lookup_is_unknown_and_a_clean_exit_is_an_unknown_branch() {
    let tmp = tempfile::tempdir().unwrap();
    let (root, git_dir) = fake_repo(tmp.path(), "r", "ref: refs/heads/.invalid\n");
    let mode = tmp.path().join("mode");
    let program = tmp.path().join("fake-git");
    install_script(
        &program,
        &format!(
            "m=$(cat '{mode}')\n\
             case \"$*\" in\n\
             *'--abbrev-ref HEAD'*) case $m in crash) kill -SEGV $$ ;; detached) echo HEAD ;; garbage) echo 'two words' ;; *) exit 128 ;; esac ;;\n\
             *'--short=7 HEAD'*) kill -SEGV $$ ;;\n\
             *) {} ;;\n\
             esac",
            discovery(&root, &git_dir),
            mode = mode.display(),
        ),
    );
    let clock = FakeClock::new();
    let mut p = GitProvider::with_config(config(&program, &clock));
    let mut at = |ms: u64, mode_name: &str| {
        std::fs::write(&mode, mode_name).unwrap();
        clock.set_ms(ms);
        p.resolve(&root)
    };

    // A clean non-zero exit is an answer: the repository with an unknown branch.
    assert!(matches!(
        at(0, "unborn"),
        Ok(Some(ContextFact::Git(g))) if g.branch == Branch::Unknown
    ));
    // A crash is unknown, and the back-off time is what is left.
    assert_eq!(at(0, "crash"), unknown(5_000));
    assert_eq!(at(1_000, "crash"), unknown(4_000));
    // After it, output that is not understood backs off longer.
    assert_eq!(at(5_000, "garbage"), unknown(10_000));
    // The detached short-id lookup failing is unknown too.
    assert_eq!(at(15_000, "detached"), unknown(20_000));
}

#[test]
fn one_git_child_at_a_time() {
    let tmp = tempfile::tempdir().unwrap();
    let (root, git_dir) = fake_repo(tmp.path(), "r", "ref: refs/heads/.invalid\n");
    let log = tmp.path().join("log");
    let program = tmp.path().join("fake-git");
    install_script(
        &program,
        &format!(
            "echo \"start $$\" >> '{log}'\nsleep 0.05\n\
             case \"$*\" in *--abbrev-ref*) echo topic ;; *) {} ;; esac\n\
             echo \"end $$\" >> '{log}'",
            discovery(&root, &git_dir),
            log = log.display(),
        ),
    );
    let mut p = GitProvider::with_config(config(&program, &FakeClock::new()));
    assert_eq!(branch(&mut p, &root), Branch::Named("topic".into()));
    assert_eq!(branch(&mut p, &root), Branch::Named("topic".into()));
    let text = std::fs::read_to_string(&log).unwrap();
    let lines: Vec<&str> = text.lines().collect();
    // Discovery, then one --abbrev-ref per resolve.
    assert_eq!(lines.len(), 6, "{text}");
    for pair in lines.chunks(2) {
        let (start, end) = (pair[0], pair[1]);
        assert!(start.starts_with("start "), "{text}");
        assert_eq!(end, start.replacen("start", "end", 1), "{text}");
    }
}

#[test]
fn oversized_output_is_capped() {
    let tmp = tempfile::tempdir().unwrap();
    let (root, git_dir) = fake_repo(tmp.path(), "r", "ref: refs/heads/main\n");
    let done = tmp.path().join("done");
    let program = tmp.path().join("fake-git");
    // 200 KB after the discovery: more than a pipe holds, so the fake only
    // finishes if the wrapper keeps reading past its 64 KiB cap.
    install_script(
        &program,
        &format!(
            "{}\nhead -c 200000 /dev/zero | tr '\\0' x\necho done > '{}'",
            discovery(&root, &git_dir),
            done.display()
        ),
    );
    let mut p = GitProvider::with_config(config(&program, &FakeClock::new()));
    assert_eq!(branch(&mut p, &root), Branch::Named("main".into()));
    assert!(done.exists(), "the fake was killed before it finished");
}

/// Sends every context it is given to a channel.
struct ChannelSink(crossbeam_channel::Sender<(ContextKey, TerminalContext)>);

impl ContextSink for ChannelSink {
    fn context(&self, key: ContextKey, ctx: TerminalContext) {
        let _ = self.0.send((key, ctx));
    }
}

#[test]
fn git_that_fails_once_sends_one_context() {
    let tmp = tempfile::tempdir().unwrap();
    let folder = tmp.path().join("proj");
    std::fs::create_dir_all(&folder).unwrap();
    let folder = canon(&folder);
    let (program, count, mode) = moody_git(tmp.path(), &folder, "kill -SEGV $$");
    let mut cfg = config(&program, &FakeClock::new());
    cfg.now = std::sync::Arc::new(Instant::now);
    cfg.backoff_start = Duration::from_millis(30);
    let host_cfg = HostConfig::new(Duration::from_millis(50), Duration::from_millis(50));
    let spawner = HostSpawner::new(vec![Box::new(GitProvider::with_config(cfg))], host_cfg);
    let (tx, rx) = crossbeam_channel::unbounded();
    let host = Box::new(spawner).start(std::sync::Arc::new(ChannelSink(tx)));

    let key = ContextKey::Terminal(TerminalId::from(1));
    host.locate(key, folder.clone());
    // The first run fails; once it has, the git works.
    let deadline = Instant::now() + Duration::from_secs(5);
    while line_count(&count) == 0 {
        assert!(Instant::now() < deadline, "git was never run");
        std::thread::sleep(Duration::from_millis(5));
    }
    std::fs::write(&mode, "ok").unwrap();

    let (got, ctx) = rx
        .recv_timeout(Duration::from_secs(5))
        .expect("a context after the retry");
    assert_eq!(got, key);
    let g = ctx.git.as_ref().expect("the repository");
    assert_eq!(g.repo.as_str(), folder);
    // Nothing else follows: the failed lookup sent no empty context first and the retry adds no second one.
    assert!(rx.recv_timeout(Duration::from_millis(400)).is_err());
    // The context came from a retry, after a failed first run.
    assert!(line_count(&count) >= 2, "{} runs", line_count(&count));
}

#[test]
fn a_git_dir_with_a_newline_claims_no_other_repository() {
    let tmp = tempfile::tempdir().unwrap();
    let (root, _) = fake_repo(tmp.path(), "r", "ref: refs/heads/main\n");
    // A git dir whose name holds lines that read as another repository's
    // answer: the output has too many lines to be trusted.
    let (other, other_git) = fake_repo(tmp.path(), "other", "ref: refs/heads/evil\n");
    let dir = format!("{other_git}\n{other_git}\nfalse\ntrue\n{other}");
    let program = tmp.path().join("fake-git");
    install_script(
        &program,
        &format!("printf '%s\\n' '{dir}' '{dir}' false true '{root}'"),
    );
    let mut p = GitProvider::with_config(config(&program, &FakeClock::new()));
    let got = p.resolve(&root);
    assert!(got.is_err(), "a wrong repository was accepted: {got:?}");
}

/// Resolves `cwd` on a helper thread: a hang fails the test instead of
/// stalling it.
fn resolve_within(mut p: GitProvider, cwd: &str) -> Result<Option<ContextFact>, ContextRetry> {
    let (tx, rx) = std::sync::mpsc::channel();
    let cwd = cwd.to_owned();
    std::thread::spawn(move || {
        let _ = tx.send(p.resolve(&cwd));
    });
    rx.recv_timeout(Duration::from_secs(10))
        .expect("resolve blocked")
}

#[test]
fn a_fifo_at_head_never_blocks() {
    let tmp = tempfile::tempdir().unwrap();
    let (root, git_dir) = fake_repo(tmp.path(), "r", "x");
    let head = format!("{git_dir}/HEAD");
    std::fs::remove_file(&head).unwrap();
    let ok = std::process::Command::new("mkfifo")
        .arg(&head)
        .status()
        .unwrap();
    assert!(ok.success());
    let program = tmp.path().join("fake-git");
    install_script(&program, &discovery(&root, &git_dir));
    let p = GitProvider::with_config(config(&program, &FakeClock::new()));
    let got = resolve_within(p, &root);
    assert!(
        matches!(got, Ok(Some(ContextFact::Git(ref g))) if g.branch == Branch::Unknown),
        "{got:?}"
    );

    // A folder at HEAD is no HEAD either.
    let (root, git_dir) = fake_repo(tmp.path(), "d", "x");
    let head = format!("{git_dir}/HEAD");
    std::fs::remove_file(&head).unwrap();
    std::fs::create_dir(&head).unwrap();
    install_script(&program, &discovery(&root, &git_dir));
    let p = GitProvider::with_config(config(&program, &FakeClock::new()));
    let got = resolve_within(p, &root);
    assert!(
        matches!(got, Ok(Some(ContextFact::Git(ref g))) if g.branch == Branch::Unknown),
        "{got:?}"
    );

    // A symlink to a regular file is followed.
    let (root, git_dir) = fake_repo(tmp.path(), "s", "x");
    let head = format!("{git_dir}/HEAD");
    let real = tmp.path().join("real-head");
    std::fs::write(&real, "ref: refs/heads/linked\n").unwrap();
    std::fs::remove_file(&head).unwrap();
    std::os::unix::fs::symlink(&real, &head).unwrap();
    install_script(&program, &discovery(&root, &git_dir));
    let p = GitProvider::with_config(config(&program, &FakeClock::new()));
    let got = resolve_within(p, &root);
    assert!(
        matches!(got, Ok(Some(ContextFact::Git(ref g))) if g.branch == Branch::Named("linked".into())),
        "{got:?}"
    );
}

/// A `HEAD` that is not a regular file is refused before it is opened: a
/// writer blocked on the FIFO stays blocked, since no reader ever attached.
#[test]
fn a_non_regular_head_is_not_opened() {
    let tmp = tempfile::tempdir().unwrap();
    let (root, git_dir) = fake_repo(tmp.path(), "r", "x");
    let head = format!("{git_dir}/HEAD");
    std::fs::remove_file(&head).unwrap();
    let made = std::process::Command::new("mkfifo")
        .arg(&head)
        .status()
        .unwrap();
    assert!(made.success());
    let writer_path = head.clone();
    let writer = std::thread::spawn(move || {
        // Blocks until some reader opens the FIFO.
        std::fs::OpenOptions::new().write(true).open(writer_path)
    });
    // Let the writer reach its open; a regression is caught either way
    // only if it did, so this is the one place a short pause is needed.
    std::thread::sleep(Duration::from_millis(100));
    let program = tmp.path().join("fake-git");
    install_script(&program, &discovery(&root, &git_dir));
    let p = GitProvider::with_config(config(&program, &FakeClock::new()));
    let _ = resolve_within(p, &root);
    // A reader that opened would release the writer within moments.
    let deadline = Instant::now() + Duration::from_millis(300);
    while !writer.is_finished() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    let opened = writer.is_finished();
    // Release the writer so the test ends.
    let _reader = jetty_platform::open_read_nonblocking(Path::new(&head)).unwrap();
    writer.join().unwrap().unwrap();
    assert!(!opened, "HEAD was opened although it is a FIFO");
}
