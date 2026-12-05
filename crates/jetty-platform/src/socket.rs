//! The per-user server socket and peer checks.

use crate::paths::PlatformError;
use interprocess::local_socket::{
    GenericFilePath, Listener, ListenerOptions, Stream, ToFsName, prelude::*,
};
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
/// If the path is already bound, a connect is tried: success means a server is
/// running ([`PlatformError::AlreadyRunning`]); failure means the file is
/// stale, so it is removed and the bind is retried once.
///
/// # Errors
/// [`PlatformError::AlreadyRunning`] or an I/O error.
pub fn listen_at(path: &Path) -> Result<Listener, PlatformError> {
    match bind(path) {
        Ok(l) => Ok(l),
        Err(e) if e.kind() == io::ErrorKind::AddrInUse => {
            if connect_at(path).is_ok() {
                return Err(PlatformError::AlreadyRunning(path.to_path_buf()));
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
    let name = path
        .to_fs_name::<GenericFilePath>()
        .map_err(|e| PlatformError::io("connect", path, e))?;
    Stream::connect(name).map_err(|e| PlatformError::io("connect", path, e))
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
            Err(PlatformError::AlreadyRunning(_))
        ));
    }
}
