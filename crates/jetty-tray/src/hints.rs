//! Which desktop-services hints the user has been given, so each is given once ever (fork F3).
//!
//! The file (`$XDG_STATE_HOME/jetty/tray-hints`) holds one word per line: `tray` (no tray host was found and the
//! user was told), `notifications` (likewise for the notification service). Other lines are ignored.

use std::path::{Path, PathBuf};

use crate::TrayError;
use crate::ports::HintStore;

/// The word for the tray-host hint.
const TRAY: &str = "tray";
/// The word for the notification-service hint.
const NOTIFICATIONS: &str = "notifications";
/// The longest hints file read; anything longer is not ours.
const MAX_FILE: u64 = 4096;

/// The hints given so far.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Hints {
    /// The user was told no tray host was found.
    pub told_tray: bool,
    /// The user was told no notification service was found.
    pub told_notifications: bool,
}

/// The hints kept in a file: the [`HintStore`] the binary supplies.
#[derive(Debug, Clone)]
pub struct FileHints {
    path: PathBuf,
}

impl FileHints {
    /// A store that records the hints at `path`.
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }
}

impl HintStore for FileHints {
    /// Records the hints at the file's path, creating its directory: written to a temporary file beside it,
    /// then renamed over it, so a crash never leaves half a file.
    ///
    /// # Errors
    /// [`TrayError::Io`] when the directory, the temporary file or the rename fails.
    fn save(&self, hints: Hints) -> Result<(), TrayError> {
        let path = self.path.as_path();
        let mut text = String::new();
        if hints.told_tray {
            text.push_str(TRAY);
            text.push('\n');
        }
        if hints.told_notifications {
            text.push_str(NOTIFICATIONS);
            text.push('\n');
        }
        if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
            jetty_platform::create_private_dir_all(dir)?;
        }
        let mut tmp = path.as_os_str().to_owned();
        tmp.push(format!(".tmp{}", std::process::id()));
        let tmp = Path::new(&tmp);
        std::fs::write(tmp, text)?;
        std::fs::rename(tmp, path).inspect_err(|_| {
            let _ = std::fs::remove_file(tmp);
        })?;
        Ok(())
    }
}

impl Hints {
    /// The hints recorded at `path`; nothing told when the file is missing, unreadable or too long.
    pub fn load(path: &Path) -> Self {
        let text = match std::fs::metadata(path) {
            Ok(m) if m.len() <= MAX_FILE => std::fs::read_to_string(path).unwrap_or_default(),
            Ok(_) => {
                tracing::warn!(path = %path.display(), "the tray hints file is too long; ignoring it");
                String::new()
            }
            Err(_) => String::new(),
        };
        let mut hints = Self::default();
        for line in text.lines().map(str::trim) {
            match line {
                TRAY => hints.told_tray = true,
                NOTIFICATIONS => hints.told_notifications = true,
                _ => {}
            }
        }
        hints
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn missing_file_is_nothing_told() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            Hints::load(&dir.path().join("tray-hints")),
            Hints::default()
        );
    }

    #[test]
    fn round_trip() {
        let dir = tempfile::tempdir().unwrap();
        // The state directory may not exist yet.
        let path = dir.path().join("jetty").join("tray-hints");
        for (tray, notifications) in [(true, false), (false, true), (true, true), (false, false)] {
            let hints = Hints {
                told_tray: tray,
                told_notifications: notifications,
            };
            FileHints::new(&path).save(hints).unwrap();
            assert_eq!(Hints::load(&path), hints);
        }
        let mut entries: Vec<_> = std::fs::read_dir(path.parent().unwrap())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        entries.sort();
        assert_eq!(entries, ["tray-hints"], "no temporary file is left behind");
        FileHints::new(&path)
            .save(Hints {
                told_tray: true,
                told_notifications: true,
            })
            .unwrap();
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "tray\nnotifications\n"
        );
    }

    #[test]
    fn unknown_lines_are_ignored() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tray-hints");
        std::fs::write(&path, "future-thing\n  notifications  \n\ntrayx\n").unwrap();
        assert_eq!(
            Hints::load(&path),
            Hints {
                told_tray: false,
                told_notifications: true,
            }
        );
        std::fs::write(&path, "tray\n".repeat(2000)).unwrap();
        assert_eq!(
            Hints::load(&path),
            Hints::default(),
            "a file this long is not ours"
        );
    }
}
