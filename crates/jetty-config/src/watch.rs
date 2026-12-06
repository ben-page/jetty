//! Live reload of the config file.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher as _};

use crate::settings::{ConfigError, Settings, load};

const DEBOUNCE: Duration = Duration::from_millis(200);

/// Keeps the watch alive; dropping it stops watching.
#[derive(Debug)]
pub struct Watcher {
    _inner: Arc<Mutex<RecommendedWatcher>>,
}

/// Watches `path` and calls `on_change` with the reloaded settings (or the
/// error) after each burst of changes, debounced by 200 ms.
///
/// The parent directory is watched (editors save via rename) and events are
/// filtered by file name, so the file may be created after this call. A
/// missing parent directory is created (`create_dir_all`) so live reload works
/// on first run. If `path` is a symlink, the directory of its target is
/// watched too (and moved when the link is re-pointed), since edits land
/// there. Only the final resolved directory is watched: a dangling link whose
/// target appears later, and the intermediate links of a chain, are not
/// noticed until the link's own directory sees an event. `on_change` runs on the watcher's own thread.
///
/// # Errors
/// [`ConfigError::Watch`] if the watch cannot be established.
pub fn watch(
    path: &Path,
    on_change: impl Fn(Result<Settings, ConfigError>) + Send + 'static,
) -> Result<Watcher, ConfigError> {
    let werr = |source| ConfigError::Watch {
        path: path.to_owned(),
        source,
    };
    let dir = match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p.to_owned(),
        _ => PathBuf::from("."),
    };
    let Some(name) = path.file_name().map(std::ffi::OsStr::to_owned) else {
        return Err(werr(notify::Error::generic("path has no file name")));
    };
    std::fs::create_dir_all(&dir).map_err(|e| werr(notify::Error::io(e)))?;
    let (tx, rx) = mpsc::channel::<()>();
    // The target file's name while the config file is a symlink (else unset).
    let target_name = Arc::new(Mutex::new(None::<OsString>));
    let filter_target = Arc::clone(&target_name);
    let mut inner = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
        if let Ok(ev) = res
            && !matches!(ev.kind, EventKind::Access(_))
            && ev.paths.iter().any(|p| {
                let n = p.file_name();
                n == Some(&name)
                    || filter_target
                        .lock()
                        .is_ok_and(|t| n.is_some() && n == t.as_deref())
            })
        {
            let _ = tx.send(());
        }
    })
    .map_err(werr)?;
    inner
        .watch(&dir, RecursiveMode::NonRecursive)
        .map_err(werr)?;
    let mut target = Target::default();
    target.follow(&mut inner, path, &dir, &target_name);

    let inner = Arc::new(Mutex::new(inner));
    let weak = Arc::downgrade(&inner);
    let path = path.to_owned();
    std::thread::Builder::new()
        .name("jetty-config-watch".to_owned())
        .spawn(move || {
            // Ends when the watcher (and with it the sender) is dropped.
            while rx.recv().is_ok() {
                loop {
                    match rx.recv_timeout(DEBOUNCE) {
                        Ok(()) => {}
                        Err(mpsc::RecvTimeoutError::Timeout) => break,
                        Err(mpsc::RecvTimeoutError::Disconnected) => return,
                    }
                }
                // The link may now point elsewhere: move the target watch.
                let Some(inner) = weak.upgrade() else { return };
                if let Ok(mut w) = inner.lock() {
                    target.follow(&mut *w, &path, &dir, &target_name);
                }
                drop(inner);
                on_change(load(&path));
            }
        })
        .map_err(|e| werr(notify::Error::io(e)))?;
    Ok(Watcher { _inner: inner })
}

/// The second watch: the directory holding a symlinked config file's target.
#[derive(Default)]
struct Target {
    dir: Option<PathBuf>,
}

impl Target {
    /// Re-resolves `path` and moves the second watch to the target's
    /// directory. A dangling link, or a target in the link's own directory,
    /// leaves no second watch. Never unwatches `own_dir`.
    fn follow(
        &mut self,
        watcher: &mut impl notify::Watcher,
        path: &Path,
        own_dir: &Path,
        name: &Mutex<Option<OsString>>,
    ) {
        let resolved = std::fs::canonicalize(path).ok();
        let new_dir = resolved
            .as_deref()
            .and_then(Path::parent)
            .filter(|d| std::fs::canonicalize(own_dir).ok().as_deref() != Some(*d))
            .map(Path::to_owned);
        if let Ok(mut n) = name.lock() {
            *n = resolved
                .as_deref()
                .and_then(Path::file_name)
                .map(OsString::from);
        }
        if new_dir == self.dir {
            return;
        }
        if let Some(old) = self.dir.take() {
            let _ = watcher.unwatch(&old);
        }
        if let Some(d) = new_dir
            && watcher.watch(&d, RecursiveMode::NonRecursive).is_ok()
        {
            self.dir = Some(d);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WAIT: Duration = Duration::from_secs(2);

    /// Atomic save: write a temp file, then rename it over the target.
    fn save(path: &Path, text: &str) {
        let tmp = path.with_extension("toml.tmp");
        std::fs::write(&tmp, text).unwrap();
        std::fs::rename(&tmp, path).unwrap();
    }

    fn start(path: &Path) -> (Watcher, mpsc::Receiver<Result<Settings, ConfigError>>) {
        let (tx, rx) = mpsc::channel();
        let w = watch(path, move |r| {
            let _ = tx.send(r);
        })
        .unwrap();
        (w, rx)
    }

    #[test]
    fn watch_reports_change() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let (_w, rx) = start(&path);

        save(&path, "scrollback_lines = 123\n");
        let s = rx.recv_timeout(WAIT).unwrap().unwrap();
        assert_eq!(s.scrollback_lines, 123);

        // A bad edit is reported as an error...
        save(&path, "scrollback_lines = \n");
        assert!(rx.recv_timeout(WAIT).unwrap().is_err());

        // ...and a later good edit recovers.
        save(&path, "scrollback_lines = 7\n");
        let s = rx.recv_timeout(WAIT).unwrap().unwrap();
        assert_eq!(s.scrollback_lines, 7);
    }

    #[test]
    fn watch_reports_atomic_rename_save() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(&path, "scrollback_lines = 1\n").unwrap();
        let (_w, rx) = start(&path);
        save(&path, "scrollback_lines = 42\n");
        assert_eq!(rx.recv_timeout(WAIT).unwrap().unwrap().scrollback_lines, 42);
    }

    #[test]
    fn watch_creates_missing_dir_and_reports_new_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("jetty").join("config.toml");
        assert!(!path.parent().unwrap().exists());
        let (_w, rx) = start(&path);
        assert!(path.parent().unwrap().is_dir());
        save(&path, "scrollback_lines = 9\n");
        assert_eq!(rx.recv_timeout(WAIT).unwrap().unwrap().scrollback_lines, 9);
    }

    #[test]
    fn watch_ignores_unrelated_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let (_w, rx) = start(&path);
        std::fs::write(dir.path().join("other.toml"), "x = 1\n").unwrap();
        std::fs::write(dir.path().join("config.toml.bak"), "x = 1\n").unwrap();
        // Bounded negative wait: longer than the 200 ms debounce.
        assert!(rx.recv_timeout(Duration::from_millis(600)).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn watch_follows_a_symlinked_file() {
        let root = tempfile::tempdir().unwrap();
        let (a, b) = (root.path().join("A"), root.path().join("B"));
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        let real = b.join("real.toml");
        std::fs::write(&real, "scrollback_lines = 1\n").unwrap();
        let link = a.join("config.toml");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let (_w, rx) = start(&link);
        save(&real, "scrollback_lines = 11\n");
        assert_eq!(rx.recv_timeout(WAIT).unwrap().unwrap().scrollback_lines, 11);
    }

    #[cfg(unix)]
    #[test]
    fn watch_follows_a_retargeted_symlink() {
        let root = tempfile::tempdir().unwrap();
        let (a, b, c) = (
            root.path().join("A"),
            root.path().join("B"),
            root.path().join("C"),
        );
        for d in [&a, &b, &c] {
            std::fs::create_dir_all(d).unwrap();
        }
        let (real, other) = (b.join("real.toml"), c.join("real.toml"));
        std::fs::write(&real, "scrollback_lines = 1\n").unwrap();
        std::fs::write(&other, "scrollback_lines = 2\n").unwrap();
        let link = a.join("config.toml");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let (_w, rx) = start(&link);

        let tmp = a.join("config.toml.new");
        std::os::unix::fs::symlink(&other, &tmp).unwrap();
        std::fs::rename(&tmp, &link).unwrap();
        assert_eq!(rx.recv_timeout(WAIT).unwrap().unwrap().scrollback_lines, 2);

        save(&other, "scrollback_lines = 12\n");
        assert_eq!(rx.recv_timeout(WAIT).unwrap().unwrap().scrollback_lines, 12);
        // The old target's directory is no longer watched.
        std::fs::write(&real, "scrollback_lines = 99\n").unwrap();
        assert!(rx.recv_timeout(Duration::from_millis(600)).is_err());
    }
}
