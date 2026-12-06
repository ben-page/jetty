//! File helpers shared by the JSON stores.

use jetty_core::StoreError;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

/// Writes `bytes` to `path` atomically: a private temp file of its own beside it, synced, then
/// renamed over it. The temp file is removed on failure.
pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let tmp = temp_path(path);
    let write = || -> io::Result<()> {
        let mut f = jetty_platform::create_private_file(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        fs::rename(&tmp, path)
    };
    write().inspect_err(|_| {
        let _ = fs::remove_file(&tmp);
    })
}

/// The temp file for one save of `path`: `<path>.<pid>.<n>.tmp`, unique per
/// process and save, so overlapping saves (threads, or several window
/// processes sharing one file) never share a temp file.
fn temp_path(path: &Path) -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(format!(".{}.{n}.tmp", std::process::id()));
    PathBuf::from(tmp)
}

/// Maps an I/O failure on `path` to a [`StoreError`].
pub(crate) fn io_err(context: &str, path: &Path, e: &io::Error) -> StoreError {
    StoreError::Io(format!("{context} {}: {e}", path.display()))
}

/// Moves an unreadable file aside so it is never silently lost.
pub(crate) fn quarantine(path: &Path, why: &str) -> StoreError {
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let mut name = path.as_os_str().to_owned();
    name.push(format!(".corrupt-{ts}"));
    let aside = PathBuf::from(name);
    match fs::rename(path, &aside) {
        Ok(()) => StoreError::Corrupt(format!("{why}; moved to {}", aside.display())),
        Err(e) => StoreError::Corrupt(format!(
            "{why}; also failed to move {} aside: {e}",
            path.display()
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::thread;

    #[test]
    fn each_save_gets_its_own_temp_file() {
        let path = Path::new("/state/client-state.json");
        let (a, b) = (temp_path(path), temp_path(path));
        assert_ne!(a, b);
        for t in [&a, &b] {
            let name = t.file_name().unwrap().to_str().unwrap();
            assert!(name.starts_with("client-state.json."), "{name}");
            assert_eq!(t.extension().and_then(|e| e.to_str()), Some("tmp"));
            assert!(name.contains(&std::process::id().to_string()), "{name}");
            assert_eq!(t.parent(), path.parent());
        }
    }

    #[test]
    fn overlapping_saves_each_leave_a_whole_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("client-state.json");
        let contents: Vec<String> = (0..8).map(|i| format!("{i}").repeat(64 * 1024)).collect();
        thread::scope(|s| {
            for c in &contents {
                let (path, contents) = (&path, &contents);
                s.spawn(move || {
                    for _ in 0..20 {
                        write_atomic(path, c.as_bytes()).unwrap();
                        let now = fs::read_to_string(path).unwrap();
                        assert!(contents.contains(&now), "a torn file: {} bytes", now.len());
                    }
                });
            }
        });
        let left: Vec<_> = fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(left, vec![std::ffi::OsString::from("client-state.json")]);
    }
}
