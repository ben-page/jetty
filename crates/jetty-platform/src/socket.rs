//! The per-user server socket and peer checks.

use crate::paths::PlatformError;
use interprocess::local_socket::{
    GenericFilePath, Listener, ListenerOptions, Stream, ToFsName, prelude::*,
};
use rustix::fs::{FlockOperation, flock};
use rustix::io::Errno;
use std::fs::File;
use std::io;
use std::path::Path;

/// Binds the server socket at the default path.
///
/// # Errors
/// See [`socket_path`](crate::socket_path) and [`listen_at`].
pub fn listen() -> Result<Listener, PlatformError> {
    listen_at(&crate::socket_path()?)
}

/// Connects to the server socket at the default path.
///
/// # Errors
/// See [`socket_path`](crate::socket_path) and [`connect_at`].
pub fn connect() -> Result<Stream, PlatformError> {
    connect_at(&crate::socket_path()?)
}

fn bind(path: &Path) -> io::Result<Listener> {
    let name = path.to_fs_name::<GenericFilePath>()?;
    // Dropping the listener removes the file (clean exit). After a crash the
    // file stays behind; `listen_at` removes it only once a connect fails.
    ListenerOptions::new().name(name).create_sync()
}

/// Binds a listener at `path`.
///
/// Callers that may race with another server start-up must hold a
/// [`ServerLock`] first (`bind` and `listen` are separate steps, so without
/// the lock a half-started server could be mistaken for a stale one).
///
/// If the path is already bound, a connect is tried: success means a server is
/// running ([`PlatformError::AlreadyRunning`]); `ConnectionRefused` or
/// `NotFound` means the file is stale, so it is removed and the bind is
/// retried once. Any other connect error is returned unchanged.
///
/// # Errors
/// [`PlatformError::AlreadyRunning`] or an I/O error.
pub fn listen_at(path: &Path) -> Result<Listener, PlatformError> {
    match bind(path) {
        Ok(l) => Ok(l),
        Err(e) if e.kind() == io::ErrorKind::AddrInUse => {
            match raw_connect(path) {
                Ok(_) => {
                    return Err(PlatformError::AlreadyRunning {
                        path: path.to_path_buf(),
                    });
                }
                Err(e) if is_stale(&e) => {}
                Err(e) => return Err(PlatformError::io("probe", path, e)),
            }
            std::fs::remove_file(path).map_err(|e| PlatformError::io("remove stale", path, e))?;
            bind(path).map_err(|e| PlatformError::io("bind", path, e))
        }
        Err(e) => Err(PlatformError::io("bind", path, e)),
    }
}

/// Connects to the server socket at `path`.
///
/// # Errors
/// An I/O error with the path as context.
pub fn connect_at(path: &Path) -> Result<Stream, PlatformError> {
    raw_connect(path).map_err(|e| PlatformError::io("connect", path, e))
}

fn raw_connect(path: &Path) -> io::Result<Stream> {
    Stream::connect(path.to_fs_name::<GenericFilePath>()?)
}

fn is_stale(e: &io::Error) -> bool {
    matches!(
        e.kind(),
        io::ErrorKind::ConnectionRefused | io::ErrorKind::NotFound
    )
}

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
    let file = crate::proc::open_private_no_truncate(&path)
        .map_err(|e| PlatformError::io("open lock", &path, e))?;
    match flock(&file, FlockOperation::NonBlockingLockExclusive) {
        Ok(()) => Ok(ServerLock { _file: file }),
        Err(Errno::WOULDBLOCK) => Err(PlatformError::AlreadyRunning { path }),
        Err(e) => Err(PlatformError::io("lock", &path, e.into())),
    }
}

/// This process's effective user id.
#[must_use]
pub fn own_euid() -> u32 {
    rustix::process::geteuid().as_raw()
}

/// Whether the peer of `s` runs as our effective user. `false` on any error.
#[must_use]
pub fn peer_is_us(s: &Stream) -> bool {
    s.peer_creds()
        .ok()
        .and_then(|c| c.euid())
        .is_some_and(|uid| uid == own_euid())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    #[test]
    fn listen_connect_roundtrip_and_peer_is_us() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("s.sock");
        let listener = listen_at(&path).unwrap();
        let server = std::thread::spawn(move || {
            let mut s = listener.accept().unwrap();
            assert!(peer_is_us(&s));
            let mut buf = [0u8; 4];
            s.read_exact(&mut buf).unwrap();
            s.write_all(&buf).unwrap();
        });
        let mut c = connect_at(&path).unwrap();
        assert!(peer_is_us(&c));
        c.write_all(b"ping").unwrap();
        let mut buf = [0u8; 4];
        c.read_exact(&mut buf).unwrap();
        assert_eq!(&buf, b"ping");
        server.join().unwrap();
    }

    #[test]
    fn stale_socket_is_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("s.sock");
        // A crashed server leaves its socket file behind; a plain std listener
        // dropped without unlinking reproduces that.
        drop(std::os::unix::net::UnixListener::bind(&path).unwrap());
        assert!(path.exists());
        let _again = listen_at(&path).unwrap();
        assert!(connect_at(&path).is_ok());
    }

    #[test]
    fn live_server_is_not_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("s.sock");
        let _first = listen_at(&path).unwrap();
        assert!(matches!(
            listen_at(&path),
            Err(PlatformError::AlreadyRunning { .. })
        ));
    }

    #[test]
    fn server_lock_is_exclusive() {
        let dir = tempfile::tempdir().unwrap();
        let first = lock_server(dir.path()).unwrap();
        assert!(matches!(
            lock_server(dir.path()),
            Err(PlatformError::AlreadyRunning { .. })
        ));
        drop(first);
        assert!(lock_server(dir.path()).is_ok());
    }

    #[test]
    fn listen_at_only_replaces_refused_sockets() {
        // A regular file at the path: bind gives AddrInUse, connect gives
        // ConnectionRefused (stale, replaced). A path whose parent is a file
        // fails bind with a non-AddrInUse error, which is returned untouched.
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("f");
        std::fs::write(&file, b"x").unwrap();
        let err = listen_at(&file.join("s.sock")).unwrap_err();
        assert!(matches!(err, PlatformError::Io { .. }));
        assert!(file.exists());
        assert!(is_stale(&io::Error::from(io::ErrorKind::ConnectionRefused)));
        assert!(is_stale(&io::Error::from(io::ErrorKind::NotFound)));
        assert!(!is_stale(&io::Error::from(io::ErrorKind::PermissionDenied)));
        assert!(!is_stale(&io::Error::from(io::ErrorKind::TimedOut)));
    }
}
