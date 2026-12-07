//! The consented write of an adapter's global integration into its settings file.
//!
//! Runs only after the user chose Add in the consent dialog. The file is never left half
//! written: the new contents go to a temp file beside it, synced, then renamed over it.

use std::fs::{self, File, Permissions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use jetty_core::agent::{AgentAdapter, IntegrationError};
use jetty_platform::create_new_private_file;

use crate::files::MAX_READ;

/// Why the integration was not written. The original file is untouched in every case.
#[derive(Debug, thiserror::Error)]
pub(crate) enum WriteError {
    /// The settings file could not be read.
    #[error("cannot read {path}: {source}")]
    Read {
        /// The file.
        path: PathBuf,
        /// The cause.
        source: io::Error,
    },
    /// The settings file is not a regular file or is implausibly large.
    #[error("{0} is not a settings file Jetty can change")]
    NotAFile(PathBuf),
    /// The adapter would not extend the current contents (invalid JSON, odd shape).
    #[error(transparent)]
    Integration(#[from] IntegrationError),
    /// The backup could not be written.
    #[error("cannot back up {path}: {source}")]
    Backup {
        /// The file.
        path: PathBuf,
        /// The cause.
        source: io::Error,
    },
    /// The new contents could not be written.
    #[error("cannot write {path}: {source}")]
    Write {
        /// The file.
        path: PathBuf,
        /// The cause.
        source: io::Error,
    },
    /// The file read back without the integration (something else changed it meanwhile); the
    /// original contents were put back.
    #[error("{0} did not keep the change; the original was restored")]
    NotVerified(PathBuf),
}

/// Adds `adapter`'s integration to the settings file at `path`.
///
/// A symlinked file is followed and its target written (the symlink stays). The original bytes
/// go to `<target>.jetty-backup-<unix seconds>` first. The new contents keep the original's mode
/// (a new file gets 0600), and are read back and checked with
/// [`integration_present`](AgentAdapter::integration_present). A file that already has the
/// integration is left as it is.
///
/// # Errors
/// [`WriteError`]; the original file is unchanged.
pub(crate) fn apply(path: &Path, adapter: &dyn AgentAdapter) -> Result<(), WriteError> {
    let target = resolve(path)?;
    let original = read_original(&target)?;
    let new = adapter.apply_integration(original.as_ref().map(|(b, _)| b.as_slice()))?;
    if original.as_ref().is_some_and(|(b, _)| *b == new) {
        return Ok(());
    }
    if let Some((bytes, _)) = &original {
        write_backup(&target, bytes).map_err(|source| WriteError::Backup {
            path: target.clone(),
            source,
        })?;
    }
    let perms = original.as_ref().map(|(_, p)| p.clone());
    replace(&target, &new, perms.clone()).map_err(|source| WriteError::Write {
        path: target.clone(),
        source,
    })?;
    let reread = read_capped(&target).ok();
    if adapter.integration_present(reread.as_deref()) {
        return Ok(());
    }
    match &original {
        Some((bytes, _)) => {
            if let Err(e) = replace(&target, bytes, perms) {
                tracing::error!(path = %target.display(), error = %e, "could not restore the settings file; its backup is beside it");
            }
        }
        None => {
            let _ = fs::remove_file(&target);
        }
    }
    Err(WriteError::NotVerified(target))
}

/// The file to write: `path`, or its symlink's final target.
fn resolve(path: &Path) -> Result<PathBuf, WriteError> {
    let read_err = |source| WriteError::Read {
        path: path.to_path_buf(),
        source,
    };
    match fs::symlink_metadata(path) {
        Ok(m) if m.file_type().is_symlink() => fs::canonicalize(path).map_err(read_err),
        Ok(_) => Ok(path.to_path_buf()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(path.to_path_buf()),
        Err(e) => Err(read_err(e)),
    }
}

/// The target's bytes and mode, or `None` when it does not exist.
fn read_original(target: &Path) -> Result<Option<(Vec<u8>, Permissions)>, WriteError> {
    let meta = match fs::metadata(target) {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(source) => {
            return Err(WriteError::Read {
                path: target.to_path_buf(),
                source,
            });
        }
    };
    if !meta.is_file() || meta.len() > MAX_READ {
        return Err(WriteError::NotAFile(target.to_path_buf()));
    }
    let bytes = read_capped(target).map_err(|source| WriteError::Read {
        path: target.to_path_buf(),
        source,
    })?;
    Ok(Some((bytes, meta.permissions())))
}

fn read_capped(p: &Path) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    File::open(p)?.take(MAX_READ).read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// `path` with `suffix` appended to its file name.
fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut s = path.as_os_str().to_owned();
    s.push(suffix);
    PathBuf::from(s)
}

/// Writes `bytes` to a new private `<target>.jetty-backup-<unix seconds>`; a name already taken
/// moves to the next second.
fn write_backup(target: &Path, bytes: &[u8]) -> io::Result<()> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    for n in 0..100 {
        let path = with_suffix(target, &format!(".jetty-backup-{}", now + n));
        let mut f = match create_new_private_file(&path) {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        };
        let written = f.write_all(bytes).and_then(|()| f.sync_all());
        if written.is_err() {
            let _ = fs::remove_file(&path);
        }
        return written;
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "no free backup name",
    ))
}

/// Replaces `target` with `bytes`: a temp file in its folder with mode `perms` (0600 if `None`),
/// synced, renamed over it. The temp file is removed on failure.
fn replace(target: &Path, bytes: &[u8], perms: Option<Permissions>) -> io::Result<()> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let tmp = with_suffix(target, &format!(".jetty-{}-{n}.tmp", std::process::id()));
    let mut f = create_new_private_file(&tmp)?;
    let write = || -> io::Result<()> {
        f.write_all(bytes)?;
        if let Some(p) = perms {
            f.set_permissions(p)?;
        }
        f.sync_all()?;
        fs::rename(&tmp, target)
    };
    write().inspect_err(|_| {
        let _ = fs::remove_file(&tmp);
    })?;
    // Make the rename itself durable; a failure here leaves a correct file.
    if let Some(dir) = target.parent()
        && let Err(e) = File::open(dir).and_then(|d| d.sync_all())
    {
        tracing::debug!(path = %dir.display(), error = %e, "could not sync the settings folder");
    }
    Ok(())
}
