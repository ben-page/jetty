//! The reader for the local file system.

use std::io::{self, Read};
use std::path::Path;

use infer::MatcherType;
use jetty_platform::open_regular;

use crate::{FileFacts, FileKind, FileReader, PreviewError};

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
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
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
        let file = match open_regular(path) {
            Ok(file) => file,
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::InvalidInput | io::ErrorKind::NotFound
                ) =>
            {
                return Ok(None);
            }
            Err(e) => return Err(io_err(e)),
        };
        let mut head = Vec::new();
        file.take(SNIFF_BYTES)
            .read_to_end(&mut head)
            .map_err(io_err)?;
        Ok(Some(sniff(&head)))
    }
}

/// Classifies the first bytes of a regular file.
fn sniff(head: &[u8]) -> FileFacts {
    let text = FileFacts {
        kind: FileKind::Text,
        mime: Some("text/plain".into()),
    };
    if head.starts_with(b"#!") {
        return if is_text(head) { text } else { other(head) };
    }
    if let Some(kind) = infer::get(head) {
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
    if is_text(head) { text } else { other(head) }
}

fn other(head: &[u8]) -> FileFacts {
    FileFacts {
        kind: FileKind::Other,
        mime: infer::get(head).map(|t| t.mime_type().into()),
    }
}

/// Valid UTF-8 (a character cut at the end is fine) with no NUL.
fn is_text(head: &[u8]) -> bool {
    if head.contains(&0) {
        return false;
    }
    match std::str::from_utf8(head) {
        Ok(_) => true,
        Err(e) => e.error_len().is_none() && e.valid_up_to() + 4 > head.len(),
    }
}

#[cfg(test)]
mod tests;
