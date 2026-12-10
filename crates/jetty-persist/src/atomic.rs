//! File helpers shared by the JSON stores.

use jetty_core::StoreError;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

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

/// A temp file older than this is a leftover of a crashed save. Younger ones may be a sibling
/// process's save in flight.
const STALE_TMP_AGE: Duration = Duration::from_mins(10);

/// True for `<base>.<digits>.<digits>.tmp`, the name [`temp_path`] produces.
fn is_temp_name(name: &str, base: &str) -> bool {
    let Some(rest) = name.strip_prefix(base).and_then(|r| r.strip_prefix('.')) else {
        return false;
    };
    let Some(ids) = rest.strip_suffix(".tmp") else {
        return false;
    };
    let mut parts = ids.split('.');
    let digits =
        |p: Option<&str>| p.is_some_and(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()));
    digits(parts.next()) && digits(parts.next()) && parts.next().is_none()
}

/// Removes the leftover temp files of crashed saves of `path`: regular files beside it named
/// `<file name>.<digits>.<digits>.tmp` and last modified more than [`STALE_TMP_AGE`] before `now`.
/// Younger files (a sibling process may be mid-save), future-dated files, and anything whose
/// metadata cannot be read are left alone. Returns how many were removed; failures are logged
/// at `debug` and skipped.
pub(crate) fn remove_stale_temps(path: &Path, now: SystemTime) -> usize {
    let (Some(dir), Some(base)) = (path.parent(), path.file_name().and_then(|n| n.to_str())) else {
        return 0;
    };
    let dir = if dir.as_os_str().is_empty() {
        Path::new(".")
    } else {
        dir
    };
    let entries = match fs::read_dir(dir) {
        Ok(e) => e,
        Err(e) => {
            tracing::debug!(dir = %dir.display(), error = %e, "cannot scan for stale temp files");
            return 0;
        }
    };
    let mut removed = 0;
    for entry in entries.flatten() {
        let file_name = entry.file_name();
        if !file_name.to_str().is_some_and(|n| is_temp_name(n, base)) {
            continue;
        }
        let temp = entry.path();
        let Ok(meta) = fs::symlink_metadata(&temp) else {
            continue;
        };
        if !meta.file_type().is_file() {
            continue;
        }
        let stale = meta
            .modified()
            .ok()
            .and_then(|m| now.duration_since(m).ok())
            .is_some_and(|age| age > STALE_TMP_AGE);
        if !stale {
            continue;
        }
        match fs::remove_file(&temp) {
            Ok(()) => removed += 1,
            Err(e) => {
                tracing::debug!(path = %temp.display(), error = %e, "cannot remove stale temp file");
            }
        }
    }
    removed
}

/// Maps an I/O failure on `path` to a [`StoreError`], keeping the [`io::Error`] itself as the source.
pub(crate) fn io_err(action: &'static str, path: &Path, e: io::Error) -> StoreError {
    StoreError::Io {
        action,
        path: path.display().to_string(),
        source: Box::new(e),
    }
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

    fn temp_in(dir: &Path, name: &str, age: Option<Duration>) -> PathBuf {
        let p = dir.join(name);
        let f = fs::File::create(&p).unwrap();
        if let Some(age) = age {
            f.set_modified(SystemTime::now() - age).unwrap();
        }
        p
    }

    #[test]
    fn stale_temp_is_removed_and_fresh_kept() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("client-state.json");
        let old = temp_in(
            dir.path(),
            "client-state.json.1.0.tmp",
            Some(Duration::from_mins(11)),
        );
        let fresh = temp_in(dir.path(), "client-state.json.2.0.tmp", None);
        assert_eq!(remove_stale_temps(&path, SystemTime::now()), 1);
        assert!(!old.exists());
        assert!(fresh.exists());
    }

    #[test]
    fn future_modified_time_is_not_stale() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("client-state.json");
        let t = temp_in(dir.path(), "client-state.json.1.0.tmp", None);
        fs::File::options()
            .write(true)
            .open(&t)
            .unwrap()
            .set_modified(SystemTime::now() + Duration::from_secs(3600))
            .unwrap();
        assert_eq!(remove_stale_temps(&path, SystemTime::now()), 0);
        assert!(t.exists());
    }

    #[test]
    fn unrelated_files_are_never_removed() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("client-state.json");
        let old = Some(Duration::from_secs(3600));
        let mut keep = vec![];
        for n in [
            "client-state.json.bak",
            "x.1.2.tmp",
            "client-state.json.1.tmp",
            "client-state.json..2.tmp",
            "client-state.json.1..tmp",
            "client-state.json.a.2.tmp",
            "client-state.json.+1.2.tmp",
            "client-state.json.1.2.tmp.bak",
            "client-state.json.1.2.3.tmp",
        ] {
            keep.push(temp_in(dir.path(), n, old));
        }
        let d = dir.path().join("client-state.json.7.7.tmp");
        fs::create_dir(&d).unwrap();
        keep.push(d);
        assert_eq!(remove_stale_temps(&path, SystemTime::now()), 0);
        for k in keep {
            assert!(k.exists(), "{}", k.display());
        }
    }

    #[test]
    fn io_errors_keep_their_cause() {
        use std::error::Error as _;
        let cause = io::Error::new(io::ErrorKind::PermissionDenied, "no way in");
        let err = io_err("read", Path::new("/state/client-state.json"), cause);
        assert_eq!(
            err.to_string(),
            "read /state/client-state.json: no way in",
            "one line names the action, the path and the cause"
        );
        let StoreError::Io {
            action,
            path,
            source,
        } = &err
        else {
            panic!("not an Io error: {err:?}");
        };
        assert_eq!(*action, "read");
        assert_eq!(path, "/state/client-state.json");
        assert_eq!(source.to_string(), "no way in");
        assert_eq!(
            err.source().map(ToString::to_string).as_deref(),
            Some("no way in")
        );

        let os = io_err("read", Path::new("/x"), io::Error::from_raw_os_error(13));
        let kept = os
            .source()
            .and_then(|s| s.downcast_ref::<io::Error>())
            .expect("the io::Error itself is the source");
        assert_eq!(kept.raw_os_error(), Some(13), "the OS error code survives");
    }

    #[cfg(unix)]
    #[test]
    fn a_path_that_is_not_utf8_still_names_the_file() {
        use std::os::unix::ffi::OsStrExt as _;
        let path = Path::new(std::ffi::OsStr::from_bytes(b"/state/\xff\xfe.json"));
        let cause = io::Error::from(io::ErrorKind::NotFound);
        let msg = io_err("write", path, cause).to_string();
        assert!(msg.starts_with("write /state/"), "{msg}");
        assert!(msg.contains(".json: "), "{msg}");
    }

    #[test]
    fn boxed_stores_are_send() {
        fn send<T: Send + ?Sized>() {}
        fn send_sync<T: Send + Sync + ?Sized>() {}
        send::<Box<dyn jetty_core::SessionStore>>();
        send::<Box<dyn jetty_core::ConsentStore>>();
        send_sync::<dyn jetty_core::ClientStateStore>();
        send::<Box<dyn jetty_core::ClientStateStore>>();
    }

    #[cfg(unix)]
    #[test]
    fn symlink_named_like_a_temp_is_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("client-state.json");
        let target = temp_in(dir.path(), "target", Some(Duration::from_secs(3600)));
        let link = dir.path().join("client-state.json.3.3.tmp");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        assert_eq!(remove_stale_temps(&path, SystemTime::now()), 0);
        assert!(link.symlink_metadata().is_ok() && target.exists());
    }
}
