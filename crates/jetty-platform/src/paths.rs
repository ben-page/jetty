//! Well-known directories and files.

use crate::user::passwd_home;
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
    /// Another process holds the state folder's lock: another server uses the folder.
    #[error("another server uses the state folder ({path})")]
    StateInUse {
        /// The lock file that is held.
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
/// `base` itself must be an absolute path to an existing directory owned by this user; there is no
/// fallback to a relative path. An existing `base/jetty` is refused when it is a symlink, is owned
/// by another user, or has any group/other permission bit set.
///
/// # Errors
/// [`PlatformError::UnsafeRuntimeDir`] on a refused `base` or directory, or an I/O error.
pub fn runtime_dir_in(base: &Path) -> Result<PathBuf, PlatformError> {
    check_runtime_base(base)?;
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

/// Refuses a runtime base that is relative (or empty), missing, not a directory, owned by another
/// user, or has any group or other permission bit (XDG requires 0700). A symlinked base is
/// followed: the folder it names is the one checked.
fn check_runtime_base(base: &Path) -> Result<(), PlatformError> {
    let unsafe_base = |reason: &str| PlatformError::UnsafeRuntimeDir {
        path: base.to_path_buf(),
        reason: reason.to_owned(),
    };
    if !base.is_absolute() {
        return Err(unsafe_base("it is not an absolute path"));
    }
    let meta = match fs::metadata(base) {
        Ok(meta) => meta,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            return Err(unsafe_base("it does not exist"));
        }
        Err(e) => return Err(PlatformError::io("inspect", base, e)),
    };
    if !meta.is_dir() {
        return Err(unsafe_base("it is not a directory"));
    }
    if meta.uid() != crate::own_euid() {
        return Err(unsafe_base("it is owned by another user"));
    }
    if meta.mode() & 0o077 != 0 {
        return Err(unsafe_base("group/other permission bits are set"));
    }
    Ok(())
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
///
/// A relative `XDG_STATE_HOME` counts as unset. With no home at all the path is rooted at `/`.
#[must_use]
pub fn state_dir() -> PathBuf {
    state_dir_from(
        std::env::var_os("XDG_STATE_HOME").as_deref(),
        std::env::var_os("HOME").as_deref(),
        passwd_home,
    )
}

/// Pure form of [`state_dir`]. Empty and relative values count as unset (XDG rule); `passwd_home`
/// looks up the user database's home, and runs only when `home` is unusable.
#[must_use]
pub fn state_dir_from(
    xdg_state_home: Option<&OsStr>,
    home: Option<&OsStr>,
    passwd_home: impl FnOnce() -> Option<PathBuf>,
) -> PathBuf {
    match absolute(xdg_state_home) {
        Some(x) => Path::new(x).join(APP_ID),
        None => home_dir_from(home, passwd_home)
            .unwrap_or_else(|| PathBuf::from("/"))
            .join(".local/state")
            .join(APP_ID),
    }
}

/// `$XDG_CONFIG_HOME/jetty/config.toml`, else `~/.config/jetty/config.toml`.
///
/// A relative `XDG_CONFIG_HOME` counts as unset. With no home at all the path is rooted at `/`.
#[must_use]
pub fn config_path() -> PathBuf {
    config_path_from(
        std::env::var_os("XDG_CONFIG_HOME").as_deref(),
        std::env::var_os("HOME").as_deref(),
        passwd_home,
    )
}

/// Pure form of [`config_path`]. Empty and relative values count as unset (XDG rule); `passwd_home`
/// looks up the user database's home, and runs only when `home` is unusable.
#[must_use]
pub fn config_path_from(
    xdg_config_home: Option<&OsStr>,
    home: Option<&OsStr>,
    passwd_home: impl FnOnce() -> Option<PathBuf>,
) -> PathBuf {
    match absolute(xdg_config_home) {
        Some(x) => Path::new(x).join(APP_ID).join("config.toml"),
        None => home_dir_from(home, passwd_home)
            .unwrap_or_else(|| PathBuf::from("/"))
            .join(".config")
            .join(APP_ID)
            .join("config.toml"),
    }
}

/// The user's home folder: `$HOME` when set, not empty and absolute, else the user database's home;
/// `None` when neither is usable.
#[must_use]
pub fn home_dir() -> Option<PathBuf> {
    home_dir_from(std::env::var_os("HOME").as_deref(), passwd_home)
}

/// Pure form of [`home_dir`]. An empty or relative `home` counts as unset; `passwd_home` is used
/// only when absolute.
#[must_use]
pub fn home_dir_from(
    home: Option<&OsStr>,
    passwd_home: impl FnOnce() -> Option<PathBuf>,
) -> Option<PathBuf> {
    absolute(home)
        .map(PathBuf::from)
        .or_else(|| passwd_home().filter(|p| p.is_absolute()))
}

/// The value when it is non-empty and an absolute path.
fn absolute(v: Option<&OsStr>) -> Option<&OsStr> {
    v.filter(|s| Path::new(s).is_absolute())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    /// A fresh runtime base with the mode XDG requires (`tempdir` creates 0755).
    fn private_base() -> tempfile::TempDir {
        tempfile::Builder::new()
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir()
            .unwrap()
    }

    #[test]
    fn runtime_dir_created_0700() {
        let base = private_base();
        let dir = runtime_dir_in(base.path()).unwrap();
        assert_eq!(dir, base.path().join("jetty"));
        let mode = fs::metadata(&dir).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700);
        // Idempotent on an existing private directory.
        assert_eq!(runtime_dir_in(base.path()).unwrap(), dir);
    }

    #[test]
    fn runtime_dir_rejects_wide_permissions() {
        let base = private_base();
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
        let base = private_base();
        let target = base.path().join("elsewhere");
        fs::create_dir(&target).unwrap();
        fs::set_permissions(&target, fs::Permissions::from_mode(0o700)).unwrap();
        std::os::unix::fs::symlink(&target, base.path().join("jetty")).unwrap();
        assert!(matches!(
            runtime_dir_in(base.path()),
            Err(PlatformError::UnsafeRuntimeDir { .. })
        ));
    }

    /// `runtime_dir_in(base)` fails with `UnsafeRuntimeDir` naming `base`.
    fn refused_as_base(base: &Path) -> bool {
        matches!(
            runtime_dir_in(base),
            Err(PlatformError::UnsafeRuntimeDir { ref path, .. }) if path == base
        )
    }

    #[test]
    fn a_relative_or_empty_runtime_base_is_refused() {
        for base in [Path::new("rel/run"), Path::new("")] {
            assert!(
                refused_as_base(base),
                "{base:?} is refused as the runtime base"
            );
        }
        // Nothing was created relative to the current folder.
        assert!(!Path::new("rel").exists());
        assert!(!Path::new(APP_ID).exists());
    }

    #[test]
    fn a_runtime_base_that_is_a_file_is_refused() {
        let holder = tempfile::tempdir().unwrap();
        let file = holder.path().join("file");
        fs::write(&file, b"").unwrap();
        assert!(refused_as_base(&file));
    }

    #[test]
    fn a_missing_runtime_base_is_refused() {
        let holder = tempfile::tempdir().unwrap();
        let missing = holder.path().join("missing");
        assert!(refused_as_base(&missing));
        assert!(!missing.exists(), "a missing base is not created");
    }

    #[test]
    fn a_runtime_base_with_group_or_other_bits_is_refused() {
        for mode in [0o755, 0o750, 0o705] {
            let base = private_base();
            fs::set_permissions(base.path(), fs::Permissions::from_mode(mode)).unwrap();
            assert!(refused_as_base(base.path()), "{mode:o} is refused");
            assert!(!base.path().join(APP_ID).exists(), "nothing is created");
        }
        let base = private_base();
        assert!(runtime_dir_in(base.path()).is_ok(), "0700 is accepted");
    }

    #[test]
    fn a_runtime_base_owned_by_another_user_is_refused() {
        // `/` is owned by root; as root there is no other user's folder to test with.
        if crate::own_euid() == 0 {
            eprintln!("skipped: running as root, so `/` is this user's own folder");
            return;
        }
        assert!(refused_as_base(Path::new("/")));
    }

    /// A passwd source with no entry.
    fn no_passwd() -> Option<PathBuf> {
        None
    }

    /// A passwd source returning `path`.
    fn passwd(path: &'static str) -> impl FnOnce() -> Option<PathBuf> {
        move || Some(PathBuf::from(path))
    }

    #[test]
    fn xdg_fallbacks() {
        let home = Some(OsStr::new("/home/u"));
        assert_eq!(
            state_dir_from(None, home, no_passwd),
            Path::new("/home/u/.local/state/jetty")
        );
        assert_eq!(
            state_dir_from(Some(OsStr::new("/s")), home, no_passwd),
            Path::new("/s/jetty")
        );
        assert_eq!(
            state_dir_from(Some(OsStr::new("")), home, no_passwd),
            Path::new("/home/u/.local/state/jetty")
        );
        assert_eq!(
            config_path_from(None, home, no_passwd),
            Path::new("/home/u/.config/jetty/config.toml")
        );
        assert_eq!(
            config_path_from(Some(OsStr::new("/c")), None, no_passwd),
            Path::new("/c/jetty/config.toml")
        );
    }

    #[test]
    fn home_dir_from_home() {
        assert_eq!(
            home_dir_from(Some(OsStr::new("/home/u")), no_passwd),
            Some(PathBuf::from("/home/u"))
        );
        assert_eq!(home_dir_from(Some(OsStr::new("")), no_passwd), None);
        assert_eq!(home_dir_from(None, no_passwd), None);
    }

    #[test]
    fn an_unset_home_uses_the_passwd_home() {
        for home in [
            None,
            Some(OsStr::new("")),
            Some(OsStr::new(".")),
            Some(OsStr::new("rel/h")),
        ] {
            assert_eq!(
                home_dir_from(home, passwd("/home/pw")),
                Some(PathBuf::from("/home/pw"))
            );
            assert_eq!(
                state_dir_from(None, home, passwd("/home/pw")),
                Path::new("/home/pw/.local/state/jetty")
            );
            assert_eq!(
                config_path_from(None, home, passwd("/home/pw")),
                Path::new("/home/pw/.config/jetty/config.toml")
            );
        }
        // A usable HOME wins over the passwd home.
        assert_eq!(
            home_dir_from(Some(OsStr::new("/home/u")), passwd("/home/pw")),
            Some(PathBuf::from("/home/u"))
        );
    }

    #[test]
    fn the_passwd_home_is_looked_up_only_when_home_is_unusable() {
        use std::cell::Cell;
        let calls = Cell::new(0);
        let source = || {
            calls.set(calls.get() + 1);
            Some(PathBuf::from("/home/pw"))
        };
        let valid = Some(OsStr::new("/home/u"));
        let _ = home_dir_from(valid, source);
        let _ = state_dir_from(None, valid, source);
        let _ = config_path_from(None, valid, source);
        assert_eq!(
            calls.get(),
            0,
            "a valid HOME must not reach the user database"
        );
        for bad in [None, Some(OsStr::new("")), Some(OsStr::new("rel"))] {
            calls.set(0);
            let _ = home_dir_from(bad, source);
            assert_eq!(
                calls.get(),
                1,
                "an unusable HOME {bad:?} must look it up once"
            );
        }
        // An absolute XDG value needs no home at all.
        calls.set(0);
        let _ = state_dir_from(Some(OsStr::new("/s")), None, source);
        assert_eq!(calls.get(), 0);
    }

    #[test]
    fn relative_xdg_values_are_ignored() {
        let home = Some(OsStr::new("/home/u"));
        assert_eq!(
            config_path_from(Some(OsStr::new("cfg")), home, no_passwd),
            Path::new("/home/u/.config/jetty/config.toml")
        );
        assert_eq!(
            state_dir_from(Some(OsStr::new("./st")), home, no_passwd),
            Path::new("/home/u/.local/state/jetty")
        );
    }

    #[test]
    fn no_home_anywhere_gives_absolute_paths() {
        // A relative or empty passwd home is refused too.
        for pw in ["", "rel"] {
            for home in [None, Some(OsStr::new("")), Some(OsStr::new("."))] {
                assert_eq!(home_dir_from(home, passwd(pw)), None);
                assert_eq!(
                    state_dir_from(None, home, passwd(pw)),
                    Path::new("/.local/state/jetty")
                );
                assert_eq!(
                    config_path_from(Some(OsStr::new("cfg")), home, passwd(pw)),
                    Path::new("/.config/jetty/config.toml")
                );
            }
        }
        assert_eq!(
            state_dir_from(None, None, no_passwd),
            Path::new("/.local/state/jetty")
        );
    }
}
