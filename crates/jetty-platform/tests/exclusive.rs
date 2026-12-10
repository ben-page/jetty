//! Socket and lock tests that must not share a process with a test that
//! forks: a child holds a copy of every open fd until it execs, so a listener
//! or lock fd could outlive its owner's drop and fake a live server (#40).
//! Keep every test that spawns a process out of this binary.

use jetty_platform::{PlatformError, connect_at, listen_at, lock_server, lock_state};
use rustix::net::{AddressFamily, SocketAddrUnix, SocketType, bind, socket};

#[test]
fn stale_socket_is_replaced() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("s.sock");
    // A crashed server leaves its socket file behind. Bind without `listen`:
    // the file exists, and a connect is refused even if a forked child still
    // holds a copy of this fd.
    let stale = socket(AddressFamily::UNIX, SocketType::STREAM, None)?;
    bind(&stale, &SocketAddrUnix::new(&path)?)?;
    assert!(path.exists());
    let _again = listen_at(&path)?;
    assert!(connect_at(&path).is_ok());
    Ok(())
}

#[test]
fn server_lock_is_exclusive() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let first = lock_server(dir.path())?;
    assert!(matches!(
        lock_server(dir.path()),
        Err(PlatformError::AlreadyRunning { .. })
    ));
    drop(first);
    assert!(lock_server(dir.path()).is_ok());
    Ok(())
}

#[test]
fn state_lock_is_exclusive_and_creates_its_folder() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let state = dir.path().join("state").join("jetty");
    let first = lock_state(&state)?;
    assert!(state.join("state.lock").exists());
    assert!(matches!(
        lock_state(&state),
        Err(PlatformError::StateInUse { path }) if path == state.join("state.lock")
    ));
    drop(first);
    assert!(lock_state(&state).is_ok());
    Ok(())
}
