//! File helpers shared by the JSON stores.

use jetty_core::StoreError;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// Writes `bytes` to `path` atomically: a private temp file beside it, synced, then renamed over it.
/// The temp file is removed on failure.
pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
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
