//! What a path is, for links: a folder, text, an image, audio, video or something else.
//!
//! Nothing here blocks: a FIFO or a device is never opened for its content and is never a link. The reader
//! is a trait so a remote client (#137) can answer for files on another machine.

mod desktop;
mod local;

use std::path::Path;

pub use desktop::{DesktopRefusal, desktop_refusal, media_desktop_refusal};
pub use local::LocalFiles;

/// What a path holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileKind {
    /// A folder.
    Folder,
    /// Valid UTF-8 with no NUL in its first 8 KiB (an empty file counts).
    Text,
    /// An image, by its first bytes.
    Image,
    /// Audio, by its first bytes.
    Audio,
    /// Video, by its first bytes.
    Video,
    /// A regular file that is none of the above (a binary, an archive).
    Other,
}

/// The facts a link needs about a path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileFacts {
    /// What the path holds.
    pub kind: FileKind,
    /// The MIME type, when one is known.
    pub mime: Option<String>,
}

/// What the desktop check ([`desktop_refusal`]) needs about a regular file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileHead {
    /// Its permission bits (`st_mode`; the execute bits are `0o111`).
    pub mode: u32,
    /// Its first bytes, as many as a sniff reads.
    pub head: Vec<u8>,
}

/// Why a path could not be checked.
#[derive(thiserror::Error, Debug)]
pub enum PreviewError {
    /// Reading the path failed.
    #[error("cannot read {path}: {source}")]
    Io {
        /// The path.
        path: String,
        /// The cause.
        #[source]
        source: std::io::Error,
    },
}

/// Checks and sniffs paths.
pub trait FileReader: Send + Sync {
    /// The facts about `path`, following symlinks. `None`: it is not there, or it is neither a regular
    /// file nor a folder (a FIFO, a socket, a device).
    ///
    /// # Errors
    /// [`PreviewError::Io`] for a failure other than a missing path.
    fn facts(&self, path: &Path) -> Result<Option<FileFacts>, PreviewError>;

    /// The permission bits and first bytes of the regular file at `path`, following symlinks; read from
    /// the file once opened, so a path that became a FIFO or a device is never read. `None`: it is not
    /// there, or it is not a regular file.
    ///
    /// # Errors
    /// [`PreviewError::Io`] for a failure other than a missing path.
    fn head(&self, path: &Path) -> Result<Option<FileHead>, PreviewError>;
}
