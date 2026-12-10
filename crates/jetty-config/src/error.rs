//! The error a load, an edit, a write or a watch returns: shared by the
//! schema half (a parse, an edit, a binding) and the I/O half (a file that
//! cannot be read or written, a watch that cannot start).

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
        /// Why the watch cannot be established.
        source: WatchError,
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

    /// The 1-based line and column (in characters) the error is at; `None`
    /// for an error with no place in the file (one that is not a
    /// [`ConfigError::Parse`] or a [`ConfigError::Invalid`]).
    #[must_use]
    pub fn place(&self) -> Option<(usize, usize)> {
        match self {
            Self::Parse { line, col, .. } | Self::Invalid { line, col, .. } => Some((*line, *col)),
            _ => None,
        }
    }

    /// The problem in its own words, without the file or the place; `None`
    /// for an error with no place in the file (as [`ConfigError::place`]).
    #[must_use]
    pub fn message(&self) -> Option<&str> {
        match self {
            Self::Parse { message, .. } | Self::Invalid { message, .. } => Some(message),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_placed_error_gives_its_place_and_message_apart() {
        let e = ConfigError::Invalid {
            path: PathBuf::from("/c/config.toml"),
            line: 3,
            col: 7,
            key: Some("window".into()),
            message: "too small".into(),
        };
        assert_eq!(e.place(), Some((3, 7)));
        assert_eq!(e.message(), Some("too small"));
        let e = ConfigError::Parse {
            path: PathBuf::from("/c/config.toml"),
            line: 1,
            col: 2,
            key: None,
            message: "expected `=`".into(),
        };
        assert_eq!(e.place(), Some((1, 2)));
        assert_eq!(e.message(), Some("expected `=`"));
    }

    #[test]
    fn an_error_with_no_place_gives_neither() {
        let e = ConfigError::Io {
            path: PathBuf::from("/c/config.toml"),
            source: io::Error::other("denied"),
        };
        assert_eq!(e.place(), None);
        assert_eq!(e.message(), None);
    }
}

/// Why the config file cannot be watched: the source of
/// [`ConfigError::Watch`].
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum WatchError {
    /// The path names no file (empty, a root, or ending in `..`).
    #[error("the path has no file name")]
    NoFileName,
    /// The directory to watch is missing and cannot be created.
    #[error("cannot create the directory {}: {source}", dir.display())]
    CreateDir {
        /// The directory.
        dir: PathBuf,
        /// Why it cannot be created.
        source: io::Error,
    },
    /// The thread that reloads the file cannot start.
    #[error("cannot start the reload thread: {0}")]
    Thread(#[source] io::Error),
    /// The system's file watch failed, in its own words.
    #[error("{0}")]
    Backend(String),
}
