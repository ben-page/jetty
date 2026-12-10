//! The pure edit of the config file's text: the edits the client makes, and
//! [`edit_text`], which applies them keeping everything else byte for byte.

use std::path::Path;

use toml_edit::{DocumentMut, Item, Table, Value};

use crate::ConfigError;
use crate::schema::settings::{Settings, TabPosition, TabStyle, line_col, parse, spelling};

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
    /// `activity_panel.open_for_agents`: the user opened or closed an agent's panel.
    ActivityPanelOpen(bool),
}

impl SettingChange {
    /// The general edit this change stands for.
    #[must_use]
    pub fn edit(&self) -> SettingEdit {
        let (key, value) = match self {
            Self::TabStyle(style) => ("tabs.style", SettingValue::Str(spelling(*style))),
            Self::TabPosition(pos) => ("tabs.position", SettingValue::Str(spelling(*pos))),
            Self::FontSize(px) => ("font.size_px", SettingValue::from_f32(*px)),
            Self::TrayEnabled(on) => ("tray.enabled", SettingValue::Bool(*on)),
            Self::ActivityPanelWidth(px) => {
                ("activity_panel.width_px", SettingValue::from_f32(*px))
            }
            Self::ActivityPanelOpen(on) => {
                ("activity_panel.open_for_agents", SettingValue::Bool(*on))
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

/// Applies `edits` to the config file's `text` and returns the new text,
/// keeping everything an edit does not touch byte for byte (comments, layout
/// and the text of any key that has an error). `path` is used only in error
/// text. It does no file system call.
///
/// An error in a top-level key the edits do not touch does not block it. A
/// top-level key is the first segment of an edit's key (`font` for
/// `font.size_px`).
///
/// # Errors
/// [`ConfigError::Parse`] if `text` is not TOML, [`ConfigError::Edit`] if an
/// edit cannot be applied, and the first error (in file order, with its place
/// in the new text) of a top-level key an edit touched, if that key has one
/// after the edits.
pub fn edit_text(path: &Path, text: &str, edits: &[SettingEdit]) -> Result<String, ConfigError> {
    let mut doc: DocumentMut = text.parse().map_err(|e: toml_edit::TomlError| {
        let (line, col) = e.span().map_or((1, 1), |s| line_col(text, s.start));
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
    let touched: Vec<&str> = edits
        .iter()
        .filter_map(|e| e.key.split('.').next())
        .collect();
    match parse(path, &out, &Settings::default())
        .errors
        .into_iter()
        .find(|e| e.key().is_some_and(|k| touched.contains(&k)))
    {
        Some(e) => Err(e),
        None => Ok(out),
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

/// The tests' commented config: a comment line, then a top-level key and a
/// table's key, each with a trailing comment. Shared by the writer's and the
/// catalogue's tests.
#[cfg(test)]
pub(crate) const COMMENTED: &str =
    "# mine\nscrollback_lines = 5000 # lines\n\n[font]\nfamily = \"Fira Code\" # good\n";

/// Helpers the writer's tests and this module's tests share.
#[cfg(test)]
pub(crate) mod test_support {
    use std::path::Path;

    use super::*;

    pub(crate) fn scroll() -> SettingChange {
        SettingChange::TabStyle(TabStyle::Scroll)
    }

    pub(crate) fn edit(key: &'static str, value: Option<SettingValue>) -> SettingEdit {
        SettingEdit { key, value }
    }

    /// The settings `text` loads to; it must have no error.
    pub(crate) fn loaded(text: &str) -> Settings {
        let l = parse(Path::new("config.toml"), text, &Settings::default());
        assert!(l.errors.is_empty(), "{:?}", l.errors);
        l.settings
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::test_support::{edit, loaded, scroll};
    use super::*;
    use crate::schema::settings::PanelSide;

    /// `edits` applied to `text`; the edit must be accepted.
    fn done(text: &str, edits: &[SettingEdit]) -> String {
        edit_text(Path::new("config.toml"), text, edits).unwrap()
    }

    /// `change` applied to `text`; the edit must be accepted.
    fn changed(text: &str, change: &SettingChange) -> String {
        done(text, &[change.edit()])
    }

    /// The error of an edit that must be refused.
    fn refused(text: &str, edits: &[SettingEdit]) -> ConfigError {
        edit_text(Path::new("config.toml"), text, edits).unwrap_err()
    }

    /// The text of the first error `text` has.
    fn first_error(text: &str) -> String {
        let l = parse(Path::new("config.toml"), text, &Settings::default());
        l.errors[0].to_string()
    }

    #[test]
    fn an_edit_is_accepted_beside_an_error_elsewhere() {
        let text = "# mine\n[keys]\n# keep me\nnew_tab = \"ctrl+\"  # broken\n\n[font]\nsize_px = 14.0 # px\n";
        let out = done(
            text,
            &[edit("font.size_px", Some(SettingValue::Float(16.0)))],
        );
        assert_eq!(
            out,
            "# mine\n[keys]\n# keep me\nnew_tab = \"ctrl+\"  # broken\n\n[font]\nsize_px = 16.0 # px\n"
        );
        // A key the file does not have yet, in a new table, below the bad one.
        let out = done(
            text,
            &[edit("tabs.style", Some(SettingValue::Str("scroll".into())))],
        );
        assert!(
            out.starts_with("# mine\n[keys]\n# keep me\nnew_tab = \"ctrl+\"  # broken\n\n[font]"),
            "{out}"
        );
        // A top-level key beside a bad table.
        let out = done(
            text,
            &[edit("scrollback_lines", Some(SettingValue::Int(500)))],
        );
        assert!(out.contains("new_tab = \"ctrl+\"  # broken\n"), "{out}");
        assert!(out.contains("scrollback_lines = 500"), "{out}");
    }

    #[test]
    fn an_edit_that_repairs_its_own_table_is_accepted() {
        let text = "[font]\nsize_px = 999 # too big\nfamily = \"Fira Code\"\n";
        // A set of the bad key.
        let out = done(
            text,
            &[edit("font.size_px", Some(SettingValue::Float(16.0)))],
        );
        assert_eq!(
            out,
            "[font]\nsize_px = 16.0 # too big\nfamily = \"Fira Code\"\n"
        );
        loaded(&out);
        // A remove of the bad key.
        let out = done(text, &[edit("font.size_px", None)]);
        assert_eq!(out, "[font]\nfamily = \"Fira Code\"\n");
        loaded(&out);
    }

    #[test]
    fn an_edit_into_a_still_broken_table_is_refused() {
        // A second bad key: the edit repairs one, the table stays broken, and
        // the error has its place in the new text.
        let text = "[font]\nsize_px = 999\nligatures = 3\n";
        let err = refused(
            text,
            &[edit("font.size_px", Some(SettingValue::Float(16.0)))],
        );
        assert_eq!(err.key(), Some("font"), "{err:?}");
        assert_eq!(
            err.to_string(),
            first_error("[font]\nsize_px = 16.0\nligatures = 3\n")
        );
        assert!(err.to_string().starts_with("config.toml:3:"), "{err}");
        // A remove of the bad key leaves the other.
        let err = refused(text, &[edit("font.size_px", None)]);
        assert_eq!(err.key(), Some("font"), "{err:?}");
        assert!(err.to_string().starts_with("config.toml:2:"), "{err}");
        // An edit that makes a good table bad, beside a bad one.
        let text = "[keys]\nnew_tab = \"ctrl+\"\n[font]\nsize_px = 14.0\n";
        let err = refused(
            text,
            &[edit("font.size_px", Some(SettingValue::Float(999.0)))],
        );
        assert_eq!(err.key(), Some("font"), "{err:?}");
        assert!(err.to_string().contains("font.size_px"), "{err}");
    }

    #[test]
    fn the_first_error_in_file_order_is_the_one_returned() {
        // Both touched keys fail afterwards; the batch lists the later one
        // first, so the order is the file's, not the batch's.
        let text = "scrollback_lines = 10\n[font]\nsize_px = 14.0\n";
        let err = refused(
            text,
            &[
                edit("font.size_px", Some(SettingValue::Float(999.0))),
                edit("scrollback_lines", Some(SettingValue::Int(2_000_000))),
            ],
        );
        assert_eq!(err.key(), Some("scrollback_lines"), "{err:?}");
        assert!(err.to_string().starts_with("config.toml:1:"), "{err}");
    }

    #[test]
    fn an_edit_into_a_table_with_an_unknown_key_is_refused() {
        let err = refused(
            "[font]\nbogus = 1\n",
            &[edit("font.family", Some(SettingValue::Str("X".into())))],
        );
        assert_eq!(err.key(), Some("font"), "{err:?}");
        assert!(err.to_string().contains("bogus"), "{err}");
    }

    #[test]
    fn a_top_level_edit_checks_its_own_key_only() {
        let text = "scrollback_lines = 500\nemoji_font = 3\n";
        let err = refused(text, &[edit("emoji_font", Some(SettingValue::Int(4)))]);
        assert_eq!(err.key(), Some("emoji_font"), "{err:?}");
        let out = done(
            text,
            &[edit("scrollback_lines", Some(SettingValue::Int(600)))],
        );
        assert_eq!(out, "scrollback_lines = 600\nemoji_font = 3\n");
    }

    #[test]
    fn an_edit_is_refused_when_the_text_is_not_toml() {
        let text = "[font\nsize_px = \n";
        let err = refused(text, &[scroll().edit()]);
        assert!(matches!(err, ConfigError::Parse { .. }), "{err:?}");
        assert_eq!(err.key(), None);
    }

    #[test]
    fn an_edit_that_cannot_be_applied_is_refused_beside_an_error() {
        let text = "[keys]\nnew_tab = \"ctrl+\"\n[font]\nsize_px = 14.0\n";
        let err = refused(text, &[edit("a.b.c", None)]);
        assert!(matches!(err, ConfigError::Edit { .. }), "{err:?}");
    }

    #[test]
    fn a_batch_refused_in_one_edit_gives_nothing() {
        let text = "[font]\nsize_px = 14.0\n";
        let err = refused(
            text,
            &[
                edit("font.size_px", Some(SettingValue::Float(16.0))),
                edit("default_profile", Some(SettingValue::Str("nope".into()))),
            ],
        );
        assert_eq!(err.key(), Some("default_profile"), "{err:?}");
    }

    #[test]
    fn write_preserves_comments_and_layout() {
        let orig = "# my config\n\n[font]\nfamily = \"Fira Code\"  # the good one\n\n[colors]\nscheme = \"gruvbox-dark\"\n";
        let want = "# my config\n\n[font]\nfamily = \"Fira Code\"  # the good one\nsize_px = 16.0\n\n[colors]\nscheme = \"gruvbox-dark\"\n";
        assert_eq!(changed(orig, &SettingChange::FontSize(16.0)), want);
    }

    #[test]
    fn write_keeps_the_trailing_comment_of_a_replaced_value() {
        assert_eq!(
            changed(
                "[font]\nsize_px = 14.0  # mine\n",
                &SettingChange::FontSize(16.0)
            ),
            "[font]\nsize_px = 16.0  # mine\n"
        );
    }

    #[test]
    fn write_creates_a_missing_table_as_a_header() {
        assert_eq!(
            changed("scrollback_lines = 500\n", &SettingChange::FontSize(16.0)),
            "scrollback_lines = 500\n\n[font]\nsize_px = 16.0\n"
        );
    }

    #[test]
    fn write_updates_inline_and_dotted_forms() {
        assert_eq!(
            changed("tabs = { style = \"wrap\" }\n", &scroll()),
            "tabs = { style = \"scroll\" }\n"
        );
        assert_eq!(
            changed("tabs.style = \"wrap\"\n", &scroll()),
            "tabs.style = \"scroll\"\n"
        );
    }

    #[test]
    fn write_setting_sets_activity_panel_width() {
        let out = changed(
            "[activity_panel]\nside = \"left\"\n",
            &SettingChange::ActivityPanelWidth(420.5),
        );
        let s = loaded(&out);
        assert!((s.activity_panel.width_px - 420.5).abs() < f32::EPSILON);
        assert_eq!(s.activity_panel.side, PanelSide::Left);
    }

    #[test]
    fn write_setting_sets_whether_the_panel_opens_for_agents() {
        let out = changed(
            "[activity_panel]\nside = \"left\"\n",
            &SettingChange::ActivityPanelOpen(true),
        );
        let s = loaded(&out);
        assert!(s.activity_panel.open_for_agents);
        assert_eq!(s.activity_panel.side, PanelSide::Left);
        let e = SettingChange::ActivityPanelOpen(false).edit();
        assert_eq!(
            (e.key, e.value),
            (
                "activity_panel.open_for_agents",
                Some(SettingValue::Bool(false))
            )
        );
    }

    #[test]
    fn activity_panel_width_out_of_range_is_refused() {
        let err = refused(
            "[activity_panel]\nside = \"left\"\n",
            &[SettingChange::ActivityPanelWidth(100.0).edit()],
        );
        assert!(matches!(err, ConfigError::Invalid { .. }), "{err:?}");
    }

    #[test]
    fn write_setting_sets_tab_position() {
        let s = loaded(&changed(
            "[tabs]\nstyle = \"scroll\"\n",
            &SettingChange::TabPosition(TabPosition::Bottom),
        ));
        assert_eq!(s.tabs.position, TabPosition::Bottom);
        assert_eq!(s.tabs.style, TabStyle::Scroll);
    }

    #[test]
    fn written_file_loads_back() {
        let out = changed("", &scroll());
        let out = changed(&out, &SettingChange::FontSize(18.5));
        let s = loaded(&out);
        assert_eq!(s.tabs.style, TabStyle::Scroll);
        assert!((s.font.size_px - 18.5).abs() < f32::EPSILON);
    }

    #[test]
    fn write_tray_enabled_keeps_the_rest_of_the_file() {
        assert_eq!(
            changed(
                "# mine\n[tray]\nenabled = true  # on\n\n[font]\nsize_px = 15.0\n",
                &SettingChange::TrayEnabled(false)
            ),
            "# mine\n[tray]\nenabled = false  # on\n\n[font]\nsize_px = 15.0\n"
        );
        let out = changed(
            "# c\nscrollback_lines = 500\n",
            &SettingChange::TrayEnabled(false),
        );
        assert_eq!(
            out,
            "# c\nscrollback_lines = 500\n\n[tray]\nenabled = false\n"
        );
        assert!(!loaded(&out).tray.enabled);
    }

    #[test]
    fn a_batch_applies_every_edit_in_one_write() {
        let out = done(
            COMMENTED,
            &[
                edit("font.size_px", Some(SettingValue::Float(16.0))),
                edit("tabs.style", Some(SettingValue::Str("scroll".into()))),
                edit("scrollback_lines", Some(SettingValue::Int(20000))),
            ],
        );
        assert_eq!(
            out,
            "# mine\nscrollback_lines = 20000 # lines\n\n[font]\nfamily = \"Fira Code\" # good\nsize_px = 16.0\n\n[tabs]\nstyle = \"scroll\"\n"
        );
    }

    #[test]
    fn a_top_level_key_lands_before_the_first_table() {
        let out = done(
            "[font]\nsize_px = 14.0\n",
            &[edit(
                "emoji_font",
                Some(SettingValue::Str("Twemoji".into())),
            )],
        );
        let key = out.find("emoji_font").unwrap();
        assert!(key < out.find("[font]").unwrap(), "{out}");
        assert_eq!(loaded(&out).emoji_font, "Twemoji");
    }

    #[test]
    fn removing_a_key_keeps_the_rest() {
        let out = done(COMMENTED, &[edit("font.family", None)]);
        assert_eq!(out, "# mine\nscrollback_lines = 5000 # lines\n\n[font]\n");
        loaded(&out);
    }

    #[test]
    fn removing_a_missing_key_changes_nothing() {
        let out = done(
            COMMENTED,
            &[
                edit("font.size_px", None),
                edit("nothing.here", None),
                edit("emoji_font", None),
            ],
        );
        assert_eq!(out, COMMENTED);
    }

    #[test]
    fn removing_from_an_inline_table_keeps_it_inline() {
        assert_eq!(
            done(
                "font = { family = \"X\", size_px = 15.0 }\n",
                &[edit("font.family", None)]
            ),
            "font = { size_px = 15.0 }\n"
        );
    }

    #[test]
    fn floats_are_written_in_shortest_form() {
        let out = done(
            "",
            &[
                edit("font.size_px", Some(SettingValue::Float(14.1))),
                edit("window.opacity", Some(SettingValue::Float(0.85))),
            ],
        );
        assert!(out.contains("size_px = 14.1\n"), "{out}");
        assert!(out.contains("opacity = 0.85\n"), "{out}");
    }

    #[test]
    fn a_bad_key_is_an_error_not_a_panic() {
        for key in ["", "a.b.c", ".x", "x."] {
            let err = refused(COMMENTED, &[edit(key, None)]);
            assert!(matches!(err, ConfigError::Edit { .. }), "{err:?}");
        }
    }

    #[test]
    fn a_root_key_that_is_a_table_is_not_removed_or_replaced() {
        for value in [None, Some(SettingValue::Str("x".into()))] {
            let err = refused(COMMENTED, &[edit("font", value)]);
            assert!(matches!(err, ConfigError::Edit { .. }), "{err:?}");
        }
    }

    #[test]
    fn a_root_key_that_is_an_inline_table_or_array_is_not_removed_or_replaced() {
        for (key, text) in [
            ("font", "font = { size_px = 15.0 }\n"),
            ("shell", "shell = [\"zsh\"]\n"),
        ] {
            for value in [None, Some(SettingValue::Str("x".into()))] {
                let err = refused(text, &[edit(key, value.clone())]);
                assert!(
                    matches!(err, ConfigError::Edit { .. }),
                    "{key} {value:?}: {err:?}"
                );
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

    #[test]
    fn an_empty_emoji_font_is_accepted() {
        // What the dialog writes when the field is cleared: it removes the key.
        let cleared = crate::entry("emoji_font")
            .unwrap()
            .edit(&SettingValue::Str(String::new()));
        assert_eq!(cleared.value, None);
        // An edit to "" is accepted, and the file it makes loads with no error.
        let out = done(
            "emoji_font = \"Twemoji\"\n",
            &[edit("emoji_font", Some(SettingValue::Str(String::new())))],
        );
        assert_eq!(out, "emoji_font = \"\"\n");
        assert_eq!(
            loaded(&out).emoji_font,
            crate::schema::settings::DEFAULT_EMOJI_FONT
        );
    }

    #[test]
    fn a_setting_change_writes_the_catalogue_spelling() {
        use crate::schema::catalogue::{Kind, entry};
        // Every choice variant of `SettingChange`, with every value its enum has.
        let changes = [
            (
                "tabs.style",
                vec![
                    SettingChange::TabStyle(TabStyle::Wrap),
                    SettingChange::TabStyle(TabStyle::Scroll),
                ],
            ),
            (
                "tabs.position",
                vec![
                    SettingChange::TabPosition(TabPosition::Top),
                    SettingChange::TabPosition(TabPosition::Bottom),
                ],
            ),
        ];
        for (key, changes) in changes {
            let Kind::Choice(choices) = entry(key).unwrap().kind else {
                panic!("{key} is a choice");
            };
            let written: Vec<SettingValue> = changes
                .iter()
                .map(|c| {
                    let e = c.edit();
                    assert_eq!(e.key, key, "{c:?}");
                    e.value.unwrap()
                })
                .collect();
            let listed: Vec<SettingValue> = choices
                .iter()
                .map(|(v, _)| SettingValue::Str((*v).to_owned()))
                .collect();
            assert_eq!(written, listed, "{key}");
        }
    }
}
