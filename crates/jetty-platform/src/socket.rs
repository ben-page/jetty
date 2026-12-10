//! The per-user server socket and peer checks.

use crate::paths::PlatformError;
use interprocess::local_socket::{
    GenericFilePath, Listener, ListenerOptions, Stream, ToFsName, prelude::*,
};
use rustix::fs::{FlockOperation, flock};
use rustix::io::Errno;
use rustix::net::sockopt::{Timeout, set_socket_timeout};
use std::fs::File;
use std::io;
use std::net::Shutdown;
use std::os::fd::AsFd;
use std::path::Path;
use std::time::Duration;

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

/// Waits for the next connection on `listener`.
///
/// # Errors
/// Any `accept` failure, including the `InvalidInput` that follows
/// [`shutdown_listener`].
pub fn accept(listener: &Listener) -> io::Result<Stream> {
    listener.accept()
}

/// Wakes every thread blocked in [`accept`] on `listener` (it then fails) and
/// makes later accepts fail too. Used to stop an accept loop; the socket file
/// is still removed when the listener is dropped.
///
/// # Errors
/// The `shutdown` call failed.
pub fn shutdown_listener(listener: &Listener) -> io::Result<()> {
    let Listener::UdSocket(l) = listener;
    rustix::net::shutdown(l.as_fd(), rustix::net::Shutdown::Both).map_err(io::Error::from)
}

/// Sets the receive timeout (`SO_RCVTIMEO`) of `stream`; `None` clears it, so
/// reads block again. A read that times out fails with `WouldBlock`.
///
/// # Errors
/// `InvalidInput` for `Some(Duration::ZERO)` (the OS would read it as "no
/// timeout"), or the `setsockopt` failure.
pub fn set_read_timeout(stream: &Stream, timeout: Option<Duration>) -> io::Result<()> {
    if timeout == Some(Duration::ZERO) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "a zero read timeout is not allowed",
        ));
    }
    let Stream::UdSocket(s) = stream;
    set_socket_timeout(s.as_fd(), Timeout::Recv, timeout).map_err(io::Error::from)
}

/// Shuts down both directions of `stream`: reads blocked on other threads
/// return end-of-file and the peer sees the connection close, even while
/// other handles to the stream are still open.
///
/// # Errors
/// The `shutdown` call failed (for example, the peer is already gone).
pub fn shutdown_stream(stream: &Stream) -> io::Result<()> {
    let Stream::UdSocket(s) = stream;
    s.inner().shutdown(Shutdown::Both)
}

/// Shuts down the writing half of `stream`: the peer reads what was already
/// written, then end-of-file, while this side can still read what the peer
/// sends.
///
/// # Errors
/// The `shutdown` call failed (for example, the peer is already gone).
pub fn shutdown_stream_write(stream: &Stream) -> io::Result<()> {
    let Stream::UdSocket(s) = stream;
    s.inner().shutdown(Shutdown::Write)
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

/// The process id of the peer of `s` (`SO_PEERCRED`): for a connected
/// client, the process that created the listening socket. The kernel
/// records it at `connect`/`listen`, so the process may have exited and the
/// pid may name another process by now: open a [`PidFd`](crate::PidFd) on
/// it right away and check its name before acting on it. `None` on any
/// error.
#[must_use]
pub fn peer_pid(s: &Stream) -> Option<u32> {
    s.peer_creds()
        .ok()
        .and_then(|c| c.pid())
        .and_then(|pid| u32::try_from(pid).ok())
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
    fn peer_pid_names_the_listening_process() {
        // Listener and client live in this one test process, so each side's
        // peer is this process.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("s.sock");
        let listener = listen_at(&path).unwrap();
        let c = connect_at(&path).unwrap();
        let s = accept(&listener).unwrap();
        assert_eq!(peer_pid(&c), Some(std::process::id()));
        assert_eq!(peer_pid(&s), Some(std::process::id()));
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
    fn read_timeout_expires_and_can_be_cleared() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("s.sock");
        let listener = listen_at(&path).unwrap();
        let mut c = connect_at(&path).unwrap();
        let s = accept(&listener).unwrap();
        set_read_timeout(&s, Some(std::time::Duration::from_millis(50))).unwrap();
        let mut buf = [0u8; 1];
        let err = (&s).read(&mut buf).unwrap_err();
        assert!(matches!(
            err.kind(),
            io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
        ));
        set_read_timeout(&s, None).unwrap();
        c.write_all(b"x").unwrap();
        (&s).read_exact(&mut buf).unwrap();
        assert_eq!(&buf, b"x");
        assert_eq!(
            set_read_timeout(&s, Some(std::time::Duration::ZERO))
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidInput
        );
    }

    #[test]
    fn shutdown_stream_ends_a_blocked_read() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("s.sock");
        let listener = listen_at(&path).unwrap();
        let _c = connect_at(&path).unwrap();
        let s = std::sync::Arc::new(accept(&listener).unwrap());
        let reader = std::thread::spawn({
            let s = std::sync::Arc::clone(&s);
            move || {
                let mut buf = [0u8; 1];
                (&*s).read(&mut buf)
            }
        });
        // Usually lets the reader block first; the assertion holds either way.
        std::thread::sleep(std::time::Duration::from_millis(50));
        shutdown_stream(&s).unwrap();
        assert_eq!(reader.join().unwrap().unwrap(), 0);
    }

    #[test]
    fn shutdown_stream_write_ends_only_the_writing_half() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("s.sock");
        let listener = listen_at(&path).unwrap();
        let c = connect_at(&path).unwrap();
        let s = accept(&listener).unwrap();
        (&s).write_all(b"x").unwrap();
        shutdown_stream_write(&s).unwrap();
        // The peer reads what was written, then the end.
        let mut got = Vec::new();
        (&c).read_to_end(&mut got).unwrap();
        assert_eq!(got, b"x");
        // The peer can still write, and this side still reads it.
        (&c).write_all(b"y").unwrap();
        let mut buf = [0u8; 1];
        (&s).read_exact(&mut buf).unwrap();
        assert_eq!(&buf, b"y");
        // This side can no longer write.
        assert!((&s).write_all(b"z").is_err());
    }

    #[test]
    fn shutdown_listener_wakes_a_blocked_accept() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("s.sock");
        let listener = std::sync::Arc::new(listen_at(&path).unwrap());
        let acceptor = std::thread::spawn({
            let l = std::sync::Arc::clone(&listener);
            move || accept(&l).map(|_| ())
        });
        // Usually lets the acceptor block first; the assertion holds either way.
        std::thread::sleep(std::time::Duration::from_millis(50));
        shutdown_listener(&listener).unwrap();
        assert!(acceptor.join().unwrap().is_err());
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
