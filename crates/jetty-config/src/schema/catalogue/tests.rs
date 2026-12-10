use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use super::*;
use crate::ConfigError;
use crate::schema::edit::{COMMENTED, edit_text};
use crate::schema::settings::parse;

/// What `text` loads to: its first error, else the settings.
fn load_text(text: &str) -> Result<Settings, ConfigError> {
    let loaded = parse(Path::new("config.toml"), text, &Settings::default());
    match loaded.errors.into_iter().next() {
        Some(e) => Err(e),
        None => Ok(loaded.settings),
    }
}

/// Edits `entry` = `v` into an empty text with the pure edit, then loads it.
fn load_with(entry: &Entry, v: &SettingValue) -> Result<Settings, ConfigError> {
    let text = edit_text(Path::new("config.toml"), "", &[entry.edit(v)])?;
    load_text(&text)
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
        (Kind::Text { .. }, _) => str_value("_-"),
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

/// docs/user/settings.md, which the doc tests read.
const SETTINGS_DOC: &str = include_str!("../../../../../docs/user/settings.md");

/// A Default cell of docs/user/settings.md as a value. A cell starting `none`
/// is empty (the default font or profile); otherwise, without its backticks, a
/// quoted string is that string, `true` and `false` are booleans, and an
/// integer or a float is itself. Anything else is the cell's text.
fn doc_value(cell: &str) -> SettingValue {
    if cell.starts_with("none") {
        return str_value("");
    }
    let v = cell.trim_matches('`');
    if let Some(s) = v.strip_prefix('"').and_then(|v| v.strip_suffix('"')) {
        return str_value(s);
    }
    match v {
        "true" => SettingValue::Bool(true),
        "false" => SettingValue::Bool(false),
        _ => v
            .parse()
            .map(SettingValue::Int)
            .or_else(|_| v.parse().map(SettingValue::Float))
            .unwrap_or_else(|_| str_value(v)),
    }
}

#[test]
fn doc_values_by_form() {
    let cases = [
        ("`10000`", SettingValue::Int(10_000)),
        ("`14.0`", SettingValue::Float(14.0)),
        ("`true`", SettingValue::Bool(true)),
        ("`false`", SettingValue::Bool(false)),
        ("`\"tab\"`", str_value("tab")),
        ("`\"true\"`", str_value("true")),
        ("none (the first profile)", str_value("")),
        ("required", str_value("required")),
    ];
    for (cell, want) in cases {
        assert_eq!(doc_value(cell), want, "{cell}");
    }
}

#[test]
fn defaults_match_settings_default() {
    let doc = documented(SETTINGS_DOC);
    let d = Settings::default();
    for e in entries() {
        let row = &doc[e.key];
        assert_eq!(
            e.read(&d),
            doc_value(&row.default),
            "{}: the doc's Default is {:?}",
            e.key,
            row.default
        );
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
            Kind::Switch
            | Kind::Choice(_)
            | Kind::Font { .. }
            | Kind::Profile
            | Kind::Text { .. } => continue,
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
fn text_limits_match_the_loader() {
    let mut checked = 0;
    for e in entries() {
        let Kind::Text { max_bytes } = e.kind else {
            continue;
        };
        checked += 1;
        let longest = str_value(&"-".repeat(max_bytes));
        let s = load_with(e, &longest).unwrap_or_else(|err| panic!("{}: {err}", e.key));
        assert_eq!(e.read(&s), longest, "{} reads back", e.key);
        let over = str_value(&"-".repeat(max_bytes + 1));
        assert!(
            load_with(e, &over).is_err(),
            "{} over the limit loads",
            e.key
        );
    }
    assert!(checked > 0, "no text entry was checked");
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
    assert_eq!(values, crate::SCHEME_NAMES);
}

#[test]
fn writing_a_scheme_sets_its_colours() {
    let e = entry("colors.scheme").unwrap();
    let mut s = Settings::default();
    e.write(&mut s, &str_value("gruvbox-dark"));
    assert_eq!(s.colors, crate::scheme("gruvbox-dark").unwrap());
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
        let v = other_value(e, &load_text(COMMENTED).unwrap());
        let text = edit_text(Path::new("config.toml"), COMMENTED, &[e.edit(&v)])
            .unwrap_or_else(|err| panic!("{}: {err}", e.key));
        assert_keeps_the_fixture(e.key, &text);
        assert_eq!(e.read(&load_text(&text).unwrap()), v, "{}", e.key);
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

/// A documented setting's Default and Range cells, trimmed; both empty for a
/// table documented by its heading alone.
#[derive(Debug, Default, PartialEq)]
struct DocRow {
    default: String,
    range: String,
}

/// The settings docs/user/settings.md documents: each table row's backticked
/// first-column keys, qualified by the section's `[table]` heading, with the
/// row's Default and Range cells. A key that already has a `.` is qualified,
/// and the bare keys after it in its cell take its table; every key in a cell
/// shares the row's cells. A section with no table rows, or a `[[table]]`
/// list, contributes its table's own name with empty cells.
fn documented(doc: &str) -> BTreeMap<String, DocRow> {
    fn backticked(s: &str) -> impl Iterator<Item = &str> {
        s.split('`').skip(1).step_by(2)
    }
    let mut keys = BTreeMap::new();
    let mut section: Option<(String, bool)> = None;
    let mut rows = 0;
    let close = |section: &Option<(String, bool)>, rows, keys: &mut BTreeMap<String, DocRow>| {
        if let Some((table, list)) = section
            && (rows == 0 || *list)
        {
            keys.insert(table.clone(), DocRow::default());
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
        let cells: Vec<&str> = line.split('|').map(str::trim).collect();
        let cell = |i: usize| cells.get(i).copied().unwrap_or_default().to_owned();
        let row = || DocRow {
            default: cell(2),
            range: cell(3),
        };
        let mut table = section.as_ref().map(|(t, _)| t.clone());
        for key in backticked(cells[1]) {
            let key = match key.split_once('.') {
                Some((t, _)) => {
                    table = Some(t.to_owned());
                    key.to_owned()
                }
                None => match &table {
                    Some(t) => format!("{t}.{key}"),
                    None => key.to_owned(),
                },
            };
            keys.insert(key, row());
        }
    }
    close(&section, rows, &mut keys);
    keys
}

#[test]
fn every_documented_key_has_an_entry() {
    let documented: BTreeSet<String> = documented(SETTINGS_DOC).into_keys().collect();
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
        "profiles.split",
        "profiles.split",
        // Free text that must parse as a command template; the dialog does not edit it yet.
        "links.editor",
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
    let doc = "## Top level\n\n| Setting |\n|---|\n| `a` | x | r |\n\n## `[t]`\n\n| `b` | `c` |\n\n\
               ## `[u]` and `[v]`\n\n| `u.x`, `y` | z | s |\n| `v.w` | z |\n\n## `[k]`\n\nprose\n\n\
               ## `[[p]]`\n\n| Key |\n|---|\n| `n` | z |\n";
    let row = |default: &str, range: &str| DocRow {
        default: default.to_owned(),
        range: range.to_owned(),
    };
    let want: BTreeMap<String, DocRow> = [
        ("a", row("x", "r")),
        ("t.b", row("`c`", "")),
        ("u.x", row("z", "s")),
        ("u.y", row("z", "s")),
        ("v.w", row("z", "")),
        ("k", row("", "")),
        ("p", row("", "")),
        ("p.n", row("z", "")),
    ]
    .into_iter()
    .map(|(k, r)| (k.to_owned(), r))
    .collect();
    assert_eq!(documented(doc), want);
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
    // No setting needs a restart (spec, Constraints). The doc's Range cell
    // says which apply only to terminals (or shells) started after a change,
    // and which only to windows opened after one.
    const NEW_TERMINALS: &[&str] = &[
        "applies to terminals started after a change",
        "applies to shells started after a change",
    ];
    const NEW_WINDOWS: &str = "applies to windows opened after a change";
    let doc = documented(SETTINGS_DOC);
    let (mut new_terminals, mut new_windows) = (0, 0);
    for e in entries() {
        let range = doc[e.key].range.to_lowercase();
        let want = if NEW_TERMINALS.iter().any(|p| range.contains(p)) {
            new_terminals += 1;
            Applies::NewTerminals
        } else if range.contains(NEW_WINDOWS) {
            new_windows += 1;
            Applies::NewWindows
        } else {
            Applies::Now
        };
        assert_eq!(e.applies, want, "{}: the doc's Range is {range:?}", e.key);
    }
    assert!(new_terminals > 0, "the doc names no new-terminals setting");
    assert!(new_windows > 0, "the doc names no new-windows setting");
}

#[test]
fn the_gpu_power_preference_applies_to_new_windows() {
    let e = entry("gpu.power_preference").expect("gpu.power_preference has an entry");
    assert_eq!(e.applies, Applies::NewWindows);
    assert!(!e.previews, "the adapter is chosen when a window opens");
    let Kind::Choice(choices) = e.kind else {
        panic!("gpu.power_preference is a choice");
    };
    let values: Vec<_> = choices.iter().map(|(v, _)| *v).collect();
    assert_eq!(values, ["low", "high", "none"]);
    assert_eq!(e.read(&Settings::default()), str_value("low"));
    let hint = e.hint.unwrap_or_default();
    assert!(hint.contains("WGPU_POWER_PREF"), "{hint}");
}
