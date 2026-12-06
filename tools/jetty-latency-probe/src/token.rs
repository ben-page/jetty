//! Storage for the screencast portal's restore token.
//!
//! The portal hands out a restore token when the user allows a screencast to
//! be restored; passing it back on the next run skips the share dialog. It is
//! kept at `$XDG_STATE_HOME/latency-probe/restore-token` (falling back to
//! `~/.local/state/...`), in a `0700` directory with a `0600` file, because it
//! lets this program capture the screen without asking again.
//!
//! The `*_from` / `*_at` functions are pure in their inputs and are what the
//! tests target; [`token_path`], [`load_token`] and [`save_token`] read the
//! environment and delegate to them.

use std::ffi::OsString;
use std::fs::{self, DirBuilder, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

/// Directory under the state home that holds this program's state.
const APP_DIR: &str = "latency-probe";
/// File name of the token.
const TOKEN_FILE: &str = "restore-token";

/// The token path for the given `XDG_STATE_HOME` and `HOME` values.
///
/// Per the XDG base directory spec, an empty or relative `XDG_STATE_HOME` is
/// ignored and `$HOME/.local/state` is used instead. Returns `None` if
/// neither yields an absolute directory.
#[must_use]
pub fn token_path_from(xdg_state_home: Option<OsString>, home: Option<PathBuf>) -> Option<PathBuf> {
    let state_home = xdg_state_home
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| {
            home.filter(|h| h.is_absolute())
                .map(|h| h.join(".local").join("state"))
        })?;
    Some(state_home.join(APP_DIR).join(TOKEN_FILE))
}

/// The token path for the current environment (see [`token_path_from`]).
#[must_use]
pub fn token_path() -> Option<PathBuf> {
    token_path_from(
        std::env::var_os("XDG_STATE_HOME"),
        std::env::var_os("HOME").map(PathBuf::from),
    )
}

/// Reads the token at `path`; `None` if the file is missing, unreadable or
/// blank. A bad token only costs a share dialog, so errors are not reported.
#[must_use]
pub fn load_token_from(path: &Path) -> Option<String> {
    let text = fs::read_to_string(path).ok()?;
    let token = text.trim();
    (!token.is_empty()).then(|| token.to_owned())
}

/// Reads the saved token for the current environment, if any.
#[must_use]
pub fn load_token() -> Option<String> {
    load_token_from(&token_path()?)
}

/// Writes `token` to `path`, replacing any previous token.
///
/// Creates missing parent directories with mode `0700` and writes the file
/// with mode `0600`, via a temporary file renamed into place so a crash never
/// leaves a truncated token behind.
///
/// # Errors
/// Any I/O error creating the directory or writing the file.
pub fn save_token_at(path: &Path, token: &str) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    }
    let mut tmp_name = path.as_os_str().to_owned();
    tmp_name.push(".tmp");
    let tmp = PathBuf::from(tmp_name);
    let mut file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&tmp)?;
    // `mode` applies only on creation; a stale temp file may be wider.
    file.set_permissions(fs::Permissions::from_mode(0o600))?;
    file.write_all(token.as_bytes())?;
    file.sync_all()?;
    fs::rename(&tmp, path)
}

/// Saves `token` at [`token_path`].
///
/// # Errors
/// [`io::ErrorKind::NotFound`] if neither `XDG_STATE_HOME` nor `HOME` gives a
/// usable directory; otherwise as [`save_token_at`].
pub fn save_token(token: &str) -> io::Result<()> {
    let path = token_path().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::NotFound,
            "no state directory: neither XDG_STATE_HOME nor HOME is an absolute path",
        )
    })?;
    save_token_at(&path, token)
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    #[test]
    fn token_path_uses_xdg_state_home() {
        assert_eq!(
            token_path_from(Some("/tmp/x".into()), Some("/home/u".into())),
            Some(PathBuf::from("/tmp/x/latency-probe/restore-token"))
        );
    }

    #[test]
    fn token_path_falls_back_to_local_state() {
        assert_eq!(
            token_path_from(None, Some("/home/u".into())),
            Some(PathBuf::from(
                "/home/u/.local/state/latency-probe/restore-token"
            ))
        );
    }

    #[test]
    fn empty_or_relative_xdg_state_home_is_ignored() {
        let expected = Some(PathBuf::from(
            "/home/u/.local/state/latency-probe/restore-token",
        ));
        assert_eq!(
            token_path_from(Some("".into()), Some("/home/u".into())),
            expected
        );
        assert_eq!(
            token_path_from(Some("rel/state".into()), Some("/home/u".into())),
            expected
        );
    }

    #[test]
    fn no_usable_home_gives_no_path() {
        assert_eq!(token_path_from(None, None), None);
        assert_eq!(token_path_from(None, Some("".into())), None);
        assert_eq!(token_path_from(Some("".into()), Some("rel".into())), None);
    }

    #[test]
    fn save_then_load_token_roundtrip() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("state/latency-probe/restore-token");

        save_token_at(&path, "abc-123").unwrap();

        assert_eq!(load_token_from(&path).as_deref(), Some("abc-123"));
        let file_mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(file_mode & 0o777, 0o600);
        let dir_mode = std::fs::metadata(path.parent().unwrap())
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(dir_mode & 0o777, 0o700);
    }

    #[test]
    fn save_replaces_existing_token() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("restore-token");
        save_token_at(&path, "old").unwrap();
        save_token_at(&path, "new").unwrap();
        assert_eq!(load_token_from(&path).as_deref(), Some("new"));
    }

    #[test]
    fn missing_or_blank_token_loads_as_none() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("restore-token");
        assert_eq!(load_token_from(&path), None);
        std::fs::write(&path, "  \n").unwrap();
        assert_eq!(load_token_from(&path), None);
    }
}
