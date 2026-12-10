//! The host's file access for monitors: one-off reads and polled watches (the host contract in
//! the crate docs).

use std::fs::{File, Metadata};
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use crate::paths::lexical;
use jetty_core::agent::AgentInput;
use jetty_platform::{file_identity, open_read_no_follow, open_read_nonblocking, utf8_entry_names};

/// Most bytes a `Read` answers with: a longer file is cut, a longer listing loses its last names.
pub(crate) const MAX_READ: u64 = 64 * 1024 * 1024;
/// Most new bytes one poll of a watch delivers; the rest follows on the next polls, so a large
/// transcript is caught up without one huge buffer.
const WATCH_CHUNK: u64 = 8 * 1024 * 1024;

/// Whether a read follows a symlink at the path's last component.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Symlink {
    /// A symlink fails to open (`ELOOP`): monitors' reads of files another program writes.
    Refuse,
    /// A symlink is followed: the user's own settings file.
    Follow,
}

/// Opens `path` for reading without ever waiting on a FIFO (`O_NONBLOCK`), then `fstat`s what
/// was opened: every later check is of that file, not of whatever the path names later.
fn open_nonblocking(path: &Path, symlink: Symlink) -> io::Result<(File, Metadata)> {
    let file = match symlink {
        Symlink::Refuse => open_read_no_follow(path)?,
        Symlink::Follow => open_read_nonblocking(path)?,
    };
    let meta = file.metadata()?;
    Ok((file, meta))
}

/// The regular file at `path`, opened as [`open_nonblocking`] does, with its metadata;
/// `InvalidInput` for anything else (a folder, a FIFO, a device).
pub(crate) fn open_regular(path: &Path, symlink: Symlink) -> io::Result<(File, Metadata)> {
    let (file, meta) = open_nonblocking(path, symlink)?;
    if !meta.is_file() {
        return Err(io::Error::from(io::ErrorKind::InvalidInput));
    }
    Ok((file, meta))
}

/// At most [`MAX_READ`] bytes of `file`.
pub(crate) fn read_capped(file: File) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    file.take(MAX_READ).read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// At most [`MAX_READ`] bytes of the regular file at `path` ([`open_regular`]).
pub(crate) fn read_regular(path: &Path, symlink: Symlink) -> io::Result<Vec<u8>> {
    read_capped(open_regular(path, symlink)?.0)
}

/// `path` normalised ([`lexical`]) if it is one of `roots` or inside one, compared by path
/// components (`projects-evil` is not inside `projects`). A relative path, or one whose `..`
/// climbs above `/`, is outside every root; with no roots nothing is inside. The caller opens
/// the returned path, never the raw one, so the check and the open name the same file. A
/// symlink is not resolved here: the open refuses one in the last component.
pub(crate) fn confine(roots: &[String], path: &str) -> Option<PathBuf> {
    let norm = lexical(path)?;
    roots
        .iter()
        .filter_map(|r| lexical(r))
        .any(|r| norm.starts_with(r))
        .then_some(norm)
}

/// Answers [`AgentOutput::Read`](jetty_core::agent::AgentOutput::Read): a file's bytes, a folder's
/// sorted entry names one per line, or `FileMissing` for anything else (missing, unreadable, a
/// symlink, not a regular file or folder, a file larger than the read's cap). The cap is the
/// monitor's `max_bytes` or [`MAX_READ`], whichever is smaller; a folder's listing loses its last
/// names instead. The path is opened once, without following a symlink and without waiting on a
/// FIFO, and what was opened is what is read.
/// Opened at `open`, which is the path asked for or its normalised form; the answer names `path`,
/// what the monitor asked for.
pub(crate) fn read_at(open: &Path, path: &str, max_bytes: usize) -> AgentInput {
    let cap = (max_bytes as u64).min(MAX_READ);
    let bytes = open_nonblocking(open, Symlink::Refuse).and_then(|(file, meta)| {
        if meta.is_dir() {
            list(file, cap)
        } else if meta.is_file() {
            read_within(file, cap)
        } else {
            Err(io::Error::from(io::ErrorKind::InvalidInput))
        }
    });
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

/// All of `file` if it is at most `cap` bytes; `InvalidInput` for a longer one (also one that
/// grew while it was read).
fn read_within(file: File, cap: u64) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    file.take(cap.saturating_add(1)).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > cap {
        return Err(io::Error::from(io::ErrorKind::InvalidInput));
    }
    Ok(bytes)
}

/// The UTF-8 entry names of the open folder `dir`, sorted, `\n`-separated, at most `cap` bytes.
fn list(dir: File, cap: u64) -> io::Result<Vec<u8>> {
    let mut names: Vec<String> = utf8_entry_names(dir)?
        .into_iter()
        .filter(|n| !n.contains('\n'))
        .collect();
    names.sort_unstable();
    let mut out = Vec::new();
    for n in names {
        let need = n.len() + usize::from(!out.is_empty());
        if (out.len() + need) as u64 > cap {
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
    open: PathBuf,
    seen: Option<Seen>,
}

impl Watch {
    /// A watch from the start that reports `path` and opens `open`; nothing is read until
    /// [`poll`](Self::poll).
    pub(crate) fn at(path: String, open: PathBuf) -> Self {
        Self {
            path,
            open,
            seen: None,
        }
    }

    /// The watched file.
    pub(crate) fn path(&self) -> &str {
        &self.path
    }

    /// Checks the file once. Grown: `FileAppended` with only the new bytes (at most
    /// [`WATCH_CHUNK`]). Shrunk or replaced (another inode): `FileReset`, then its bytes from the
    /// start.
    pub(crate) fn poll(&mut self) -> Vec<AgentInput> {
        let mut out = Vec::new();
        let file = match open_read_no_follow(&self.open) {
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
pub(crate) mod tests {
    use super::*;
    use std::fs;
    use std::io::Write;

    fn s(p: &Path) -> String {
        p.to_str().unwrap().to_owned()
    }

    fn read(path: &str) -> AgentInput {
        read_at(Path::new(path), path, usize::MAX)
    }

    /// A file at its cap is read, one byte over answers `FileMissing`, a cap of zero reads only an
    /// empty file, and a cap above the host's is the host's.
    #[test]
    fn a_read_over_its_cap_is_missing() {
        let dir = tempfile::tempdir().unwrap();
        let file = s(&dir.path().join("f"));
        fs::write(&file, "12345").unwrap();
        let read_cap = |path: &str, cap: usize| read_at(Path::new(path), path, cap);
        let missing = AgentInput::FileMissing { path: file.clone() };
        assert_eq!(
            read_cap(&file, 5),
            AgentInput::FileRead {
                path: file.clone(),
                bytes: b"12345".to_vec()
            },
            "at the cap"
        );
        assert_eq!(read_cap(&file, 4), missing, "one byte over");
        assert_eq!(read_cap(&file, 0), missing, "a cap of zero");
        let empty = s(&dir.path().join("empty"));
        fs::write(&empty, "").unwrap();
        assert_eq!(
            read_cap(&empty, 0),
            AgentInput::FileRead {
                path: empty,
                bytes: Vec::new()
            },
            "an empty file fits a cap of zero"
        );
        let big = s(&dir.path().join("big"));
        let f = fs::File::create(&big).unwrap();
        f.set_len(MAX_READ + 1).unwrap();
        assert_eq!(
            read_cap(&big, usize::MAX),
            AgentInput::FileMissing { path: big.clone() },
            "the host's cap applies over the monitor's"
        );
        f.set_len(MAX_READ).unwrap();
        assert!(
            matches!(read_cap(&big, usize::MAX), AgentInput::FileRead { bytes, .. } if bytes.len() as u64 == MAX_READ),
            "a file at the host's cap is read"
        );
        fs::write(dir.path().join("name-b"), "").unwrap();
        fs::write(dir.path().join("name-a"), "").unwrap();
        let listing = s(dir.path());
        assert_eq!(
            read_cap(&listing, 9),
            AgentInput::FileRead {
                path: listing,
                bytes: b"big\nempty".to_vec()
            },
            "a listing loses its last names"
        );
    }

    fn watch(path: String) -> Watch {
        let open = PathBuf::from(&path);
        Watch::at(path, open)
    }

    fn within_roots(roots: &[String], path: &str) -> bool {
        confine(roots, path).is_some()
    }

    fn roots() -> Vec<String> {
        vec!["/c/projects".into(), "/c/sessions".into()]
    }

    #[test]
    fn a_path_is_within_a_root_or_inside_it() {
        let r = roots();
        for ok in [
            "/c/projects",
            "/c/projects/",
            "/c/projects/a/b.jsonl",
            "/c/projects/a/../b.jsonl",
            "/c/./projects/a",
            "/c/sessions/42.json",
        ] {
            assert!(within_roots(&r, ok), "{ok}");
        }
    }

    #[test]
    fn a_path_outside_every_root_is_not_within() {
        let r = roots();
        for bad in [
            "/c/projects/../secret",
            "/c/projects/../../etc/passwd",
            "/c/projects-evil/a",
            "/c",
            "/",
            "/../c/projects",
            "projects/a",
            "c/projects/a",
            "",
            "/c/projects/\0",
        ] {
            assert!(!within_roots(&r, bad), "{bad:?}");
        }
    }

    #[test]
    fn confine_returns_the_normalised_path() {
        assert_eq!(
            confine(&roots(), "/c/projects/a/../b/./f"),
            Some(PathBuf::from("/c/projects/b/f"))
        );
    }

    #[test]
    fn no_roots_contain_nothing() {
        assert!(!within_roots(&[], "/c/projects"));
        assert!(!within_roots(&[], "/"));
    }

    #[test]
    fn a_root_is_normalised_and_a_relative_root_matches_nothing() {
        assert!(within_roots(&["/c/x/../projects/".into()], "/c/projects/a"));
        assert!(!within_roots(&["projects".into()], "projects/a"));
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

    /// Makes a FIFO at `path`.
    pub(crate) fn mkfifo(path: &Path) {
        let ok = std::process::Command::new("mkfifo")
            .arg(path)
            .status()
            .unwrap()
            .success();
        assert!(ok, "mkfifo {}", path.display());
    }

    /// `f()` on another thread; panics if it has not returned within 5 s (it hung).
    pub(crate) fn within_5s<R: Send + 'static>(f: impl FnOnce() -> R + Send + 'static) -> R {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(f());
        });
        rx.recv_timeout(std::time::Duration::from_secs(5))
            .expect("hung: a read waited for a FIFO's writer")
    }

    /// A FIFO swapped in at a monitor's path never stalls the host thread, and a symlink is
    /// never followed (ADR 0019): both answer `FileMissing`.
    #[test]
    fn read_never_waits_on_a_fifo_and_refuses_symlinks() {
        let dir = tempfile::tempdir().unwrap();
        let fifo = s(&dir.path().join("fifo"));
        mkfifo(Path::new(&fifo));
        let answer = within_5s({
            let fifo = fifo.clone();
            move || read(&fifo)
        });
        assert_eq!(answer, AgentInput::FileMissing { path: fifo });

        let file = dir.path().join("a");
        fs::write(&file, "A").unwrap();
        let link = s(&dir.path().join("link"));
        std::os::unix::fs::symlink(&file, &link).unwrap();
        assert_eq!(read(&link), AgentInput::FileMissing { path: link });
        let sub = dir.path().join("sub");
        fs::create_dir(&sub).unwrap();
        let dir_link = s(&dir.path().join("dir-link"));
        std::os::unix::fs::symlink(&sub, &dir_link).unwrap();
        assert_eq!(read(&dir_link), AgentInput::FileMissing { path: dir_link });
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
        let mut w = watch(s(&path));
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
    fn watch_refuses_symlinks() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.jsonl");
        fs::write(&path, "old\n").unwrap();
        let link = dir.path().join("link.jsonl");
        std::os::unix::fs::symlink(&path, &link).unwrap();
        let mut l = watch(s(&link));
        assert_eq!(l.poll(), Vec::new(), "a symlink is never followed");
    }
}
