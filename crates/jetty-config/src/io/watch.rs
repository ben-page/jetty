//! Live reload of the config file.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher as _};

use super::load::load;
use crate::schema::{Loaded, Settings};
use crate::{ConfigError, WatchError};

const DEBOUNCE: Duration = Duration::from_millis(200);

/// A failure of the system's file watch, as its message: no `notify` type
/// reaches a public item.
fn backend(e: &notify::Error) -> WatchError {
    WatchError::Backend(e.to_string())
}

/// Keeps the watch alive; dropping it stops watching.
#[derive(Debug)]
pub struct Watcher {
    _inner: Arc<Mutex<RecommendedWatcher>>,
}

/// Watches `path` and calls `on_change` with each reload after each burst of
/// changes, debounced by 200 ms: [`watch_changes`] with a [`load`] on each
/// signal.
///
/// The first reload loads over `base` (what the caller runs on); each later
/// one over the previous reload's settings, so a key that fails keeps the
/// value in use, and a file that is not TOML changes nothing. `on_change`
/// runs on the watcher's own thread.
///
/// # Errors
/// As [`watch_changes`].
pub fn watch(
    path: &Path,
    base: Settings,
    on_change: impl Fn(Loaded) + Send + 'static,
) -> Result<Watcher, ConfigError> {
    let file = path.to_owned();
    let mut last = base;
    watch_with(path, move || {
        let loaded = load(&file, &last);
        last.clone_from(&loaded.settings);
        on_change(loaded);
    })
}

/// Watches `path` and calls `on_change` once after each burst of changes,
/// debounced by 200 ms. It only signals: the file is not read, so a caller
/// that must order its reads (the settings writer) reads it itself.
///
/// The parent directory is watched (editors save via rename) and events are
/// filtered by file name, so the file may be created after this call. A
/// missing parent directory is created (`create_dir_all`) so live reload works
/// on first run. If `path` is a symlink, the directory of its target is
/// watched too (and moved when the link is re-pointed), since edits land
/// there. Only the final resolved directory is watched: a dangling link whose
/// target appears later, and the intermediate links of a chain, are not
/// noticed until the link's own directory sees an event. `on_change` runs on
/// the watcher's own thread.
///
/// # Errors
/// [`ConfigError::Watch`] if the watch cannot be established, with its
/// [`WatchError`].
pub fn watch_changes(
    path: &Path,
    on_change: impl Fn() + Send + 'static,
) -> Result<Watcher, ConfigError> {
    watch_with(path, on_change)
}

/// The watch behind [`watch`] and [`watch_changes`]: `on_change` runs on the
/// `jetty-config-watch` thread after each debounced burst, after the target
/// watch has followed a re-pointed link.
fn watch_with(
    path: &Path,
    mut on_change: impl FnMut() + Send + 'static,
) -> Result<Watcher, ConfigError> {
    let werr = |source: WatchError| ConfigError::Watch {
        path: path.to_owned(),
        source,
    };
    let dir = match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p.to_owned(),
        _ => PathBuf::from("."),
    };
    let Some(name) = path.file_name().map(std::ffi::OsStr::to_owned) else {
        return Err(werr(WatchError::NoFileName));
    };
    std::fs::create_dir_all(&dir).map_err(|source| {
        werr(WatchError::CreateDir {
            dir: dir.clone(),
            source,
        })
    })?;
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
    .map_err(|e| werr(backend(&e)))?;
    inner
        .watch(&dir, RecursiveMode::NonRecursive)
        .map_err(|e| werr(backend(&e)))?;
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
                on_change();
            }
        })
        .map_err(|e| werr(WatchError::Thread(e)))?;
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

    fn start(path: &Path) -> (Watcher, mpsc::Receiver<Loaded>) {
        start_over(path, Settings::default())
    }

    /// Watches `path`, the first reload loading over `base`.
    fn start_over(path: &Path, base: Settings) -> (Watcher, mpsc::Receiver<Loaded>) {
        let (tx, rx) = mpsc::channel();
        let w = watch(path, base, move |r| {
            let _ = tx.send(r);
        })
        .unwrap();
        (w, rx)
    }

    /// The next reload's settings, which must have no error.
    fn next_good(rx: &mpsc::Receiver<Loaded>) -> Settings {
        let l = rx.recv_timeout(WAIT).unwrap();
        assert!(l.errors.is_empty(), "{:?}", l.errors);
        l.settings
    }

    /// The error `watch` gives for `path`; it must fail.
    fn refused(path: &Path) -> ConfigError {
        watch(path, Settings::default(), |_| {}).unwrap_err()
    }

    #[test]
    fn a_path_with_no_file_name_is_its_own_error() {
        for path in ["", "/", ".."] {
            let err = refused(Path::new(path));
            assert!(
                matches!(&err, ConfigError::Watch { path: p, source: WatchError::NoFileName }
                    if p == Path::new(path)),
                "{path:?}: {err:?}"
            );
            assert!(err.to_string().contains("no file name"), "{err}");
        }
        // A file where the parent directory should be: the directory cannot
        // be created, which is its own case too.
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("file");
        std::fs::write(&file, "").unwrap();
        let path = file.join("config.toml");
        let err = refused(&path);
        assert!(
            matches!(&err, ConfigError::Watch { source: WatchError::CreateDir { dir, .. }, .. }
                if dir == &file),
            "{err:?}"
        );
        assert!(
            err.to_string().contains("cannot create the directory"),
            "{err}"
        );
    }

    #[test]
    fn watch_reports_change() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let (_w, rx) = start(&path);

        save(&path, "scrollback_lines = 123\n");
        assert_eq!(next_good(&rx).scrollback_lines, 123);

        // A bad edit is reported as an error...
        save(&path, "scrollback_lines = \n");
        assert!(!rx.recv_timeout(WAIT).unwrap().errors.is_empty());

        // ...and a later good edit recovers.
        save(&path, "scrollback_lines = 7\n");
        assert_eq!(next_good(&rx).scrollback_lines, 7);
    }

    /// Watches `path` for changes only; each signal arrives as a `()`.
    fn start_changes(path: &Path) -> (Watcher, mpsc::Receiver<()>) {
        let (tx, rx) = mpsc::channel();
        let w = watch_changes(path, move || {
            let _ = tx.send(());
        })
        .unwrap();
        (w, rx)
    }

    #[test]
    fn watch_changes_signals_without_reading_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let (_w, rx) = start_changes(&path);
        // A plain write.
        std::fs::write(&path, "scrollback_lines = 1\n").unwrap();
        rx.recv_timeout(WAIT).unwrap();
        // A rename over the file, of one nobody can read: only the change
        // is signalled; reading is the caller's business.
        let tmp = path.with_extension("toml.tmp");
        std::fs::write(&tmp, "scrollback_lines = \n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o000)).unwrap();
        }
        while rx.try_recv().is_ok() {}
        std::fs::rename(&tmp, &path).unwrap();
        rx.recv_timeout(WAIT).unwrap();
        // One burst, one signal.
        assert!(rx.recv_timeout(Duration::from_millis(600)).is_err());
    }

    #[test]
    fn a_bad_save_after_a_good_one_keeps_the_good_values() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let mut base = Settings::default();
        base.font.size_px = 30.0;
        let (_w, rx) = start_over(&path, base);

        save(&path, "scrollback_lines = 123\n[font]\nsize_px = 20.0\n");
        assert_eq!(next_good(&rx).font.size_px, 20.0);

        // The bad key keeps the last result's value, not the base given at start.
        save(&path, "scrollback_lines = 456\n[font]\nsize_px = 999.0\n");
        let l = rx.recv_timeout(WAIT).unwrap();
        assert_eq!(l.settings.scrollback_lines, 456);
        assert_eq!(l.settings.font.size_px, 20.0);
        let costs: Vec<_> = l.errors.iter().map(ConfigError::key).collect();
        assert_eq!(costs, [Some("font")]);

        // A later good save reports no errors.
        save(&path, "scrollback_lines = 7\n");
        let s = next_good(&rx);
        assert_eq!((s.scrollback_lines, s.font.size_px), (7, 14.0));
    }

    #[test]
    fn watch_reports_atomic_rename_save() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(&path, "scrollback_lines = 1\n").unwrap();
        let (_w, rx) = start(&path);
        save(&path, "scrollback_lines = 42\n");
        assert_eq!(next_good(&rx).scrollback_lines, 42);
    }

    #[test]
    fn watch_creates_missing_dir_and_reports_new_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("jetty").join("config.toml");
        assert!(!path.parent().unwrap().exists());
        let (_w, rx) = start(&path);
        assert!(path.parent().unwrap().is_dir());
        save(&path, "scrollback_lines = 9\n");
        assert_eq!(next_good(&rx).scrollback_lines, 9);
    }

    #[test]
    fn watch_ignores_unrelated_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let (_w, rx) = start(&path);
        std::fs::write(dir.path().join("other.toml"), "x = 1\n").unwrap();
        std::fs::write(dir.path().join("config.toml.bak"), "x = 1\n").unwrap();
        // The settings writer's lock file.
        std::fs::write(crate::io::lock_path(&path).unwrap(), "").unwrap();
        // A symlinked config file: its lock sits in the target's directory.
        #[cfg(unix)]
        let (_lw, lrx) = {
            let real = dir.path().join("real");
            std::fs::create_dir(&real).unwrap();
            std::fs::write(real.join("real.toml"), "").unwrap();
            let link = dir.path().join("link").join("config.toml");
            std::fs::create_dir(link.parent().unwrap()).unwrap();
            std::os::unix::fs::symlink(real.join("real.toml"), &link).unwrap();
            let watched = start(&link);
            let lock = crate::io::lock_path(&link).unwrap();
            assert_eq!(lock, real.join(".real.toml.jetty-lock"));
            std::fs::write(lock, "").unwrap();
            watched
        };
        // Bounded negative wait: longer than the 200 ms debounce.
        assert!(rx.recv_timeout(Duration::from_millis(600)).is_err());
        #[cfg(unix)]
        assert!(lrx.try_recv().is_err());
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
        assert_eq!(next_good(&rx).scrollback_lines, 11);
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
        assert_eq!(next_good(&rx).scrollback_lines, 2);

        save(&other, "scrollback_lines = 12\n");
        assert_eq!(next_good(&rx).scrollback_lines, 12);
        // The old target's directory is no longer watched.
        std::fs::write(&real, "scrollback_lines = 99\n").unwrap();
        assert!(rx.recv_timeout(Duration::from_millis(600)).is_err());
    }
}
