use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;

use super::*;
use crate::settings::{ConfigError, load};
use crate::write::{COMMENTED, write_settings};

fn file(dir: &tempfile::TempDir, text: &str) -> PathBuf {
    let p = dir.path().join("config.toml");
    fs::write(&p, text).unwrap();
    p
}

/// Writes `entry` = `v` into an empty file with the general writer, then
/// loads it.
fn load_with(entry: &Entry, v: &SettingValue) -> Result<Settings, ConfigError> {
    let dir = tempfile::tempdir().unwrap();
    let p = file(&dir, "");
    write_settings(&p, &[entry.edit(v)])?;
    load(&p)
}

fn str_value(s: &str) -> SettingValue {
    SettingValue::Str(s.to_owned())
}

/// A valid value of the entry's kind that differs from its value in `s`.
fn other_value(entry: &Entry, s: &Settings) -> SettingValue {
    let current = entry.read(s);
    match (entry.kind, &current) {
        (Kind::Switch, SettingValue::Bool(b)) => SettingValue::Bool(!b),
        (Kind::Choice(choices), _) => choices
            .iter()
            .map(|(value, _)| str_value(value))
            .find(|v| *v != current)
            .unwrap(),
        (Kind::Int { max, step, .. }, SettingValue::Int(i)) => {
            SettingValue::Int(if i + step <= max { i + step } else { i - step })
        }
        (Kind::Float { max, step, .. }, SettingValue::Float(f)) => {
            SettingValue::Float(if f + step <= max { f + step } else { f - step })
        }
        (Kind::Font { .. }, _) => str_value("Jetty Test Font"),
        (Kind::Profile, _) => str_value(&s.profiles.last().unwrap().name),
        (kind, v) => panic!("{}: {v:?} is not a {kind:?} value", entry.key),
    }
}

/// The table and the bare key of a dotted key.
fn split_key(key: &str) -> (Option<&str>, &str) {
    match key.split_once('.') {
        Some((table, field)) => (Some(table), field),
        None => (None, key),
    }
}

#[test]
fn defaults_match_settings_default() {
    // The defaults docs/user/settings.md gives, in catalogue order.
    let want: &[(&str, SettingValue)] = &[
        ("colors.scheme", str_value("crisp-dark")),
        ("font.family", str_value("")),
        ("font.size_px", SettingValue::Float(14.0)),
        ("font.ligatures", SettingValue::Bool(false)),
        ("emoji_font", str_value("Noto Color Emoji")),
        ("cursor.style", str_value("block")),
        ("window.opacity", SettingValue::Float(1.0)),
        ("default_profile", str_value("")),
        ("scrollback_lines", SettingValue::Int(10_000)),
        ("shell_integration.enabled", SettingValue::Bool(true)),
        ("tabs.style", str_value("wrap")),
        ("tabs.position", str_value("top")),
        ("new_terminal", str_value("tab")),
        ("overview.rows", str_value("auto")),
        ("workspaces.window_mode", str_value("window")),
        ("workspaces.auto_per_repo", SettingValue::Bool(false)),
        ("menus.alt_tap", SettingValue::Bool(true)),
        ("menus.alt_letters", SettingValue::Bool(false)),
        ("keyboard.ime", SettingValue::Bool(true)),
        ("keyboard.kitty_protocol", SettingValue::Bool(true)),
        ("activity_panel.side", str_value("right")),
        ("activity_panel.width_px", SettingValue::Float(360.0)),
        ("activity_panel.open_for_agents", SettingValue::Bool(true)),
        ("status.long_running_secs", SettingValue::Int(10)),
        ("status.quiet_after_secs", SettingValue::Int(30)),
        ("status.busy_min_secs", SettingValue::Int(2)),
        ("notifications.enabled", SettingValue::Bool(true)),
        ("notifications.when", str_value("unfocused")),
        ("notifications.needs_you", SettingValue::Bool(true)),
        ("notifications.failed", SettingValue::Bool(true)),
        ("notifications.done", SettingValue::Bool(true)),
        ("notifications.program", SettingValue::Bool(true)),
        ("notifications.gone_quiet", SettingValue::Bool(false)),
        ("notifications.working", SettingValue::Bool(false)),
        ("notifications.new_output", SettingValue::Bool(false)),
        ("tray.enabled", SettingValue::Bool(true)),
    ];
    let keys: Vec<_> = entries().iter().map(|e| e.key).collect();
    let want_keys: Vec<_> = want.iter().map(|(k, _)| *k).collect();
    assert_eq!(keys, want_keys);
    let d = Settings::default();
    for (key, value) in want {
        assert_eq!(entry(key).unwrap().read(&d), *value, "{key}");
    }
}

#[test]
fn numeric_ranges_match_the_loader() {
    let mut checked = 0;
    for e in entries() {
        let (min, max, below, above) = match e.kind {
            Kind::Int { min, max, step, .. } => (
                SettingValue::Int(min),
                SettingValue::Int(max),
                SettingValue::Int(min - step),
                SettingValue::Int(max + step),
            ),
            Kind::Float { min, max, step, .. } => (
                SettingValue::Float(min),
                SettingValue::Float(max),
                SettingValue::Float(min - step),
                SettingValue::Float(max + step),
            ),
            Kind::Switch | Kind::Choice(_) | Kind::Font { .. } | Kind::Profile => continue,
        };
        checked += 1;
        for v in [&min, &max] {
            let s = load_with(e, v).unwrap_or_else(|err| panic!("{} = {v:?}: {err}", e.key));
            assert_eq!(e.read(&s), *v, "{} reads back", e.key);
        }
        assert!(load_with(e, &above).is_err(), "{} = {above:?} loads", e.key);
        let below_err = load_with(e, &below).map(|_| ());
        if min == SettingValue::Int(0) {
            // Every `Int` field is unsigned: below 0 the file does not parse.
            assert!(
                matches!(below_err, Err(ConfigError::Parse { .. })),
                "{} = {below:?}: {below_err:?}",
                e.key
            );
        } else {
            assert!(below_err.is_err(), "{} = {below:?} loads", e.key);
        }
    }
    assert!(checked > 0, "no numeric entry was checked");
}

#[test]
fn choices_match_the_loader() {
    let mut checked = 0;
    for e in entries() {
        let Kind::Choice(choices) = e.kind else {
            continue;
        };
        checked += 1;
        assert!(choices.len() >= 2, "{}", e.key);
        for (value, _) in choices {
            let s = load_with(e, &str_value(value))
                .unwrap_or_else(|err| panic!("{} = {value:?}: {err}", e.key));
            assert_eq!(e.read(&s), str_value(value), "{}", e.key);
        }
        let err = load_with(e, &str_value("nope")).unwrap_err().to_string();
        let Some((_, expected)) = err.split_once("expected ") else {
            // `colors.scheme` is checked against SCHEME_NAMES, not a serde
            // enum; `the_scheme_choice_offers_every_scheme` guards it.
            assert_eq!(e.key, "colors.scheme", "{err}");
            continue;
        };
        let accepted: BTreeSet<&str> = expected.split('`').skip(1).step_by(2).collect();
        let listed: BTreeSet<&str> = choices.iter().map(|(v, _)| *v).collect();
        assert_eq!(listed, accepted, "{}", e.key);
    }
    assert!(checked > 0, "no choice entry was checked");
}

#[test]
fn the_scheme_choice_offers_every_scheme() {
    let Kind::Choice(choices) = entry("colors.scheme").unwrap().kind else {
        panic!("colors.scheme is a choice");
    };
    let values: Vec<_> = choices.iter().map(|(v, _)| *v).collect();
    assert_eq!(values, crate::schemes::SCHEME_NAMES);
}

#[test]
fn writing_a_scheme_sets_its_colours() {
    let e = entry("colors.scheme").unwrap();
    let mut s = Settings::default();
    e.write(&mut s, &str_value("gruvbox-dark"));
    assert_eq!(s.colors, crate::schemes::scheme("gruvbox-dark").unwrap());
}

#[test]
fn write_then_read_round_trips() {
    for e in entries() {
        let mut s = Settings::default();
        let v = other_value(e, &s);
        assert_ne!(
            e.read(&s),
            v,
            "{}: the value differs from the default",
            e.key
        );
        e.write(&mut s, &v);
        assert_eq!(e.read(&s), v, "{}", e.key);
    }
}

#[test]
fn a_value_of_the_wrong_kind_is_ignored() {
    for e in entries() {
        let wrong = match e.kind {
            Kind::Switch => SettingValue::Int(1),
            _ => SettingValue::Bool(true),
        };
        let mut s = Settings::default();
        e.write(&mut s, &wrong);
        assert_eq!(s, Settings::default(), "{}", e.key);
    }
}

#[test]
fn empty_font_and_profile_mean_the_default() {
    for key in ["font.family", "emoji_font", "default_profile"] {
        let e = entry(key).unwrap();
        let mut s = Settings::default();
        let v = other_value(e, &s);
        e.write(&mut s, &v);
        e.write(&mut s, &str_value(""));
        assert_eq!(s, Settings::default(), "{key}");
        assert_eq!(
            e.edit(&str_value("")),
            SettingEdit { key, value: None },
            "{key}: empty removes the key"
        );
    }
    let e = entry("font.family").unwrap();
    assert_eq!(
        e.edit(&str_value("Fira Code")).value,
        Some(str_value("Fira Code"))
    );
}

#[test]
fn edits_keep_the_rest_of_the_file() {
    for e in entries() {
        let dir = tempfile::tempdir().unwrap();
        let p = file(&dir, COMMENTED);
        let v = other_value(e, &load(&p).unwrap());
        write_settings(&p, &[e.edit(&v)]).unwrap_or_else(|err| panic!("{}: {err}", e.key));
        let text = fs::read_to_string(&p).unwrap();
        assert_keeps_the_fixture(e.key, &text);
        assert_eq!(e.read(&load(&p).unwrap()), v, "{}", e.key);
    }
}

/// `text` is [`COMMENTED`] with only `key`'s edit: take away `key`'s own line
/// (it must keep its trailing comment if [`COMMENTED`] had the key) and, when
/// the edit created `key`'s table, the new `[table]` header and the blank line
/// before it, and what is left is [`COMMENTED`] without `key`'s line, byte for
/// byte.
fn assert_keeps_the_fixture(key: &str, text: &str) {
    let (key_table, field) = split_key(key);
    let own_prefix = format!("{field} =");
    let (mut want, want_own) = lines_and_own(COMMENTED, key_table, &own_prefix);
    let (mut got, got_own) = lines_and_own(text, key_table, &own_prefix);
    assert_eq!(
        got_own.len(),
        1,
        "{key}: not one line of its own in\n{text}"
    );
    let own_line = got.remove(got_own[0]);
    if let [i] = want_own[..] {
        let old = want.remove(i);
        let comment = &old[old.find('#').unwrap()..];
        assert!(
            own_line.ends_with(comment),
            "{key}: {own_line:?} lost {comment:?}"
        );
    }
    if let Some(table) = key_table {
        let header = format!("[{table}]\n");
        if !want.contains(&header.as_str()) {
            let at = got.iter().position(|l| *l == header);
            let at = at.unwrap_or_else(|| panic!("{key}: no {header:?} in\n{text}"));
            assert!(
                at > 0 && got[at - 1] == "\n",
                "{key}: no blank line before {header:?}\n{text}"
            );
            got.drain(at - 1..=at);
        }
    }
    assert_eq!(
        got.concat(),
        want.concat(),
        "{key}: changed more than its line\n{text}"
    );
}

/// `text`'s lines, each with its `\n` (so the trailing newline is compared
/// too), and the indexes of the lines under `[table]` (top level for `None`)
/// that start with `prefix`.
fn lines_and_own<'a>(
    text: &'a str,
    table: Option<&str>,
    prefix: &str,
) -> (Vec<&'a str>, Vec<usize>) {
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let mut current = None;
    let mut own = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        if let Some(name) = line
            .trim_end()
            .strip_prefix('[')
            .and_then(|l| l.strip_suffix(']'))
        {
            current = Some(name);
        } else if current == table && line.starts_with(prefix) {
            own.push(i);
        }
    }
    (lines, own)
}

/// The settings docs/user/settings.md documents: each table row's backticked
/// first-column keys, qualified by the section's `[table]` heading. A key
/// that already has a `.` is qualified, and the bare keys after it in its cell
/// take its table. A section with no table rows, or a `[[table]]` list,
/// contributes its table's own name.
fn documented_keys(doc: &str) -> BTreeSet<String> {
    fn backticked(s: &str) -> impl Iterator<Item = &str> {
        s.split('`').skip(1).step_by(2)
    }
    let mut keys = BTreeSet::new();
    let mut section: Option<(String, bool)> = None;
    let mut rows = 0;
    let close = |section: &Option<(String, bool)>, rows, keys: &mut BTreeSet<String>| {
        if let Some((table, list)) = section
            && (rows == 0 || *list)
        {
            keys.insert(table.clone());
        }
    };
    for line in doc.lines() {
        if let Some(heading) = line.strip_prefix("## ") {
            close(&section, rows, &mut keys);
            rows = 0;
            section = backticked(heading).next().map(|t| {
                let list = t.starts_with("[[");
                (t.trim_matches(|c| c == '[' || c == ']').to_owned(), list)
            });
            continue;
        }
        if !line.starts_with("| `") {
            continue;
        }
        rows += 1;
        let cell = line.split('|').nth(1).unwrap();
        let mut table = section.as_ref().map(|(t, _)| t.clone());
        for key in backticked(cell) {
            match key.split_once('.') {
                Some((t, _)) => {
                    table = Some(t.to_owned());
                    keys.insert(key.to_owned());
                }
                None => {
                    keys.insert(match &table {
                        Some(t) => format!("{t}.{key}"),
                        None => key.to_owned(),
                    });
                }
            }
        }
    }
    close(&section, rows, &mut keys);
    keys
}

#[test]
fn every_documented_key_has_an_entry() {
    let doc = include_str!("../../../../docs/user/settings.md");
    let documented = documented_keys(doc);
    // Documented, but not single values: the dialog points to config.toml.
    let excluded = [
        // A list of family names.
        "font.fallbacks",
        // A list: the program, then its arguments.
        "shell",
        // A map from action to chord; the keyboard page points to it.
        "keys",
        // A list of tables; the Profiles page shows it read-only.
        "profiles",
        // The columns of each `[[profiles]]` entry, not settings of their own.
        "profiles.name",
        "profiles.command",
        "profiles.cwd",
        "profiles.env",
        "profiles.icon",
        "profiles.shortcut",
        "profiles.agent",
    ];
    let mut covered: BTreeSet<String> = entries().iter().map(|e| e.key.to_owned()).collect();
    covered.extend(excluded.iter().map(|k| (*k).to_owned()));
    let missing: Vec<_> = documented.difference(&covered).collect();
    let undocumented: Vec<_> = covered.difference(&documented).collect();
    assert!(
        missing.is_empty() && undocumented.is_empty(),
        "documented without an entry: {missing:?}; an entry or exclusion not documented: {undocumented:?}"
    );
}

#[test]
fn the_doc_walk_reads_qualified_and_multi_key_cells() {
    let doc = "## Top level\n\n| Setting |\n|---|\n| `a` | x |\n\n## `[t]`\n\n| `b` | `c` |\n\n\
               ## `[u]` and `[v]`\n\n| `u.x`, `y` | z |\n| `v.w` | z |\n\n## `[k]`\n\nprose\n\n\
               ## `[[p]]`\n\n| Key |\n|---|\n| `n` | z |\n";
    let want: BTreeSet<String> = ["a", "t.b", "u.x", "u.y", "v.w", "k", "p", "p.n"]
        .iter()
        .map(|k| (*k).to_owned())
        .collect();
    assert_eq!(documented_keys(doc), want);
}

#[test]
fn categories_are_in_order_and_profiles_is_empty() {
    let rank = |c: Category| Category::ALL.iter().position(|a| *a == c).unwrap();
    let ranks: Vec<_> = entries().iter().map(|e| rank(e.category)).collect();
    assert!(ranks.is_sorted(), "{ranks:?}");
    assert!(entries().iter().all(|e| e.category != Category::Profiles));
    let labels: Vec<_> = Category::ALL.iter().map(|c| c.label()).collect();
    assert_eq!(
        labels,
        [
            "Appearance",
            "Terminal",
            "Tabs & Windows",
            "Workspaces",
            "Keyboard",
            "Profiles",
            "Agents",
            "Notifications",
        ]
    );
}

#[test]
fn keys_are_unique_and_found() {
    let keys: BTreeSet<_> = entries().iter().map(|e| e.key).collect();
    assert_eq!(keys.len(), entries().len());
    for e in entries() {
        assert!(std::ptr::eq(entry(e.key).unwrap(), e), "{}", e.key);
    }
    assert!(entry("nope").is_none());
}

#[test]
fn only_restart_free_scopes_today() {
    // No setting needs a restart (spec, Constraints); the server applies
    // these to terminals started after a change.
    let new_terminals: Vec<_> = entries()
        .iter()
        .filter(|e| e.applies == Applies::NewTerminals)
        .map(|e| e.key)
        .collect();
    assert_eq!(
        new_terminals,
        [
            "scrollback_lines",
            "shell_integration.enabled",
            "keyboard.kitty_protocol"
        ]
    );
    assert!(entries().iter().all(|e| e.applies != Applies::Restart));
}
