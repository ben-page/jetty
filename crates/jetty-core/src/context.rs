//! Terminal context: what a terminal's working folder belongs to (today, a git repository).
//!
//! Pure data. Providers in adapter crates resolve it; the model only stores and compares it.

use crate::ids::TerminalId;

/// A repository's identity: its common git directory, absolute, so every worktree of a repo has the same id.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct RepoId(String);

impl RepoId {
    /// An id from the repo's absolute common git directory.
    #[must_use]
    pub fn new(common_dir: String) -> Self {
        Self(common_dir)
    }

    /// The common git directory this id wraps.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// What `HEAD` points at.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Branch {
    /// On a branch, by short name.
    Named(String),
    /// Detached; holds an abbreviated object id.
    Detached(String),
    /// Not known.
    #[default]
    Unknown,
}

/// A terminal's place in a git repository.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitContext {
    /// The repository.
    pub repo: RepoId,
    /// A display name for the repository.
    pub repo_name: String,
    /// The worktree root; `None` for a bare repo or inside the git dir.
    pub worktree: Option<String>,
    /// The checked-out branch.
    pub branch: Branch,
}

/// One fact a provider found about a folder.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ContextFact {
    /// The folder is in a git repository.
    Git(GitContext),
}

/// Everything known about a terminal's folder.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TerminalContext {
    /// The git context, if the folder is in a repository.
    pub git: Option<GitContext>,
}

impl TerminalContext {
    /// Combines facts; the last fact of each kind wins.
    #[must_use]
    #[allow(clippy::needless_pass_by_value)] // the contract takes the facts by value
    pub fn from_facts(facts: Vec<ContextFact>) -> Self {
        let mut out = Self::default();
        for fact in facts {
            match fact {
                ContextFact::Git(g) => out.git = Some(g),
            }
        }
        out
    }
}

/// What a context request is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ContextKey {
    /// A terminal.
    Terminal(TerminalId),
    /// A one-off lookup for a folder that has no terminal yet.
    Probe(u64),
}

/// What a new context changed for a terminal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContextChange {
    /// The terminal had no context before.
    pub first: bool,
    /// The repository differs from the previous one (including entering or leaving one).
    pub repo_changed: bool,
    /// The new git context, when the terminal moved into another repo and a move to its workspace is worth offering
    /// (and would be accepted).
    pub offer: Option<GitContext>,
}

#[cfg(test)]
mod tests {
    use super::*;

    pub fn git(repo: &str, worktree: &str, branch: &str) -> GitContext {
        GitContext {
            repo: RepoId::new(format!("{repo}/.git")),
            repo_name: repo.rsplit('/').next().unwrap_or(repo).to_owned(),
            worktree: Some(worktree.to_owned()),
            branch: Branch::Named(branch.to_owned()),
        }
    }

    #[test]
    fn from_facts_keeps_the_git_fact() {
        let a = git("/r/a", "/r/a", "main");
        let b = git("/r/b", "/r/b", "dev");
        assert_eq!(
            TerminalContext::from_facts(vec![]),
            TerminalContext::default()
        );
        let ctx =
            TerminalContext::from_facts(vec![ContextFact::Git(a), ContextFact::Git(b.clone())]);
        assert_eq!(ctx.git, Some(b));
        assert_eq!(RepoId::new("/x/.git".into()).as_str(), "/x/.git");
        assert_eq!(Branch::default(), Branch::Unknown);
    }
}
