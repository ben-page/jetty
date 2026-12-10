//! The Help menu's content as plain data: the shortcut list and the About
//! lines. Pure: the dialogs that show them live in `app::help`.

use jetty_config::{Action, Chord, Profile};
use jetty_protocol::PROTO_VERSION;

use crate::menus::{chord_keys, chord_text};
use crate::palette::action_label;

/// The user guides' address (opened in the browser).
pub const USER_GUIDES_URL: &str = "https://github.com/ben-page/jetty/blob/main/docs/user/README.md";

/// Jetty's home, shown in the About dialog.
pub const REPOSITORY_URL: &str = "https://github.com/ben-page/jetty";

/// The keys of one shortcut row: a chord drawn as one box per key, or a
/// sentence of fixed keys.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ShortcutKeys {
    /// The keys in order, each drawn in a box.
    Chord(Vec<String>),
    /// A sentence of fixed keys, drawn as wrapped text.
    Prose(String),
}

/// Every shortcut as (what, keys): the actions that have a binding, in
/// [`Action::ALL`] order; then the profiles' shortcuts ("New Tab: name");
/// then the fixed keys of resize mode, the search bar and select mode.
#[must_use]
pub fn shortcut_rows(
    bindings: &[(Chord, Action)],
    profiles: &[Profile],
    profile_bindings: &[(Chord, usize)],
    alt_tap: bool,
) -> Vec<(String, ShortcutKeys)> {
    let mut rows: Vec<(String, ShortcutKeys)> = Action::ALL
        .iter()
        .filter_map(|&a| {
            let (chord, _) = bindings.iter().find(|(_, b)| *b == a)?;
            Some((
                action_label(a).to_owned(),
                ShortcutKeys::Chord(chord_keys(chord)),
            ))
        })
        .collect();
    for (i, p) in profiles.iter().enumerate() {
        if let Some((chord, _)) = profile_bindings.iter().find(|(_, j)| *j == i) {
            rows.push((
                format!("New Tab: {}", p.name),
                ShortcutKeys::Chord(chord_keys(chord)),
            ));
        }
    }
    // The chord that enters menu mode is the "Menu Mode" row above; the Alt
    // tap is the `[menus] alt_tap` setting.
    if alt_tap {
        rows.push((
            "Menu mode (Alt tap)".to_owned(),
            ShortcutKeys::Chord(vec!["Alt".to_owned()]),
        ));
    }
    rows.push((
        "Resize mode".to_owned(),
        ShortcutKeys::Prose(
            "Arrows move the pane's edge, Shift+Arrows move it further, Enter or Esc finishes"
                .to_owned(),
        ),
    ));
    // The search bar's own keys; the chord that opens it is the "Find" row.
    rows.push((
        "Find Next".to_owned(),
        ShortcutKeys::Chord(vec!["Enter".to_owned()]),
    ));
    rows.push((
        "Find Previous".to_owned(),
        ShortcutKeys::Chord(vec!["Shift".to_owned(), "Enter".to_owned()]),
    ));
    rows.push((
        "Search bar".to_owned(),
        ShortcutKeys::Prose("Type to search, Alt+R turns regex on or off, Esc closes".to_owned()),
    ));
    // Select mode's own keys; the chord that turns it on is the "Select
    // Mode" row. The copy and select mode chords act in the mode too.
    let mut keys = String::from(
        "Arrows move, Ctrl+Left/Right move by word, PgUp/PgDn a page, Home/End the row's ends; \
         Shift extends; Enter",
    );
    for (action, then) in [
        (Action::Copy, " copies; Esc"),
        (Action::SelectMode, " exits"),
    ] {
        if let Some((chord, _)) = bindings.iter().find(|(_, a)| *a == action) {
            keys.push_str(" or ");
            keys.push_str(&chord_text(chord));
        }
        keys.push_str(then);
    }
    rows.push(("In Select Mode".to_owned(), ShortcutKeys::Prose(keys)));
    rows
}

/// The About dialog's lines: the client version, the protocol version and
/// the license.
#[must_use]
pub fn about_lines() -> [String; 3] {
    [
        format!("Jetty {}", env!("CARGO_PKG_VERSION")),
        format!("Protocol {PROTO_VERSION}"),
        "MIT OR Apache-2.0".to_owned(),
    ]
}

#[cfg(test)]
mod tests {
    use jetty_config::{KeyOverrides, bindings, parse_chord};

    use super::ShortcutKeys::{Chord, Prose};
    use super::*;

    #[test]
    fn shortcut_rows_follow_bindings_and_profiles() {
        let mut keys = KeyOverrides::default();
        keys.0
            .insert("new_tab".to_owned(), "ctrl+shift+k".to_owned());
        let mut bound = bindings(&keys).unwrap();
        bound.retain(|(_, a)| *a != Action::ClosePane);
        let mut htop = Profile::default();
        htop.name = "Htop".to_owned();
        let profiles = [Profile::default(), htop];
        let pb = [(parse_chord("ctrl+alt+h").unwrap(), 1)];
        let rows = shortcut_rows(&bound, &profiles, &pb, true);
        let find = |what: &str| rows.iter().find(|(w, _)| w == what).map(|(_, k)| k);
        assert_eq!(
            find("New Tab"),
            Some(&Chord(vec!["Ctrl".into(), "Shift".into(), "K".into()]))
        );
        assert_eq!(find(action_label(Action::ClosePane)), None);
        assert_eq!(
            find("New Tab: Htop"),
            Some(&Chord(vec!["Ctrl".into(), "Alt".into(), "H".into()]))
        );
        assert_eq!(find("New Tab: "), None, "profile 0 has no shortcut");
        assert_eq!(
            find("Menu Mode"),
            Some(&Chord(vec!["Ctrl".into(), "Shift".into(), "Space".into()]))
        );
        assert_eq!(
            find("Menu mode (Alt tap)"),
            Some(&Chord(vec!["Alt".into()]))
        );
        assert!(find("Resize mode").is_some());
    }

    #[test]
    fn an_unbound_default_shows_no_shortcut() {
        let mut keys = KeyOverrides::default();
        keys.0.insert("new_tab".to_owned(), "None".to_owned());
        let bound = bindings(&keys).unwrap();
        let rows = shortcut_rows(&bound, &[], &[], true);
        assert!(rows.iter().all(|(w, _)| w != "New Tab"), "{rows:?}");
        assert!(rows.iter().any(|(w, _)| w == "New Window"));
    }

    #[test]
    fn search_bar_keys_are_listed() {
        let bound = bindings(&KeyOverrides::default()).unwrap();
        let rows = shortcut_rows(&bound, &[], &[], true);
        let find = |what: &str| rows.iter().find(|(w, _)| w == what).map(|(_, k)| k);
        assert_eq!(
            find("Find"),
            Some(&Chord(vec!["Ctrl".into(), "Shift".into(), "F".into()]))
        );
        assert_eq!(find("Find Next"), Some(&Chord(vec!["Enter".into()])));
        assert_eq!(
            find("Find Previous"),
            Some(&Chord(vec!["Shift".into(), "Enter".into()]))
        );
        assert!(
            matches!(find("Search bar"), Some(Prose(k)) if k.contains("Alt+R") && k.contains("Esc"))
        );
    }

    #[test]
    fn select_mode_keys_are_listed() {
        let mut keys = KeyOverrides::default();
        keys.0.insert("copy".to_owned(), "ctrl+alt+c".to_owned());
        let bound = bindings(&keys).unwrap();
        let rows = shortcut_rows(&bound, &[], &[], true);
        let find = |what: &str| rows.iter().find(|(w, _)| w == what).map(|(_, k)| k);
        assert_eq!(
            find("Select Mode"),
            Some(&Chord(vec!["Ctrl".into(), "Shift".into(), "M".into()]))
        );
        let Some(Prose(keys)) = find("In Select Mode") else {
            panic!("the mode's keys are prose");
        };
        for k in [
            "Arrows",
            "Ctrl+Left/Right",
            "PgUp/PgDn",
            "Home/End",
            "Shift",
            "Enter or Ctrl+Alt+C",
            "Esc or Ctrl+Shift+M",
        ] {
            assert!(keys.contains(k), "{k:?} in {keys:?}");
        }
    }

    #[test]
    fn alt_tap_row_is_absent_when_the_tap_is_off() {
        let bound = bindings(&KeyOverrides::default()).unwrap();
        let rows = shortcut_rows(&bound, &[], &[], false);
        assert!(rows.iter().all(|(w, _)| !w.contains("Alt tap")));
        assert!(rows.iter().any(|(w, _)| w == "Menu Mode"));
    }

    #[test]
    fn about_names_the_version() {
        let [version, proto, license] = about_lines();
        assert!(version.starts_with("Jetty 0."), "{version}");
        assert_eq!(version, format!("Jetty {}", env!("CARGO_PKG_VERSION")));
        assert_eq!(proto, "Protocol 20");
        assert_eq!(proto, format!("Protocol {PROTO_VERSION}"));
        assert_eq!(license, "MIT OR Apache-2.0");
    }
}
