//! The git provider against the real `git`.
#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

mod common;

use std::path::Path;
use std::process::Command;

use common::{FakeClock, canon, config, counting_git, git, line_count, repo_with_commit};
use jetty_context::GitProvider;
use jetty_core::{Branch, ContextFact, ContextProvider, GitContext};

fn ctx(p: &mut GitProvider, dir: &Path) -> GitContext {
    let cwd = canon(dir);
    match p.resolve(&cwd) {
        Ok(Some(ContextFact::Git(g))) => g,
        other => panic!("no git context for {cwd}: {other:?}"),
    }
}

fn named(b: &str) -> Branch {
    Branch::Named(b.to_owned())
}

#[test]
fn plain_repo_has_repo_worktree_and_branch() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("myrepo");
    repo_with_commit(&root);
    std::fs::create_dir_all(root.join("a/b")).unwrap();
    let mut p = GitProvider::new();
    let g = ctx(&mut p, &root.join("a/b"));
    assert_eq!(g.repo_name, "myrepo");
    assert_eq!(g.repo.as_str(), format!("{}/.git", canon(&root)));
    assert_eq!(g.worktree, Some(canon(&root)));
    assert_eq!(g.branch, named("main"));
}

#[test]
fn worktrees_share_one_repo() {
    let tmp = tempfile::tempdir().unwrap();
    let main = tmp.path().join("main");
    repo_with_commit(&main);
    git(&main, &["worktree", "add", "-q", "../wt", "-b", "feat"]);
    let wt = tmp.path().join("wt");
    let mut p = GitProvider::new();
    let a = ctx(&mut p, &main);
    let b = ctx(&mut p, &wt);
    assert_eq!(a.repo, b.repo);
    assert_eq!(a.repo_name, "main");
    assert_eq!(b.repo_name, "main");
    assert_eq!(a.worktree, Some(canon(&main)));
    assert_eq!(b.worktree, Some(canon(&wt)));
    assert_eq!(a.branch, named("main"));
    assert_eq!(b.branch, named("feat"));
}

#[test]
fn submodule_is_its_own_repo() {
    let tmp = tempfile::tempdir().unwrap();
    let other = tmp.path().join("other");
    repo_with_commit(&other);
    let sup = tmp.path().join("super");
    repo_with_commit(&sup);
    git(
        &sup,
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            "-q",
            other.to_str().unwrap(),
            "sub",
        ],
    );
    git(&sup, &["commit", "-q", "-m", "add sub"]);
    let mut p = GitProvider::new();
    let s = ctx(&mut p, &sup);
    let g = ctx(&mut p, &sup.join("sub"));
    assert_eq!(g.repo_name, "sub");
    assert_ne!(g.repo, s.repo);
    assert_eq!(g.worktree, Some(canon(&sup.join("sub"))));
}

#[test]
fn bare_repo_has_no_worktree() {
    let tmp = tempfile::tempdir().unwrap();
    let bare = tmp.path().join("proj.git");
    std::fs::create_dir_all(&bare).unwrap();
    git(&bare, &["init", "-q", "--bare"]);
    let mut p = GitProvider::new();
    let g = ctx(&mut p, &bare);
    assert_eq!(g.repo_name, "proj");
    assert_eq!(g.worktree, None);
    assert_eq!(g.repo.as_str(), canon(&bare));

    let normal = tmp.path().join("normal");
    repo_with_commit(&normal);
    let w = ctx(&mut p, &normal);
    let inside = ctx(&mut p, &normal.join(".git"));
    assert_eq!(inside.repo, w.repo);
    assert_eq!(inside.worktree, None);
    assert_eq!(inside.branch, named("main"));
}

#[test]
fn detached_head_shows_short_id() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("r");
    repo_with_commit(&root);
    git(&root, &["checkout", "-q", "--detach"]);
    let short = git(&root, &["rev-parse", "--short=7", "HEAD"]);
    let mut p = GitProvider::new();
    let g = ctx(&mut p, &root);
    let Branch::Detached(id) = &g.branch else {
        panic!("not detached: {:?}", g.branch)
    };
    assert_eq!(id.len(), 7);
    assert!(id.chars().all(|c| c.is_ascii_hexdigit()));
    assert_eq!(*id, short);
}

#[test]
fn unborn_branch_is_named() {
    let tmp = tempfile::tempdir().unwrap();
    git(tmp.path(), &["init", "-q"]);
    let mut p = GitProvider::new();
    assert_eq!(ctx(&mut p, tmp.path()).branch, named("main"));
}

/// The installed git's (major, minor) version.
fn git_version() -> (u32, u32) {
    let out = Command::new("git").arg("--version").output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    let ver = text.split_whitespace().nth(2).unwrap();
    let mut parts = ver.split('.').map(|n| n.parse::<u32>().unwrap_or(0));
    (parts.next().unwrap_or(0), parts.next().unwrap_or(0))
}

#[test]
fn reftable_branch_is_read() {
    let v = git_version();
    if v < (2, 45) {
        println!("skipped: git {v:?} is older than 2.45, which has no reftable format");
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("rt");
    std::fs::create_dir_all(&root).unwrap();
    git(&root, &["init", "-q", "--ref-format=reftable"]);
    git(&root, &["commit", "-q", "--allow-empty", "-m", "first"]);
    git(&root, &["switch", "-q", "-c", "topic"]);
    let head = std::fs::read_to_string(root.join(".git/HEAD")).unwrap();
    assert_eq!(head.trim(), "ref: refs/heads/.invalid", "precondition");
    let mut p = GitProvider::new();
    assert_eq!(ctx(&mut p, &root).branch, named("topic"));
    git(&root, &["checkout", "-q", "--detach"]);
    let short = git(&root, &["rev-parse", "--short=7", "HEAD"]);
    assert_eq!(ctx(&mut p, &root).branch, Branch::Detached(short));
}

#[test]
fn branch_switch_is_seen_on_the_next_resolve() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("r");
    repo_with_commit(&root);
    let mut p = GitProvider::new();
    assert_eq!(ctx(&mut p, &root).branch, named("main"));
    git(&root, &["switch", "-q", "-c", "other"]);
    assert_eq!(ctx(&mut p, &root).branch, named("other"));
}

#[test]
fn not_a_repo_is_none() {
    let tmp = tempfile::tempdir().unwrap();
    let status = Command::new("git")
        .env_clear()
        .envs(common::clean_env())
        .arg("-C")
        .arg(tmp.path())
        .args(["rev-parse", "--git-dir"])
        .stderr(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .status()
        .unwrap();
    assert!(!status.success(), "precondition: the temp dir is in a repo");
    let mut p = GitProvider::new();
    assert_eq!(p.resolve(&canon(tmp.path())), Ok(None));
}

#[test]
fn missing_folder_is_none() {
    let tmp = tempfile::tempdir().unwrap();
    let mut p = GitProvider::new();
    let missing = format!("{}/does-not-exist", canon(tmp.path()));
    assert_eq!(p.resolve(&missing), Ok(None));
    assert_eq!(p.resolve(""), Ok(None));
    assert_eq!(p.resolve("relative/path"), Ok(None));
}

#[test]
fn watch_names_head() {
    let tmp = tempfile::tempdir().unwrap();
    let main = tmp.path().join("main");
    repo_with_commit(&main);
    git(&main, &["worktree", "add", "-q", "../wt", "-b", "feat"]);
    let mut p = GitProvider::new();
    let fact = p.resolve(&canon(&main)).unwrap().unwrap();
    let files = p.watch(&fact);
    let head = format!("{}/.git/HEAD", canon(&main));
    assert_eq!(files, vec![head.clone()]);
    assert!(Path::new(&head).is_file());

    // A linked worktree watches its own HEAD, not the main one.
    let fact = p.resolve(&canon(&tmp.path().join("wt"))).unwrap().unwrap();
    let files = p.watch(&fact);
    assert_eq!(
        files,
        vec![format!("{}/.git/worktrees/wt/HEAD", canon(&main))]
    );
    assert!(Path::new(&files[0]).is_file());
}

#[test]
fn watch_names_the_reftable_list() {
    if git_version() < (2, 45) {
        println!("skipped: git older than 2.45 has no reftable format");
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("rt");
    std::fs::create_dir_all(&root).unwrap();
    git(&root, &["init", "-q", "--ref-format=reftable"]);
    let mut p = GitProvider::new();
    let fact = p.resolve(&canon(&root)).unwrap().unwrap();
    let git_dir = format!("{}/.git", canon(&root));
    assert_eq!(
        p.watch(&fact),
        vec![
            format!("{git_dir}/HEAD"),
            format!("{git_dir}/reftable/tables.list")
        ]
    );
}

#[test]
fn reftable_worktree_switch_is_watched() {
    if git_version() < (2, 45) {
        println!("skipped: git older than 2.45 has no reftable format");
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let main = tmp.path().join("main");
    std::fs::create_dir_all(&main).unwrap();
    git(&main, &["init", "-q", "--ref-format=reftable"]);
    git(&main, &["commit", "-q", "--allow-empty", "-m", "first"]);
    git(&main, &["branch", "feat"]);
    git(&main, &["branch", "other"]);
    git(&main, &["worktree", "add", "-q", "../wt", "other"]);
    let wt = tmp.path().join("wt");
    let mut p = GitProvider::new();
    assert_eq!(ctx(&mut p, &wt).branch, named("other"));
    let fact = p.resolve(&canon(&wt)).unwrap().unwrap();
    let files = p.watch(&fact);
    let git_dir = format!("{}/.git/worktrees/wt", canon(&main));
    let own_stack = format!("{git_dir}/reftable/tables.list");
    assert!(files.contains(&own_stack), "{files:?}");
    let mut deduped = files.clone();
    deduped.dedup();
    assert_eq!(deduped, files);

    let before: Vec<Option<Vec<u8>>> = files.iter().map(|f| std::fs::read(f).ok()).collect();
    git(&wt, &["switch", "-q", "feat"]);
    let after: Vec<Option<Vec<u8>>> = files.iter().map(|f| std::fs::read(f).ok()).collect();
    assert_ne!(before, after, "no watched file changed: {files:?}");
    assert_eq!(ctx(&mut p, &wt).branch, named("feat"));
}

#[test]
fn a_known_folder_refreshes_without_spawning() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("r");
    repo_with_commit(&root);
    let count = tmp.path().join("count");
    let program = counting_git(tmp.path(), &count);
    let mut p = GitProvider::with_config(config(&program, &FakeClock::new()));
    assert_eq!(ctx(&mut p, &root).branch, named("main"));
    let first = line_count(&count);
    assert_eq!(first, 1);
    assert_eq!(ctx(&mut p, &root).branch, named("main"));
    git(&root, &["switch", "-q", "-c", "other"]);
    assert_eq!(ctx(&mut p, &root).branch, named("other"));
    assert_eq!(line_count(&count), first);
}
