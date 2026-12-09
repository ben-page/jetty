//! Writing one setting back to the config file.

use std::ffi::OsString;
use std::fs;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use toml_edit::{DocumentMut, Item, Table, Value};

use crate::settings::{ConfigError, TabPosition, TabStyle, line_col, parse};

/// One setting the client saves.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub enum SettingChange {
    /// `tabs.style`.
    TabStyle(TabStyle),
    /// `tabs.position`.
    TabPosition(TabPosition),
    /// `font.size_px`.
    FontSize(f32),
    /// `tray.enabled`.
    TrayEnabled(bool),
    /// `activity_panel.width_px`.
    ActivityPanelWidth(f32),
}

/// Sets one value in the config file, keeping everything else byte for byte.
///
/// A missing file is an empty document. The file is replaced atomically (a
/// temp file in the target's directory, then `rename`); a symlinked config
/// file stays a link and its target changes, but a hard-linked file is replaced
/// by a new inode (the hard link stops being shared). The result is checked
/// with the normal loader before anything is written.
///
/// # Errors
/// [`ConfigError::Parse`] if the file does not parse (it is left untouched),
/// [`ConfigError::Invalid`] if the result would not load,
/// [`ConfigError::Io`] if reading or writing fails.
pub fn write_setting(path: &Path, change: &SettingChange) -> Result<(), ConfigError> {
    let io_err = |source| ConfigError::Io {
        path: path.to_owned(),
        source,
    };
    let text = match fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(io_err(e)),
    };
    parse(path, &text)?;
    let mut doc: DocumentMut = text.parse().map_err(|e: toml_edit::TomlError| {
        let (line, col) = e.span().map_or((1, 1), |s| line_col(&text, s.start));
        ConfigError::Parse {
            path: path.to_owned(),
            line,
            col,
            message: e.message().to_owned(),
        }
    })?;
    apply(&mut doc, change).map_err(|message| ConfigError::Invalid {
        path: path.to_owned(),
        message,
    })?;
    let out = doc.to_string();
    parse(path, &out)?;
    replace_file(path, out.as_bytes()).map_err(io_err)
}

/// Sets `table.key` to the change's value, keeping the old value's decor (its
/// spacing and trailing comment) and the table's form (header, inline,
/// dotted). A missing table becomes a `[table]` header.
fn apply(doc: &mut DocumentMut, change: &SettingChange) -> Result<(), String> {
    let (table, key, mut new) = match change {
        SettingChange::TabStyle(style) => ("tabs", "style", Value::from(style.as_str())),
        SettingChange::TabPosition(pos) => ("tabs", "position", Value::from(pos.as_str())),
        SettingChange::TrayEnabled(on) => ("tray", "enabled", Value::from(*on)),
        // Through the shortest decimal form, so 14.5f32 is written 14.5.
        SettingChange::FontSize(px) => (
            "font",
            "size_px",
            Value::from(px.to_string().parse::<f64>().map_err(|e| e.to_string())?),
        ),
        SettingChange::ActivityPanelWidth(px) => (
            "activity_panel",
            "width_px",
            Value::from(px.to_string().parse::<f64>().map_err(|e| e.to_string())?),
        ),
    };
    if doc.get(table).is_none() {
        doc.insert(table, Item::Table(Table::new()));
    }
    let tl = doc
        .get_mut(table)
        .and_then(Item::as_table_like_mut)
        .ok_or_else(|| format!("{table} is not a table"))?;
    match tl.get_mut(key) {
        Some(item) => {
            if let Some(old) = item.as_value() {
                *new.decor_mut() = old.decor().clone();
            }
            *item = Item::Value(new);
        }
        None => {
            tl.insert(key, Item::Value(new));
        }
    }
    Ok(())
}

/// Writes `bytes` to `path` (or the file a symlink there points to) through a
/// temp file in the same directory and a `rename`, keeping the permission bits.
fn replace_file(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let target = if fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink()) {
        fs::canonicalize(path)?
    } else {
        path.to_owned()
    };
    let dir = match target.parent() {
        Some(p) if !p.as_os_str().is_empty() => p.to_owned(),
        _ => PathBuf::from("."),
    };
    fs::create_dir_all(&dir)?;
    let name = target
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "path has no file name"))?;
    // A name the watcher's file-name filter cannot mistake for the config file.
    let mut tmp_name = OsString::from(".");
    tmp_name.push(name);
    tmp_name.push(format!(
        ".jetty-write-{}-{}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    let tmp = dir.join(tmp_name);
    let result = write_temp(&tmp, bytes, fs::metadata(&target).ok())
        .and_then(|()| fs::rename(&tmp, &target));
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn write_temp(tmp: &Path, bytes: &[u8], existing: Option<fs::Metadata>) -> io::Result<()> {
    let mut opts = fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
    let mut f = opts.open(tmp)?;
    if let Some(m) = existing {
        f.set_permissions(m.permissions())?;
    }
    f.write_all(bytes)?;
    f.sync_all()
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;

    use super::*;
    use crate::settings::{PanelSide, load};

    fn file(dir: &tempfile::TempDir, text: &str) -> PathBuf {
        let p = dir.path().join("config.toml");
        fs::write(&p, text).unwrap();
        p
    }

    fn scroll() -> SettingChange {
        SettingChange::TabStyle(TabStyle::Scroll)
    }

    #[test]
    fn write_preserves_comments_and_layout() {
        let dir = tempfile::tempdir().unwrap();
        let orig = "# my config\n\n[font]\nfamily = \"Fira Code\"  # the good one\n\n[colors]\nscheme = \"gruvbox-dark\"\n";
        let p = file(&dir, orig);
        write_setting(&p, &SettingChange::FontSize(16.0)).unwrap();
        let want = "# my config\n\n[font]\nfamily = \"Fira Code\"  # the good one\nsize_px = 16.0\n\n[colors]\nscheme = \"gruvbox-dark\"\n";
        assert_eq!(fs::read_to_string(&p).unwrap(), want);
    }

    #[test]
    fn write_keeps_the_trailing_comment_of_a_replaced_value() {
        let dir = tempfile::tempdir().unwrap();
        let p = file(&dir, "[font]\nsize_px = 14.0  # mine\n");
        write_setting(&p, &SettingChange::FontSize(16.0)).unwrap();
        assert_eq!(
            fs::read_to_string(&p).unwrap(),
            "[font]\nsize_px = 16.0  # mine\n"
        );
    }

    #[test]
    fn write_creates_a_missing_table_as_a_header() {
        let dir = tempfile::tempdir().unwrap();
        let p = file(&dir, "scrollback_lines = 500\n");
        write_setting(&p, &SettingChange::FontSize(16.0)).unwrap();
        assert_eq!(
            fs::read_to_string(&p).unwrap(),
            "scrollback_lines = 500\n\n[font]\nsize_px = 16.0\n"
        );
    }

    #[test]
    fn write_creates_missing_file_and_table() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("sub").join("config.toml");
        write_setting(&p, &scroll()).unwrap();
        assert_eq!(
            fs::read_to_string(&p).unwrap(),
            "[tabs]\nstyle = \"scroll\"\n"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(&p).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
    }

    #[test]
    fn write_keeps_permission_bits_of_an_existing_file() {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let dir = tempfile::tempdir().unwrap();
            let p = file(&dir, "");
            fs::set_permissions(&p, fs::Permissions::from_mode(0o644)).unwrap();
            write_setting(&p, &scroll()).unwrap();
            assert_eq!(
                fs::metadata(&p).unwrap().permissions().mode() & 0o777,
                0o644
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn write_follows_symlink_and_keeps_it() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("real");
        fs::create_dir(&real).unwrap();
        let target = real.join("jetty.toml");
        fs::write(&target, "[tabs]\nstyle = \"wrap\"\n").unwrap();
        let link = dir.path().join("config.toml");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        write_setting(&link, &scroll()).unwrap();
        assert!(
            fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(
            fs::read_to_string(&target).unwrap(),
            "[tabs]\nstyle = \"scroll\"\n"
        );
        let names: Vec<_> = fs::read_dir(&real).unwrap().collect();
        assert_eq!(names.len(), 1, "no temp file left behind");
    }

    #[test]
    fn write_refuses_a_file_that_does_not_parse() {
        let dir = tempfile::tempdir().unwrap();
        let p = file(&dir, "[font\nsize_px = \n");
        let err = write_setting(&p, &scroll()).unwrap_err();
        assert!(matches!(err, ConfigError::Parse { .. }), "{err:?}");
        assert_eq!(fs::read_to_string(&p).unwrap(), "[font\nsize_px = \n");
    }

    #[test]
    fn write_refuses_a_result_the_loader_rejects() {
        let dir = tempfile::tempdir().unwrap();
        let p = file(&dir, "");
        let err = write_setting(&p, &SettingChange::FontSize(500.0)).unwrap_err();
        assert!(matches!(err, ConfigError::Invalid { .. }), "{err:?}");
        assert_eq!(fs::read_to_string(&p).unwrap(), "");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn write_updates_inline_and_dotted_forms() {
        let dir = tempfile::tempdir().unwrap();
        let p = file(&dir, "tabs = { style = \"wrap\" }\n");
        write_setting(&p, &scroll()).unwrap();
        assert_eq!(
            fs::read_to_string(&p).unwrap(),
            "tabs = { style = \"scroll\" }\n"
        );
        let p = file(&dir, "tabs.style = \"wrap\"\n");
        write_setting(&p, &scroll()).unwrap();
        assert_eq!(fs::read_to_string(&p).unwrap(), "tabs.style = \"scroll\"\n");
    }

    #[test]
    fn write_setting_sets_activity_panel_width() {
        let dir = tempfile::tempdir().unwrap();
        let p = file(&dir, "[activity_panel]\nside = \"left\"\n");
        write_setting(&p, &SettingChange::ActivityPanelWidth(420.5)).unwrap();
        let s = load(&p).unwrap();
        assert!((s.activity_panel.width_px - 420.5).abs() < f32::EPSILON);
        assert_eq!(s.activity_panel.side, PanelSide::Left);
    }

    #[test]
    fn activity_panel_width_out_of_range_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let text = "[activity_panel]\nside = \"left\"\n";
        let p = file(&dir, text);
        let err = write_setting(&p, &SettingChange::ActivityPanelWidth(100.0)).unwrap_err();
        assert!(matches!(err, ConfigError::Invalid { .. }), "{err:?}");
        assert_eq!(fs::read_to_string(&p).unwrap(), text);
    }

    #[test]
    fn write_setting_sets_tab_position() {
        let dir = tempfile::tempdir().unwrap();
        let p = file(&dir, "[tabs]\nstyle = \"scroll\"\n");
        write_setting(&p, &SettingChange::TabPosition(TabPosition::Bottom)).unwrap();
        let s = load(&p).unwrap();
        assert_eq!(s.tabs.position, TabPosition::Bottom);
        assert_eq!(s.tabs.style, TabStyle::Scroll);
    }

    #[test]
    fn written_file_loads_back() {
        let dir = tempfile::tempdir().unwrap();
        let p = file(&dir, "");
        write_setting(&p, &scroll()).unwrap();
        write_setting(&p, &SettingChange::FontSize(18.5)).unwrap();
        let s = load(&p).unwrap();
        assert_eq!(s.tabs.style, TabStyle::Scroll);
        assert!((s.font.size_px - 18.5).abs() < f32::EPSILON);
    }

    #[test]
    fn write_tray_enabled_keeps_the_rest_of_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let p = file(
            &dir,
            "# mine\n[tray]\nenabled = true  # on\n\n[font]\nsize_px = 15.0\n",
        );
        write_setting(&p, &SettingChange::TrayEnabled(false)).unwrap();
        assert_eq!(
            fs::read_to_string(&p).unwrap(),
            "# mine\n[tray]\nenabled = false  # on\n\n[font]\nsize_px = 15.0\n"
        );
        let p = file(&dir, "# c\nscrollback_lines = 500\n");
        write_setting(&p, &SettingChange::TrayEnabled(false)).unwrap();
        assert_eq!(
            fs::read_to_string(&p).unwrap(),
            "# c\nscrollback_lines = 500\n\n[tray]\nenabled = false\n"
        );
        assert!(!load(&p).unwrap().tray.enabled);
    }
}
