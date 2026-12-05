//! Live reload of the config file.

use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::Duration;

use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher as _};

use crate::settings::{ConfigError, Settings, load};

const DEBOUNCE: Duration = Duration::from_millis(200);

/// Keeps the watch alive; dropping it stops watching.
#[derive(Debug)]
pub struct Watcher {
    _inner: RecommendedWatcher,
}

/// Watches `path` and calls `on_change` with the reloaded settings (or the
/// error) after each burst of changes, debounced by 200 ms.
///
/// The parent directory is watched (editors save via rename) and events are
/// filtered by file name, so the file may be created after this call; the
/// directory itself must exist. `on_change` runs on the watcher's own thread.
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
    let (tx, rx) = mpsc::channel::<()>();
    let mut inner = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
        if let Ok(ev) = res
            && !matches!(ev.kind, EventKind::Access(_))
            && ev.paths.iter().any(|p| p.file_name() == Some(&name))
        {
            let _ = tx.send(());
        }
    })
    .map_err(werr)?;
    inner
        .watch(&dir, RecursiveMode::NonRecursive)
        .map_err(werr)?;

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
                on_change(load(&path));
            }
        })
        .map_err(|e| werr(notify::Error::io(e)))?;
    Ok(Watcher { _inner: inner })
}

#[cfg(test)]
mod tests {
    use super::*;

    const WAIT: Duration = Duration::from_secs(2);

    #[test]
    fn watch_reports_change() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let (tx, rx) = mpsc::channel();
        let _w = watch(&path, move |r| {
            let _ = tx.send(r);
        })
        .unwrap();

        std::fs::write(&path, "scrollback_lines = 123\n").unwrap();
        let s = rx.recv_timeout(WAIT).unwrap().unwrap();
        assert_eq!(s.scrollback_lines, 123);

        // A bad edit is reported as an error...
        std::fs::write(&path, "scrollback_lines = \n").unwrap();
        assert!(rx.recv_timeout(WAIT).unwrap().is_err());

        // ...and a later good edit recovers.
        std::fs::write(&path, "scrollback_lines = 7\n").unwrap();
        let s = rx.recv_timeout(WAIT).unwrap().unwrap();
        assert_eq!(s.scrollback_lines, 7);
    }
}
