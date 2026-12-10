//! The consented write of an adapter's global integration into its settings file.
//!
//! Runs only after the user chose Add in the consent dialog. The file is never left half
//! written: the new contents go to a temp file beside it, synced, then renamed over it.

use std::fs::{self, File, Permissions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use jetty_core::agent::{AgentIntegration, IntegrationError};
use jetty_platform::create_new_private_file;

use crate::files::{MAX_READ, Symlink, open_regular, read_capped, read_regular};
use crate::host::guarded;

/// Why the integration was not written. The original file is untouched in every case but
/// [`NotVerified`](Self::NotVerified), which says what became of it.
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
    /// The adapter panicked; nothing was written.
    #[error("the adapter failed while preparing the change")]
    AdapterPanicked,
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
    /// The file read back without the integration (something else changed it meanwhile).
    #[error("{path} did not keep the change; {after}")]
    NotVerified {
        /// The file.
        path: PathBuf,
        /// What became of it.
        after: AfterFailedVerify,
    },
}

/// What Jetty did with a settings file that read back without the integration.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub(crate) enum AfterFailedVerify {
    /// It still held what Jetty wrote, and the original contents were put back.
    #[error("the original was restored")]
    Restored,
    /// It still held what Jetty wrote, but putting the original back failed.
    #[error("the original could not be put back; its backup is beside it")]
    RestoreFailed,
    /// Jetty had created it and it still held what Jetty wrote: it was removed.
    #[error("the file Jetty created was removed")]
    Removed,
    /// Something else wrote it meanwhile: it was left as it is.
    #[error("something else changed it meanwhile, so Jetty left it as it is")]
    LeftAsIs,
}

/// What to do with a settings file that failed its read-back check, given whether it existed
/// before Jetty wrote it, what it holds now (`None`: unreadable or gone) and what Jetty wrote.
/// Only a file still holding Jetty's own bytes is touched: anything else is another writer's.
fn after_failed_verify(existed: bool, now: Option<&[u8]>, written: &[u8]) -> Undo {
    match (now == Some(written), existed) {
        (false, _) => Undo::Leave,
        (true, true) => Undo::Restore,
        (true, false) => Undo::Remove,
    }
}

/// [`after_failed_verify`]'s decision.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Undo {
    Restore,
    Remove,
    Leave,
}

/// Adds `integration` to the settings file at `path`.
///
/// A symlinked file is followed and its target written (the symlink stays). The original bytes
/// go to `<target>.jetty-backup-<unix seconds>` first. The new contents keep the original's mode
/// (a new file gets 0600), and are read back and checked with
/// [`integration_present`](AgentIntegration::integration_present). A file that already has the
/// integration is left as it is.
///
/// # Errors
/// [`WriteError`]. The original file is unchanged, except after a failed read-back: a file still
/// holding what Jetty wrote gets its original back (or, created by Jetty, is removed), and one
/// another writer changed meanwhile is left alone ([`AfterFailedVerify`]).
pub(crate) fn apply(path: &Path, integration: &dyn AgentIntegration) -> Result<(), WriteError> {
    let target = resolve(path)?;
    let original = read_original(&target)?;
    let new = guarded("apply integration", || {
        integration.apply_integration(original.as_ref().map(|(b, _)| b.as_slice()))
    })
    .ok_or(WriteError::AdapterPanicked)??;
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
    let reread = read_regular(&target, Symlink::Follow).ok();
    // A panic reads as "not there", so the file is put back like any failed read-back.
    if guarded("integration present", || {
        integration.integration_present(reread.as_deref())
    }) == Some(true)
    {
        return Ok(());
    }
    let after = match (
        after_failed_verify(original.is_some(), reread.as_deref(), &new),
        &original,
    ) {
        (Undo::Restore, Some((bytes, _))) => match replace(&target, bytes, perms) {
            Ok(()) => AfterFailedVerify::Restored,
            Err(e) => {
                tracing::error!(path = %target.display(), error = %e, "could not restore the settings file; its backup is beside it");
                AfterFailedVerify::RestoreFailed
            }
        },
        (Undo::Remove, _) => match fs::remove_file(&target) {
            Ok(()) => AfterFailedVerify::Removed,
            Err(e) => {
                tracing::warn!(path = %target.display(), error = %e, "could not remove the settings file Jetty created");
                AfterFailedVerify::LeftAsIs
            }
        },
        _ => AfterFailedVerify::LeftAsIs,
    };
    Err(WriteError::NotVerified {
        path: target,
        after,
    })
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

/// The target's bytes and mode, or `None` when it does not exist. Opened once, without waiting
/// on a FIFO, and checked through that open file.
fn read_original(target: &Path) -> Result<Option<(Vec<u8>, Permissions)>, WriteError> {
    let read_err = |source| WriteError::Read {
        path: target.to_path_buf(),
        source,
    };
    let (file, meta) = match open_regular(target, Symlink::Follow) {
        Ok(opened) => opened,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) if e.kind() == io::ErrorKind::InvalidInput => {
            return Err(WriteError::NotAFile(target.to_path_buf()));
        }
        Err(e) => return Err(read_err(e)),
    };
    if meta.len() > MAX_READ {
        return Err(WriteError::NotAFile(target.to_path_buf()));
    }
    let bytes = read_capped(file).map_err(read_err)?;
    Ok(Some((bytes, meta.permissions())))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_file_still_holding_what_jetty_wrote_is_undone() {
        let written = b"jetty";
        assert_eq!(
            after_failed_verify(true, Some(written), written),
            Undo::Restore
        );
        assert_eq!(
            after_failed_verify(false, Some(written), written),
            Undo::Remove
        );
        for existed in [true, false] {
            assert_eq!(
                after_failed_verify(existed, Some(b"theirs"), written),
                Undo::Leave,
                "another writer's file is never clobbered or removed"
            );
            assert_eq!(after_failed_verify(existed, None, written), Undo::Leave);
        }
    }

    #[test]
    fn a_failed_verify_says_what_became_of_the_file() {
        let msg = |after| {
            WriteError::NotVerified {
                path: PathBuf::from("/c/settings.json"),
                after,
            }
            .to_string()
        };
        assert_eq!(
            msg(AfterFailedVerify::Restored),
            "/c/settings.json did not keep the change; the original was restored"
        );
        for after in [
            AfterFailedVerify::RestoreFailed,
            AfterFailedVerify::Removed,
            AfterFailedVerify::LeftAsIs,
        ] {
            let text = msg(after);
            assert!(!text.contains("restored"), "{text}");
            assert!(text.starts_with("/c/settings.json did not keep the change; "));
        }
        assert!(msg(AfterFailedVerify::RestoreFailed).contains("backup"));
    }

    /// The host honours one `Add` per question, so `apply` on a file that already has the
    /// integration is reached only through a race; it still changes nothing.
    #[test]
    fn apply_leaves_a_file_with_the_integration_alone() {
        use crate::{ClaudeCodeAdapter, ClaudeConfig};
        let dir = tempfile::tempdir().unwrap();
        let adapter = ClaudeCodeAdapter::new(ClaudeConfig {
            config_dir: dir.path().to_path_buf(),
            hook_command: vec!["/opt/jetty/jetty-server".into(), "hook".into()],
        });
        let path = dir.path().join("settings.json");
        apply(&path, &adapter).unwrap();
        let first = fs::read(&path).unwrap();
        apply(&path, &adapter).unwrap();
        assert_eq!(fs::read(&path).unwrap(), first);
        let names: Vec<_> = fs::read_dir(dir.path()).unwrap().collect();
        assert_eq!(names.len(), 1, "no backup, no temp file");
    }
}
