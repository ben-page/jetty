//! Exclusive, non-blocking locks on files (`flock`): the server's single-instance lock and the
//! state folder's lock. The OS releases a lock when its process dies.

use crate::paths::PlatformError;
use rustix::fs::{FlockOperation, flock};
use rustix::io::Errno;
use std::fs::File;
use std::path::Path;

/// Exclusive single-instance lock for the server; released on drop (and by the
/// OS if the process dies).
#[derive(Debug)]
pub struct ServerLock {
    _file: File,
}

/// Takes the server lock `<runtime_dir>/server.lock` (mode 0600, never
/// truncated) without blocking.
///
/// # Errors
/// [`PlatformError::AlreadyRunning`] if another process holds it, or an I/O
/// error.
pub fn lock_server(runtime_dir: &Path) -> Result<ServerLock, PlatformError> {
    let path = runtime_dir.join("server.lock");
    lock_exclusive(&path, PlatformError::AlreadyRunning { path: path.clone() })
        .map(|file| ServerLock { _file: file })
}

/// Exclusive lock on the state folder, held by the server for its whole run so
/// two servers never write the same store files; released on drop (and by the
/// OS if the process dies).
#[derive(Debug)]
pub struct StateLock {
    _file: File,
}

/// Takes the state lock `<state_dir>/state.lock` (mode 0600, never truncated)
/// without blocking, creating `state_dir` (private) if it is missing.
///
/// # Errors
/// [`PlatformError::StateInUse`] if another process holds it, or an I/O error.
pub fn lock_state(state_dir: &Path) -> Result<StateLock, PlatformError> {
    crate::proc::create_private_dir_all(state_dir)
        .map_err(|e| PlatformError::io("create", state_dir, e))?;
    let path = state_dir.join("state.lock");
    lock_exclusive(&path, PlatformError::StateInUse { path: path.clone() })
        .map(|file| StateLock { _file: file })
}

/// Opens `path` (mode 0600, never truncated) and locks it exclusively without
/// blocking; `held` is the error when another process holds the lock.
fn lock_exclusive(path: &Path, held: PlatformError) -> Result<File, PlatformError> {
    let file = crate::proc::open_private_no_truncate(path)
        .map_err(|e| PlatformError::io("open lock", path, e))?;
    match flock(&file, FlockOperation::NonBlockingLockExclusive) {
        Ok(()) => Ok(file),
        Err(Errno::WOULDBLOCK) => Err(held),
        Err(e) => Err(PlatformError::io("lock", path, e.into())),
    }
}
