//! The error a load, a write or a watch returns, and the problem a rule
//! finds before it becomes one.

use std::io;
use std::path::PathBuf;

/// Errors from loading, validating or watching the configuration.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ConfigError {
    /// The file could not be read.
    #[error("{}: {source}", path.display())]
    Io {
        /// File that failed.
        path: PathBuf,
        /// Underlying error.
        source: io::Error,
    },
    /// The file is not valid TOML (`key` is `None`), or a value does not match
    /// the settings schema.
    #[error("{}:{line}:{col}: {message}", path.display())]
    Parse {
        /// File that failed.
        path: PathBuf,
        /// 1-based line.
        line: usize,
        /// 1-based column, in characters.
        col: usize,
        /// The top-level key the error cost; `None` when the file is not TOML.
        key: Option<String>,
        /// Description of the problem.
        message: String,
    },
    /// A value parsed but is out of range or inconsistent.
    #[error("{}:{line}:{col}: {message}", path.display())]
    Invalid {
        /// File that failed.
        path: PathBuf,
        /// 1-based line of the offending key or value.
        line: usize,
        /// 1-based column, in characters.
        col: usize,
        /// The top-level key the error cost.
        key: Option<String>,
        /// Description of the problem.
        message: String,
    },
    /// An edit the writer was asked to make cannot be applied to the file.
    #[error("{}: {message}", path.display())]
    Edit {
        /// File the edit was for.
        path: PathBuf,
        /// Description of the problem.
        message: String,
    },
    /// A key binding or chord is invalid.
    #[error("key binding: {0}")]
    Binding(String),
    /// The file watcher failed.
    #[error("watching {}: {source}", path.display())]
    Watch {
        /// Path being watched.
        path: PathBuf,
        /// Underlying error.
        source: notify::Error,
    },
}

impl ConfigError {
    /// The top-level key the error is about; for a known key, that key kept
    /// its earlier value (its default at start). `None` for an error that is
    /// not about one key: a file that cannot be read or is not TOML, a watch
    /// or a writer error.
    #[must_use]
    pub fn key(&self) -> Option<&str> {
        match self {
            Self::Parse { key, .. } | Self::Invalid { key, .. } => key.as_deref(),
            _ => None,
        }
    }
}

/// One step of a path below a top-level key's value.
#[derive(Clone, Debug)]
pub(crate) enum Seg {
    /// A key of a table.
    Key(String),
    /// An entry of a list.
    Index(usize),
}

impl From<&str> for Seg {
    fn from(key: &str) -> Self {
        Self::Key(key.to_owned())
    }
}

impl From<usize> for Seg {
    fn from(i: usize) -> Self {
        Self::Index(i)
    }
}

/// A rule a value breaks: where, below its top-level key, and why.
#[derive(Debug)]
pub(crate) struct Problem {
    /// The path from the top-level key's value to the offending value; empty
    /// for the value itself.
    pub(super) at: Vec<Seg>,
    /// What is wrong, in words the user reads.
    pub(crate) message: String,
}

impl Problem {
    /// A problem with the top-level key's value itself.
    pub(crate) fn new(message: impl Into<String>) -> Self {
        Self {
            at: Vec::new(),
            message: message.into(),
        }
    }

    /// The same problem one step further down.
    #[must_use]
    pub(crate) fn at(mut self, seg: impl Into<Seg>) -> Self {
        self.at.push(seg.into());
        self
    }

    /// The same problem with `what: ` before its message.
    #[must_use]
    pub(crate) fn about(mut self, what: &str) -> Self {
        self.message = format!("{what}: {}", self.message);
        self
    }

    /// The same problem one step further up: below `seg`.
    #[must_use]
    pub(crate) fn under(mut self, seg: impl Into<Seg>) -> Self {
        self.at.insert(0, seg.into());
        self
    }
}
