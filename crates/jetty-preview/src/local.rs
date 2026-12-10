//! The reader for the local file system.

use std::io::{self, Read};
use std::path::Path;

use infer::MatcherType;
use jetty_platform::{mode_bits, open_regular};

use crate::{FileFacts, FileHead, FileKind, FileReader, PreviewError};

/// How much of a file is sniffed.
const SNIFF_BYTES: u64 = 8192;

/// Reads facts from the local file system.
#[derive(Debug, Clone, Copy, Default)]
pub struct LocalFiles;

impl FileReader for LocalFiles {
    fn facts(&self, path: &Path) -> Result<Option<FileFacts>, PreviewError> {
        let io_err = |source| PreviewError::Io {
            path: path.display().to_string(),
            source,
        };
        let meta = match std::fs::metadata(path) {
            Ok(meta) => meta,
            // ENOTDIR: a path through a file.
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                ) =>
            {
                return Ok(None);
            }
            Err(e) => return Err(io_err(e)),
        };
        if meta.is_dir() {
            return Ok(Some(FileFacts {
                kind: FileKind::Folder,
                mime: Some("inode/directory".into()),
            }));
        }
        if !meta.is_file() {
            return Ok(None);
        }
        // The open re-checks the type: the path may have become a FIFO since the stat.
        Ok(read_head(path)?.map(|h| sniff(&h.head)))
    }

    fn head(&self, path: &Path) -> Result<Option<FileHead>, PreviewError> {
        read_head(path)
    }
}

/// The mode and first [`SNIFF_BYTES`] of the regular file at `path`, both from the opened file. `None`
/// when it is not there or not a regular file (a FIFO or a device is never read).
fn read_head(path: &Path) -> Result<Option<FileHead>, PreviewError> {
    let io_err = |source| PreviewError::Io {
        path: path.display().to_string(),
        source,
    };
    let file = match open_regular(path) {
        Ok(file) => file,
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::InvalidInput
                    | io::ErrorKind::NotFound
                    | io::ErrorKind::NotADirectory
            ) =>
        {
            return Ok(None);
        }
        Err(e) => return Err(io_err(e)),
    };
    let mode = mode_bits(&file.metadata().map_err(io_err)?);
    let mut head = Vec::new();
    file.take(SNIFF_BYTES)
        .read_to_end(&mut head)
        .map_err(io_err)?;
    Ok(Some(FileHead { mode, head }))
}

/// Classifies the first bytes of a regular file. Text wins over magic numbers: infer's weak matchers take
/// any `BM` or `ID3` prefix, so only a head that is not text goes to infer for media. A `#!` file is never
/// media.
fn sniff(head: &[u8]) -> FileFacts {
    if is_text(head, head.len() as u64 == SNIFF_BYTES) {
        return FileFacts {
            kind: FileKind::Text,
            mime: Some("text/plain".into()),
        };
    }
    if !head.starts_with(b"#!")
        && let Some(kind) = infer::get(head)
    {
        let media = match kind.matcher_type() {
            MatcherType::Image => Some(FileKind::Image),
            MatcherType::Audio => Some(FileKind::Audio),
            MatcherType::Video => Some(FileKind::Video),
            _ => None,
        };
        if let Some(media) = media {
            return FileFacts {
                kind: media,
                mime: Some(kind.mime_type().into()),
            };
        }
    }
    FileFacts {
        kind: FileKind::Other,
        mime: infer::get(head).map(|t| t.mime_type().into()),
    }
}

/// Valid UTF-8 with no NUL. When the read filled the sniff buffer (`full`), a character cut at its end is
/// fine; a short file ends where the file ends, so a cut character there is a defect.
fn is_text(head: &[u8], full: bool) -> bool {
    if head.contains(&0) {
        return false;
    }
    match std::str::from_utf8(head) {
        Ok(_) => true,
        Err(e) => full && e.error_len().is_none() && e.valid_up_to() + 4 > head.len(),
    }
}

#[cfg(test)]
mod tests;
