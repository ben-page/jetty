//! Writing setting edits back to the config file, batched, atomically and
//! comment-preserving.

use std::ffi::OsString;
use std::fs;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use toml_edit::{DocumentMut, Item, Table, Value};

use crate::settings::{ConfigError, Settings, TabPosition, TabStyle, line_col, parse};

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

impl SettingChange {
    /// The general edit this change stands for.
    #[must_use]
    pub fn edit(&self) -> SettingEdit {
        let (key, value) = match self {
            Self::TabStyle(style) => ("tabs.style", SettingValue::Str(style.as_str().to_owned())),
            Self::TabPosition(pos) => ("tabs.position", SettingValue::Str(pos.as_str().to_owned())),
            Self::FontSize(px) => ("font.size_px", SettingValue::from_f32(*px)),
            Self::TrayEnabled(on) => ("tray.enabled", SettingValue::Bool(*on)),
            Self::ActivityPanelWidth(px) => {
                ("activity_panel.width_px", SettingValue::from_f32(*px))
            }
        };
        SettingEdit {
            key,
            value: Some(value),
        }
    }
}

/// A value the config file holds.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub enum SettingValue {
    /// A boolean.
    Bool(bool),
    /// An integer.
    Int(i64),
    /// A float, written in the shortest decimal form that round-trips.
    Float(f64),
    /// A string.
    Str(String),
}

impl SettingValue {
    /// An `f32` setting as a [`SettingValue::Float`], through the `f32`'s
    /// shortest decimal, so 14.1f32 is 14.1, not 14.100000381.
    pub(crate) fn from_f32(v: f32) -> Self {
        Self::Float(
            v.to_string()
                .parse::<f64>()
                .unwrap_or_else(|_| f64::from(v)),
        )
    }

    fn to_toml(&self) -> Value {
        match self {
            Self::Bool(b) => Value::from(*b),
            Self::Int(i) => Value::from(*i),
            Self::Float(f) => Value::from(*f),
            Self::Str(s) => Value::from(s.as_str()),
        }
    }
}

/// One edit to the config file: set a key, or remove it.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub struct SettingEdit {
    /// A dotted path: `"scrollback_lines"` (top level) or `"font.size_px"`
    /// (a table's key).
    pub key: &'static str,
    /// The new value; `None` removes the key.
    pub value: Option<SettingValue>,
}

/// Sets one value in the config file; see [`write_settings`].
///
/// # Errors
/// As [`write_settings`].
pub fn write_setting(path: &Path, change: &SettingChange) -> Result<(), ConfigError> {
    write_settings(path, &[change.edit()])
}

/// Applies every edit in one read, one check and one atomic write, keeping
/// everything else byte for byte.
///
/// A missing file is an empty document. The file is replaced atomically (a
/// temp file in the target's directory, then `rename`); a symlinked config
/// file stays a link and its target changes, but a hard-linked file is replaced
/// by a new inode (the hard link stops being shared). The result is checked
/// with the normal loader before anything is written; if any edit fails,
/// nothing is.
///
/// # Errors
/// [`ConfigError::Parse`] if the file does not parse (it is left untouched),
/// [`ConfigError::Edit`] if an edit cannot be applied, [`ConfigError::Invalid`]
/// if the file or the result has a value the loader rejects,
/// [`ConfigError::Io`] if reading or writing fails.
pub fn write_settings(path: &Path, edits: &[SettingEdit]) -> Result<(), ConfigError> {
    let io_err = |source| ConfigError::Io {
        path: path.to_owned(),
        source,
    };
    let text = match fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(io_err(e)),
    };
    refuse_any_error(path, &text)?;
    let mut doc: DocumentMut = text.parse().map_err(|e: toml_edit::TomlError| {
        let (line, col) = e.span().map_or((1, 1), |s| line_col(&text, s.start));
        ConfigError::Parse {
            path: path.to_owned(),
            line,
            col,
            key: None,
            message: e.message().to_owned(),
        }
    })?;
    for edit in edits {
        apply(&mut doc, edit).map_err(|message| ConfigError::Edit {
            path: path.to_owned(),
            message,
        })?;
    }
    let out = doc.to_string();
    refuse_any_error(path, &out)?;
    if out == text {
        return Ok(());
    }
    replace_file(path, out.as_bytes()).map_err(io_err)
}

/// The writer's rule: a file with any error is refused, with its first error.
fn refuse_any_error(path: &Path, text: &str) -> Result<(), ConfigError> {
    match parse(path, text, &Settings::default())
        .errors
        .into_iter()
        .next()
    {
        Some(e) => Err(e),
        None => Ok(()),
    }
}

/// Sets or removes the edit's key, keeping a replaced value's decor (its
/// spacing and trailing comment) and the table's form (header, inline,
/// dotted). A missing table becomes a `[table]` header; removing from a
/// missing table or removing a missing key is a no-op. A one-segment key
/// whose value is a table or a list is refused.
fn apply(doc: &mut DocumentMut, edit: &SettingEdit) -> Result<(), String> {
    let mut parts = edit.key.split('.');
    let (table, key) = match (parts.next(), parts.next(), parts.next()) {
        (Some(key), None, _) if !key.is_empty() => (None, key),
        (Some(table), Some(key), None) if !table.is_empty() && !key.is_empty() => {
            (Some(table), key)
        }
        _ => return Err(format!("{:?} is not a setting key", edit.key)),
    };
    // A table or a list in any form (header, inline, array of tables, array)
    // is not one setting: setting or removing it would replace them all.
    if table.is_none()
        && doc
            .get(key)
            .is_some_and(|item| !item.is_value() || item.is_inline_table() || item.is_array())
    {
        return Err(format!("{key} is a table or a list, not a setting"));
    }
    let Some(value) = &edit.value else {
        match table {
            None => {
                doc.remove(key);
            }
            Some(table) => {
                if let Some(item) = doc.get_mut(table) {
                    let tl = item
                        .as_table_like_mut()
                        .ok_or_else(|| format!("{table} is not a table"))?;
                    tl.remove(key);
                }
            }
        }
        return Ok(());
    };
    let mut new = value.to_toml();
    let tl: &mut dyn toml_edit::TableLike = match table {
        None => doc.as_table_mut(),
        Some(table) => {
            if doc.get(table).is_none() {
                doc.insert(table, Item::Table(Table::new()));
            }
            doc.get_mut(table)
                .and_then(Item::as_table_like_mut)
                .ok_or_else(|| format!("{table} is not a table"))?
        }
    };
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

/// The tests' commented config: a comment line, then a top-level key and a
/// table's key, each with a trailing comment. Shared by the writer's and the
/// catalogue's tests.
#[cfg(test)]
pub(crate) const COMMENTED: &str =
    "# mine\nscrollback_lines = 5000 # lines\n\n[font]\nfamily = \"Fira Code\" # good\n";

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;

    use super::*;
    use crate::settings::{PanelSide, load_strict};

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
        let s = load_strict(&p).unwrap();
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
        let s = load_strict(&p).unwrap();
        assert_eq!(s.tabs.position, TabPosition::Bottom);
        assert_eq!(s.tabs.style, TabStyle::Scroll);
    }

    #[test]
    fn written_file_loads_back() {
        let dir = tempfile::tempdir().unwrap();
        let p = file(&dir, "");
        write_setting(&p, &scroll()).unwrap();
        write_setting(&p, &SettingChange::FontSize(18.5)).unwrap();
        let s = load_strict(&p).unwrap();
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
        assert!(!load_strict(&p).unwrap().tray.enabled);
    }

    fn edit(key: &'static str, value: Option<SettingValue>) -> SettingEdit {
        SettingEdit { key, value }
    }

    #[test]
    fn a_batch_applies_every_edit_in_one_write() {
        let dir = tempfile::tempdir().unwrap();
        let p = file(&dir, COMMENTED);
        write_settings(
            &p,
            &[
                edit("font.size_px", Some(SettingValue::Float(16.0))),
                edit("tabs.style", Some(SettingValue::Str("scroll".into()))),
                edit("scrollback_lines", Some(SettingValue::Int(20000))),
            ],
        )
        .unwrap();
        assert_eq!(
            fs::read_to_string(&p).unwrap(),
            "# mine\nscrollback_lines = 20000 # lines\n\n[font]\nfamily = \"Fira Code\" # good\nsize_px = 16.0\n\n[tabs]\nstyle = \"scroll\"\n"
        );
    }

    #[test]
    fn a_failing_batch_writes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let p = file(&dir, COMMENTED);
        let err = write_settings(
            &p,
            &[
                edit("font.size_px", Some(SettingValue::Float(16.0))),
                edit("default_profile", Some(SettingValue::Str("nope".into()))),
            ],
        )
        .unwrap_err();
        assert!(matches!(err, ConfigError::Invalid { .. }), "{err:?}");
        assert_eq!(fs::read_to_string(&p).unwrap(), COMMENTED);
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn a_top_level_key_lands_before_the_first_table() {
        let dir = tempfile::tempdir().unwrap();
        let p = file(&dir, "[font]\nsize_px = 14.0\n");
        write_settings(
            &p,
            &[edit(
                "emoji_font",
                Some(SettingValue::Str("Twemoji".into())),
            )],
        )
        .unwrap();
        let text = fs::read_to_string(&p).unwrap();
        let key = text.find("emoji_font").unwrap();
        assert!(key < text.find("[font]").unwrap(), "{text}");
        assert_eq!(load_strict(&p).unwrap().emoji_font, "Twemoji");
    }

    #[test]
    fn removing_a_key_keeps_the_rest() {
        let dir = tempfile::tempdir().unwrap();
        let p = file(&dir, COMMENTED);
        write_settings(&p, &[edit("font.family", None)]).unwrap();
        assert_eq!(
            fs::read_to_string(&p).unwrap(),
            "# mine\nscrollback_lines = 5000 # lines\n\n[font]\n"
        );
        load_strict(&p).unwrap();
    }

    #[test]
    fn removing_a_missing_key_changes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let p = file(&dir, COMMENTED);
        #[cfg(unix)]
        let inode = std::os::unix::fs::MetadataExt::ino(&fs::metadata(&p).unwrap());
        write_settings(
            &p,
            &[edit("font.size_px", None), edit("nothing.here", None)],
        )
        .unwrap();
        write_settings(&p, &[edit("emoji_font", None)]).unwrap();
        assert_eq!(fs::read_to_string(&p).unwrap(), COMMENTED);
        // A rewrite renames a temp file over the config file: a new inode.
        #[cfg(unix)]
        assert_eq!(
            std::os::unix::fs::MetadataExt::ino(&fs::metadata(&p).unwrap()),
            inode,
            "the file was rewritten"
        );
    }

    #[test]
    fn removing_from_an_inline_table_keeps_it_inline() {
        let dir = tempfile::tempdir().unwrap();
        let p = file(&dir, "font = { family = \"X\", size_px = 15.0 }\n");
        write_settings(&p, &[edit("font.family", None)]).unwrap();
        assert_eq!(
            fs::read_to_string(&p).unwrap(),
            "font = { size_px = 15.0 }\n"
        );
    }

    #[test]
    fn floats_are_written_in_shortest_form() {
        let dir = tempfile::tempdir().unwrap();
        let p = file(&dir, "");
        write_settings(
            &p,
            &[
                edit("font.size_px", Some(SettingValue::Float(14.1))),
                edit("window.opacity", Some(SettingValue::Float(0.85))),
            ],
        )
        .unwrap();
        let text = fs::read_to_string(&p).unwrap();
        assert!(text.contains("size_px = 14.1\n"), "{text}");
        assert!(text.contains("opacity = 0.85\n"), "{text}");
    }

    #[test]
    fn a_bad_key_is_an_error_not_a_panic() {
        let dir = tempfile::tempdir().unwrap();
        let p = file(&dir, COMMENTED);
        for key in ["", "a.b.c", ".x", "x."] {
            let err = write_settings(&p, &[edit(key, None)]).unwrap_err();
            assert!(matches!(err, ConfigError::Edit { .. }), "{err:?}");
        }
        assert_eq!(fs::read_to_string(&p).unwrap(), COMMENTED);
    }

    #[test]
    fn a_root_key_that_is_a_table_is_not_removed_or_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let p = file(&dir, COMMENTED);
        for value in [None, Some(SettingValue::Str("x".into()))] {
            let err = write_settings(&p, &[edit("font", value)]).unwrap_err();
            assert!(matches!(err, ConfigError::Edit { .. }), "{err:?}");
            assert_eq!(fs::read_to_string(&p).unwrap(), COMMENTED);
        }
    }

    #[test]
    fn a_root_key_that_is_an_inline_table_or_array_is_not_removed_or_replaced() {
        let dir = tempfile::tempdir().unwrap();
        for (key, text) in [
            ("font", "font = { size_px = 15.0 }\n"),
            ("shell", "shell = [\"zsh\"]\n"),
        ] {
            let p = file(&dir, text);
            for value in [None, Some(SettingValue::Str("x".into()))] {
                let err = write_settings(&p, &[edit(key, value.clone())]).unwrap_err();
                assert!(
                    matches!(err, ConfigError::Edit { .. }),
                    "{key} {value:?}: {err:?}"
                );
                assert_eq!(fs::read_to_string(&p).unwrap(), text, "{key} {value:?}");
            }
        }
    }

    #[test]
    fn a_setting_change_is_a_general_edit() {
        let e = SettingChange::TabStyle(TabStyle::Scroll).edit();
        assert_eq!(
            (e.key, e.value),
            ("tabs.style", Some(SettingValue::Str("scroll".into())))
        );
        let e = SettingChange::TabPosition(TabPosition::Bottom).edit();
        assert_eq!(
            (e.key, e.value),
            ("tabs.position", Some(SettingValue::Str("bottom".into())))
        );
        let e = SettingChange::FontSize(14.1).edit();
        assert_eq!(
            (e.key, e.value),
            ("font.size_px", Some(SettingValue::Float(14.1)))
        );
        let e = SettingChange::TrayEnabled(false).edit();
        assert_eq!(
            (e.key, e.value),
            ("tray.enabled", Some(SettingValue::Bool(false)))
        );
        let e = SettingChange::ActivityPanelWidth(420.5).edit();
        assert_eq!(
            (e.key, e.value),
            ("activity_panel.width_px", Some(SettingValue::Float(420.5)))
        );
    }
}
