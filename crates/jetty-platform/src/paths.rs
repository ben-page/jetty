//! Well-known directories and files.

use std::ffi::OsStr;
use std::fs;
use std::io;
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::path::{Path, PathBuf};

/// Application id used for directory and file names.
pub const APP_ID: &str = "jetty";

/// Errors from platform operations. Messages carry the offending path.
#[derive(Debug, thiserror::Error)]
pub enum PlatformError {
    /// `XDG_RUNTIME_DIR` is not set.
    #[error("XDG_RUNTIME_DIR is not set; refusing to fall back to a shared directory")]
    NoRuntimeDir,
    /// The runtime directory exists but is not private to this user.
    #[error("runtime directory {path} is not private: {reason}")]
    UnsafeRuntimeDir {
        /// The directory.
        path: PathBuf,
        /// Why it was rejected.
        reason: String,
    },
    /// Another server already listens on the socket.
    #[error("server already running ({path})")]
    AlreadyRunning {
        /// The lock or socket path that is in use.
        path: PathBuf,
    },
    /// The OS random number generator failed.
    #[error("reading random bytes: {0}")]
    Random(#[source] io::Error),
    /// An I/O operation failed.
    #[error("{context} {path}: {source}")]
    Io {
        /// What was being attempted.
        context: &'static str,
        /// The path involved.
        path: PathBuf,
        /// The underlying error.
        source: io::Error,
    },
    /// An activation token is empty, longer than 256 bytes, or has a byte outside printable, non-space ASCII.
    #[error("invalid activation token")]
    InvalidActivationToken,
    /// A Wayland request or the Wayland connection failed.
    #[error("wayland {context}: {message}")]
    Wayland {
        /// What was being attempted.
        context: &'static str,
        /// The underlying error, as text (the Wayland crates' error types stay out of this API).
        message: String,
    },
}

impl PlatformError {
    pub(crate) fn io(context: &'static str, path: &Path, source: io::Error) -> Self {
        Self::Io {
            context,
            path: path.to_path_buf(),
            source,
        }
    }
}

/// `$XDG_RUNTIME_DIR/jetty`, created with mode 0700 if missing.
///
/// There is deliberately no `/tmp` fallback: a world-writable location would
/// let other users pre-create or squat the server socket directory.
///
/// # Errors
/// Fails if `XDG_RUNTIME_DIR` is unset, or see [`runtime_dir_in`].
pub fn runtime_dir() -> Result<PathBuf, PlatformError> {
    let base = std::env::var_os("XDG_RUNTIME_DIR").ok_or(PlatformError::NoRuntimeDir)?;
    runtime_dir_in(Path::new(&base))
}

/// `base/jetty`, created with mode 0700 if missing.
///
/// An existing directory is refused when it is a symlink, is owned by another
/// user, or has any group/other permission bit set.
///
/// # Errors
/// [`PlatformError::UnsafeRuntimeDir`] on a refused directory, or an I/O error.
pub fn runtime_dir_in(base: &Path) -> Result<PathBuf, PlatformError> {
    let dir = base.join(APP_ID);
    match fs::symlink_metadata(&dir) {
        Ok(meta) => {
            let unsafe_dir = |reason: &str| PlatformError::UnsafeRuntimeDir {
                path: dir.clone(),
                reason: reason.to_owned(),
            };
            if meta.file_type().is_symlink() {
                return Err(unsafe_dir("it is a symlink"));
            }
            if !meta.is_dir() {
                return Err(unsafe_dir("it is not a directory"));
            }
            if meta.uid() != crate::own_euid() {
                return Err(unsafe_dir("it is owned by another user"));
            }
            if meta.mode() & 0o077 != 0 {
                return Err(unsafe_dir("group/other permission bits are set"));
            }
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            fs::DirBuilder::new()
                .mode(0o700)
                .create(&dir)
                .map_err(|e| PlatformError::io("create", &dir, e))?;
        }
        Err(e) => return Err(PlatformError::io("inspect", &dir, e)),
    }
    Ok(dir)
}

/// `$XDG_RUNTIME_DIR/jetty/server.sock`.
///
/// # Errors
/// See [`runtime_dir`].
pub fn socket_path() -> Result<PathBuf, PlatformError> {
    Ok(socket_path_in(&runtime_dir()?))
}

/// `runtime_dir/server.sock`.
#[must_use]
pub fn socket_path_in(runtime_dir: &Path) -> PathBuf {
    runtime_dir.join("server.sock")
}

/// `$XDG_STATE_HOME/jetty`, else `~/.local/state/jetty`.
#[must_use]
pub fn state_dir() -> PathBuf {
    state_dir_from(
        std::env::var_os("XDG_STATE_HOME").as_deref(),
        std::env::var_os("HOME").as_deref().map(Path::new),
    )
}

/// Pure form of [`state_dir`]. Empty values count as unset (XDG rule).
#[must_use]
pub fn state_dir_from(xdg_state_home: Option<&OsStr>, home: Option<&Path>) -> PathBuf {
    match non_empty(xdg_state_home) {
        Some(x) => Path::new(x).join(APP_ID),
        None => home
            .unwrap_or(Path::new("."))
            .join(".local/state")
            .join(APP_ID),
    }
}

/// `$XDG_CONFIG_HOME/jetty/config.toml`, else `~/.config/jetty/config.toml`.
#[must_use]
pub fn config_path() -> PathBuf {
    config_path_from(
        std::env::var_os("XDG_CONFIG_HOME").as_deref(),
        std::env::var_os("HOME").as_deref().map(Path::new),
    )
}

/// Pure form of [`config_path`]. Empty values count as unset (XDG rule).
#[must_use]
pub fn config_path_from(xdg_config_home: Option<&OsStr>, home: Option<&Path>) -> PathBuf {
    match non_empty(xdg_config_home) {
        Some(x) => Path::new(x).join(APP_ID).join("config.toml"),
        None => home
            .unwrap_or(Path::new("."))
            .join(".config")
            .join(APP_ID)
            .join("config.toml"),
    }
}

/// The user's home folder, `$HOME`; `None` when unset or empty.
#[must_use]
pub fn home_dir() -> Option<PathBuf> {
    home_dir_from(std::env::var_os("HOME").as_deref())
}

/// Pure form of [`home_dir`]. An empty value counts as unset.
#[must_use]
pub fn home_dir_from(home: Option<&OsStr>) -> Option<PathBuf> {
    non_empty(home).map(PathBuf::from)
}

fn non_empty(v: Option<&OsStr>) -> Option<&OsStr> {
    v.filter(|s| !s.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn runtime_dir_created_0700() {
        let base = tempfile::tempdir().unwrap();
        let dir = runtime_dir_in(base.path()).unwrap();
        assert_eq!(dir, base.path().join("jetty"));
        let mode = fs::metadata(&dir).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700);
        // Idempotent on an existing private directory.
        assert_eq!(runtime_dir_in(base.path()).unwrap(), dir);
    }

    #[test]
    fn runtime_dir_rejects_wide_permissions() {
        let base = tempfile::tempdir().unwrap();
        let dir = base.path().join("jetty");
        fs::create_dir(&dir).unwrap();
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(matches!(
            runtime_dir_in(base.path()),
            Err(PlatformError::UnsafeRuntimeDir { .. })
        ));
    }

    #[test]
    fn runtime_dir_rejects_symlink() {
        let base = tempfile::tempdir().unwrap();
        let target = base.path().join("elsewhere");
        fs::create_dir(&target).unwrap();
        fs::set_permissions(&target, fs::Permissions::from_mode(0o700)).unwrap();
        std::os::unix::fs::symlink(&target, base.path().join("jetty")).unwrap();
        assert!(matches!(
            runtime_dir_in(base.path()),
            Err(PlatformError::UnsafeRuntimeDir { .. })
        ));
    }

    #[test]
    fn xdg_fallbacks() {
        let home = Path::new("/home/u");
        assert_eq!(
            state_dir_from(None, Some(home)),
            Path::new("/home/u/.local/state/jetty")
        );
        assert_eq!(
            state_dir_from(Some(OsStr::new("/s")), Some(home)),
            Path::new("/s/jetty")
        );
        assert_eq!(
            state_dir_from(Some(OsStr::new("")), Some(home)),
            Path::new("/home/u/.local/state/jetty")
        );
        assert_eq!(
            config_path_from(None, Some(home)),
            Path::new("/home/u/.config/jetty/config.toml")
        );
        assert_eq!(
            config_path_from(Some(OsStr::new("/c")), None),
            Path::new("/c/jetty/config.toml")
        );
    }

    #[test]
    fn home_dir_from_home() {
        assert_eq!(
            home_dir_from(Some(OsStr::new("/home/u"))),
            Some(PathBuf::from("/home/u"))
        );
        assert_eq!(home_dir_from(Some(OsStr::new(""))), None);
        assert_eq!(home_dir_from(None), None);
    }
}
