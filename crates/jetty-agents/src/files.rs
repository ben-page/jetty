//! The host's file access for monitors: one-off reads and polled watches (the host contract in
//! the crate docs).

use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

use jetty_core::agent::{AgentInput, WatchFrom};
use jetty_platform::{file_identity, open_read_no_follow};

/// Most bytes a `Read` answers with: a longer file is cut, a longer listing loses its last names.
pub(crate) const MAX_READ: u64 = 64 * 1024 * 1024;
/// Most new bytes one poll of a watch delivers; the rest follows on the next polls, so a large
/// transcript is caught up without one huge buffer.
const WATCH_CHUNK: u64 = 8 * 1024 * 1024;

/// Answers [`AgentOutput::Read`](jetty_core::agent::AgentOutput::Read): a file's bytes, a folder's
/// sorted entry names one per line, or `FileMissing` for anything else (missing, unreadable, not
/// a regular file or folder).
pub(crate) fn read(path: &str) -> AgentInput {
    let p = Path::new(path);
    let bytes = match fs::metadata(p) {
        Ok(m) if m.is_dir() => list(p),
        Ok(m) if m.is_file() => read_capped(p),
        Ok(_) => Err(io::Error::from(io::ErrorKind::InvalidInput)),
        Err(e) => Err(e),
    };
    match bytes {
        Ok(bytes) => AgentInput::FileRead {
            path: path.to_owned(),
            bytes,
        },
        Err(e) => {
            if e.kind() != io::ErrorKind::NotFound {
                tracing::debug!(path = %path.escape_debug(), error = %e, "agent read failed");
            }
            AgentInput::FileMissing {
                path: path.to_owned(),
            }
        }
    }
}

fn read_capped(p: &Path) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    File::open(p)?.take(MAX_READ).read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// The UTF-8 entry names of folder `p`, sorted, `\n`-separated, at most [`MAX_READ`] bytes.
fn list(p: &Path) -> io::Result<Vec<u8>> {
    let mut names: Vec<String> = fs::read_dir(p)?
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .filter(|n| !n.contains('\n'))
        .collect();
    names.sort_unstable();
    let mut out = Vec::new();
    for n in names {
        let need = n.len() + usize::from(!out.is_empty());
        if (out.len() + need) as u64 > MAX_READ {
            break;
        }
        if !out.is_empty() {
            out.push(b'\n');
        }
        out.extend_from_slice(n.as_bytes());
    }
    Ok(out)
}

/// Where a watch stands in the file it last saw.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Seen {
    id: (u64, u64),
    offset: u64,
}

/// One watched file, checked on every poll. The file is opened without following a symlink; a
/// file that does not exist yet is waited for.
#[derive(Debug)]
pub(crate) struct Watch {
    path: String,
    from: WatchFrom,
    first_poll: bool,
    seen: Option<Seen>,
}

impl Watch {
    /// A watch of `path` starting at `from`; nothing is read until [`poll`](Self::poll).
    pub(crate) fn new(path: String, from: WatchFrom) -> Self {
        Self {
            path,
            from,
            first_poll: true,
            seen: None,
        }
    }

    /// The watched file.
    pub(crate) fn path(&self) -> &str {
        &self.path
    }

    /// Checks the file once. Grown: `FileAppended` with only the new bytes (at most
    /// [`WATCH_CHUNK`]). Shrunk or replaced (another inode): `FileReset`, then its bytes from the
    /// start. `WatchFrom::End` skips what a file already holds at the first poll; a file that
    /// appears later is read from its start.
    pub(crate) fn poll(&mut self) -> Vec<AgentInput> {
        let first = std::mem::replace(&mut self.first_poll, false);
        let mut out = Vec::new();
        let file = match open_read_no_follow(Path::new(&self.path)) {
            Ok(f) => f,
            Err(e) => {
                if e.kind() != io::ErrorKind::NotFound {
                    tracing::debug!(path = %self.path.escape_debug(), error = %e, "watched file not opened");
                }
                return out;
            }
        };
        let Ok(meta) = file.metadata() else {
            return out;
        };
        if !meta.is_file() {
            return out;
        }
        let (id, len) = (file_identity(&meta), meta.len());
        let offset = match self.seen {
            None if first && self.from == WatchFrom::End => len,
            None => 0,
            Some(s) if s.id != id || len < s.offset => {
                out.push(AgentInput::FileReset {
                    path: self.path.clone(),
                });
                0
            }
            Some(s) => s.offset,
        };
        let mut offset_after = offset;
        if len > offset {
            match read_range(file, offset, (len - offset).min(WATCH_CHUNK)) {
                Ok(bytes) if !bytes.is_empty() => {
                    offset_after = offset + bytes.len() as u64;
                    out.push(AgentInput::FileAppended {
                        path: self.path.clone(),
                        bytes,
                    });
                }
                Ok(_) => {}
                Err(e) => {
                    tracing::debug!(path = %self.path.escape_debug(), error = %e, "watched file not read");
                }
            }
        }
        self.seen = Some(Seen {
            id,
            offset: offset_after,
        });
        out
    }
}

fn read_range(mut file: File, offset: u64, len: u64) -> io::Result<Vec<u8>> {
    file.seek(SeekFrom::Start(offset))?;
    let mut bytes = Vec::new();
    file.take(len).read_to_end(&mut bytes)?;
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn s(p: &Path) -> String {
        p.to_str().unwrap().to_owned()
    }

    #[test]
    fn read_answers_files_sorted_listings_and_missing() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("b"), "B").unwrap();
        fs::write(dir.path().join("a"), "A").unwrap();
        fs::create_dir(dir.path().join("c")).unwrap();
        assert_eq!(
            read(&s(dir.path())),
            AgentInput::FileRead {
                path: s(dir.path()),
                bytes: b"a\nb\nc".to_vec()
            }
        );
        let a = s(&dir.path().join("a"));
        assert_eq!(
            read(&a),
            AgentInput::FileRead {
                path: a.clone(),
                bytes: b"A".to_vec()
            }
        );
        let missing = s(&dir.path().join("none"));
        assert_eq!(read(&missing), AgentInput::FileMissing { path: missing });
    }

    fn appended(w: &mut Watch) -> Vec<u8> {
        match w.poll().as_slice() {
            [] => Vec::new(),
            [AgentInput::FileAppended { bytes, .. }] => bytes.clone(),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn watch_waits_appends_and_resets() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.jsonl");
        let mut w = Watch::new(s(&path), WatchFrom::Start);
        assert_eq!(w.poll(), Vec::new(), "missing: wait");
        fs::write(&path, "one\n").unwrap();
        assert_eq!(appended(&mut w), b"one\n");
        assert_eq!(appended(&mut w), b"", "unchanged: nothing");
        fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap()
            .write_all(b"two\n")
            .unwrap();
        assert_eq!(appended(&mut w), b"two\n", "only the new bytes");

        fs::write(&path, "3\n").unwrap();
        assert_eq!(
            w.poll(),
            vec![
                AgentInput::FileReset { path: s(&path) },
                AgentInput::FileAppended {
                    path: s(&path),
                    bytes: b"3\n".to_vec()
                }
            ],
            "shrunk: reset and re-read"
        );
        let tmp = dir.path().join("t.tmp");
        fs::write(&tmp, "four four\n").unwrap();
        fs::rename(&tmp, &path).unwrap();
        assert_eq!(
            w.poll(),
            vec![
                AgentInput::FileReset { path: s(&path) },
                AgentInput::FileAppended {
                    path: s(&path),
                    bytes: b"four four\n".to_vec()
                }
            ],
            "replaced: reset and re-read"
        );
    }

    #[test]
    fn watch_from_end_skips_existing_bytes_and_refuses_symlinks() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.jsonl");
        fs::write(&path, "old\n").unwrap();
        let mut w = Watch::new(s(&path), WatchFrom::End);
        assert_eq!(appended(&mut w), b"");
        fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap()
            .write_all(b"new\n")
            .unwrap();
        assert_eq!(appended(&mut w), b"new\n");

        let link = dir.path().join("link.jsonl");
        std::os::unix::fs::symlink(&path, &link).unwrap();
        let mut l = Watch::new(s(&link), WatchFrom::Start);
        assert_eq!(l.poll(), Vec::new(), "a symlink is never followed");
    }
}
