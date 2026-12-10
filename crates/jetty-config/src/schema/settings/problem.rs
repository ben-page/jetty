//! The problem a rule finds before it becomes a [`ConfigError`](crate::ConfigError).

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
