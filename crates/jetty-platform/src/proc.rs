//! File descriptors, `/proc` and private files.

use std::fs::{File, OpenOptions};
use std::io;
use std::os::fd::{AsFd, BorrowedFd, OwnedFd, RawFd};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::Path;
use std::time::{Duration, Instant};

use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::io::Errno;

/// Waits until `fd` is readable (or hung up / errored, so a following read
/// reports it). `None` blocks; `Some(Duration::ZERO)` checks right now.
/// Returns `Ok(false)` on timeout. Interrupted waits (EINTR) are retried with
/// the remaining time.
///
/// # Errors
/// Any other `poll` failure.
pub fn poll_readable(fd: impl AsFd, timeout: Option<Duration>) -> io::Result<bool> {
    let deadline = timeout.map(|t| Instant::now() + t);
    loop {
        let ts = deadline.map(|d| {
            let left = d.saturating_duration_since(Instant::now());
            Timespec {
                tv_sec: i64::try_from(left.as_secs()).unwrap_or(i64::MAX),
                tv_nsec: i64::from(left.subsec_nanos()),
            }
        });
        let mut fds = [PollFd::new(&fd, PollFlags::IN)];
        match poll(&mut fds, ts.as_ref()) {
            Ok(n) => return Ok(n > 0),
            Err(Errno::INTR) => {}
            Err(e) => return Err(e.into()),
        }
    }
}

/// Duplicates a raw file descriptor into an independently owned one.
///
/// `portable-pty` exposes its master only as a raw fd; this lets callers hold
/// their own handle (and poll it) without touching the original.
///
/// # Errors
/// Any `dup` failure (for example `EBADF` if `raw` is not open).
#[allow(unsafe_code)]
pub fn dup_raw_fd(raw: RawFd) -> io::Result<OwnedFd> {
    // SAFETY: the caller passes an fd it owns and keeps open for the duration
    // of this call; the borrow does not outlive it, and the result is a fresh
    // duplicate that owns its own descriptor.
    let borrowed = unsafe { BorrowedFd::borrow_raw(raw) };
    Ok(rustix::io::dup(borrowed)?)
}

/// The working directory of process `pid`, from `/proc/<pid>/cwd`.
#[must_use]
pub fn proc_cwd(pid: i32) -> Option<String> {
    std::fs::read_link(format!("/proc/{pid}/cwd"))
        .ok()
        .and_then(|p| p.into_os_string().into_string().ok())
}

/// Creates (or truncates) `path` for writing with mode 0600.
///
/// # Errors
/// Any I/O error from opening the file.
pub fn create_private_file(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)
}

/// Opens (creating with mode 0600) `path` for writing without truncating it.
pub(crate) fn open_private_no_truncate(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(path)
}

/// Creates `path` and any missing parents; directories created get mode 0700.
///
/// # Errors
/// Any I/O error from creating the directories.
pub fn create_private_dir_all(path: &Path) -> io::Result<()> {
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn poll_readable_reports_data_and_timeout() {
        let (r, w) = rustix::pipe::pipe().unwrap();
        assert!(!poll_readable(&r, Some(Duration::ZERO)).unwrap());
        assert!(!poll_readable(&r, Some(Duration::from_millis(10))).unwrap());
        File::from(w).write_all(b"x").unwrap();
        assert!(poll_readable(&r, Some(Duration::ZERO)).unwrap());
        assert!(poll_readable(&r, None).unwrap());
    }

    #[test]
    fn dup_raw_fd_is_independent_and_rejects_bad_fd() {
        use std::io::Read;
        use std::os::fd::AsRawFd;
        let (r, w) = rustix::pipe::pipe().unwrap();
        let dup = dup_raw_fd(r.as_raw_fd()).unwrap();
        assert_ne!(dup.as_raw_fd(), r.as_raw_fd());
        drop(r);
        File::from(w).write_all(b"x").unwrap();
        let mut buf = [0u8; 1];
        File::from(dup).read_exact(&mut buf).unwrap();
        assert_eq!(&buf, b"x");
        assert!(dup_raw_fd(1_000_000).is_err());
    }

    #[test]
    fn proc_cwd_of_self() {
        let pid = i32::try_from(std::process::id()).unwrap();
        let cwd = std::env::current_dir().unwrap();
        assert_eq!(proc_cwd(pid).as_deref(), cwd.to_str());
        assert_eq!(proc_cwd(i32::MAX), None);
    }

    #[test]
    fn private_file_is_0600() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("f");
        drop(create_private_file(&p).unwrap());
        let mode = std::fs::metadata(&p).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
}
