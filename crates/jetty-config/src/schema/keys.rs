//! Key chords, actions and bindings.

use std::str::FromStr;

use crate::ConfigError;
use crate::schema::settings::KeyOverrides;

macro_rules! actions {
    ($($variant:ident => $name:literal, $doc:literal;)*) => {
        /// Something a key chord can trigger.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        #[non_exhaustive]
        pub enum Action {
            $(#[doc = $doc] $variant,)*
        }

        impl Action {
            /// Every action, in declaration order.
            pub const ALL: &'static [Action] = &[$(Action::$variant,)*];

            /// The `snake_case` name used in the config file.
            #[must_use]
            pub fn name(self) -> &'static str {
                match self { $(Action::$variant => $name,)* }
            }
        }

        impl FromStr for Action {
            type Err = ConfigError;
            fn from_str(s: &str) -> Result<Self, ConfigError> {
                match s {
                    $($name => Ok(Action::$variant),)*
                    _ => Err(ConfigError::Binding(format!("unknown action {s:?}"))),
                }
            }
        }
    };
}

actions! {
    NewTab => "new_tab", "Open a new tab.";
    NewWindow => "new_window", "Open a new window on a new workspace.";
    ClosePane => "close_pane", "Close the focused pane.";
    SplitRight => "split_right", "Split the focused pane side by side.";
    SplitDown => "split_down", "Split the focused pane top and bottom.";
    FocusLeft => "focus_left", "Focus the pane to the left.";
    FocusRight => "focus_right", "Focus the pane to the right.";
    FocusUp => "focus_up", "Focus the pane above.";
    FocusDown => "focus_down", "Focus the pane below.";
    NextTab => "next_tab", "Switch to the next tab.";
    PrevTab => "prev_tab", "Switch to the previous tab.";
    Copy => "copy", "Copy the selection.";
    Paste => "paste", "Paste the clipboard.";
    ScrollPageUp => "scroll_page_up", "Scroll one page up.";
    ScrollPageDown => "scroll_page_down", "Scroll one page down.";
    FontBigger => "font_bigger", "Increase the font size.";
    FontSmaller => "font_smaller", "Decrease the font size.";
    FontReset => "font_reset", "Reset the font size.";
    SelectAll => "select_all", "Select the whole terminal contents.";
    CommandPalette => "command_palette", "Open the command palette.";
    OpenSettings => "open_settings", "Open the settings.";
    ToggleScratch => "toggle_scratch", "Show or hide the scratch terminal.";
    PromoteScratch => "promote_scratch", "Promote the scratch terminal to a tab.";
    PromotePane => "promote_pane", "Turn the focused pane into a new tab (unbound by default).";
    MoveTabToNewWindow => "move_tab_to_new_window", "Move the current tab to a new window.";
    CloseWindow => "close_window", "Close this window.";
    QuitAll => "quit_all", "Quit Jetty, closing every window.";
    ResizeMode => "resize_mode", "Resize panes with the arrow keys.";
    ResizeLeft => "resize_left", "Move the focused pane's edge left.";
    ResizeRight => "resize_right", "Move the focused pane's edge right.";
    ResizeUp => "resize_up", "Move the focused pane's edge up.";
    ResizeDown => "resize_down", "Move the focused pane's edge down.";
    MenuMode => "menu_mode", "Drive the menu bar from the keyboard: letters pick menus and items.";
    CloseTab => "close_tab", "Close the active tab.";
    RenameTab => "rename_tab", "Rename the active tab.";
    ReopenClosed => "reopen_closed", "Reopen the most recently closed session.";
    GoToTab1 => "go_to_tab_1", "Go to tab 1.";
    GoToTab2 => "go_to_tab_2", "Go to tab 2.";
    GoToTab3 => "go_to_tab_3", "Go to tab 3.";
    GoToTab4 => "go_to_tab_4", "Go to tab 4.";
    GoToTab5 => "go_to_tab_5", "Go to tab 5.";
    GoToTab6 => "go_to_tab_6", "Go to tab 6.";
    GoToTab7 => "go_to_tab_7", "Go to tab 7.";
    GoToTab8 => "go_to_tab_8", "Go to tab 8.";
    GoToLastTab => "go_to_last_tab", "Go to the last tab.";
    MoveTabLeft => "move_tab_left", "Move the active tab one place left.";
    MoveTabRight => "move_tab_right", "Move the active tab one place right.";
    NewWorkspace => "new_workspace", "Start a new workspace (unbound by default).";
    RenameWorkspace => "rename_workspace", "Rename this window's workspace (unbound by default).";
    EndWorkspace => "end_workspace", "End this window's workspace (unbound by default).";
    ToggleActivityPanel => "toggle_activity_panel", "Show or hide the focused terminal's activity panel.";
    OpenOverview => "open_overview", "Open or close the Overview.";
    Find => "find", "Search the terminal's text and scrollback.";
    SelectMode => "select_mode", "Select and copy text with the keyboard.";
}

/// A key combination: modifiers plus one key name (lowercase, e.g. `"t"`, `"pageup"`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct Chord {
    /// Control held.
    pub ctrl: bool,
    /// Shift held.
    pub shift: bool,
    /// Alt held.
    pub alt: bool,
    /// Key name; one of the names accepted by [`parse_chord`].
    pub key: String,
}

const NAMED_KEYS: &[&str] = &[
    "plus",
    "minus",
    "comma",
    "equals",
    "tab",
    "pageup",
    "pagedown",
    "home",
    "end",
    "insert",
    "delete",
    "left",
    "right",
    "up",
    "down",
    "space",
    "enter",
    "escape",
    "backspace",
];

fn is_known_key(k: &str) -> bool {
    let mut chars = k.chars();
    let single = matches!((chars.next(), chars.next()), (Some(c), None) if c.is_ascii_lowercase() || c.is_ascii_digit());
    let function = k
        .strip_prefix('f')
        .and_then(|n| n.parse::<u8>().ok())
        .is_some_and(|n| (1..=12).contains(&n) && k == format!("f{n}"));
    single || function || NAMED_KEYS.contains(&k)
}

/// Parses a chord such as `"ctrl+shift+t"`.
///
/// Case-insensitive and modifier-order-insensitive. Modifiers are `ctrl`,
/// `shift`, `alt`. Keys: `a`-`z`, `0`-`9`, `f1`-`f12`, `plus`, `minus`,
/// `comma`, `equals`, `tab`, `pageup`, `pagedown`, `home`, `end`, `insert`, `delete`,
/// `left`, `right`, `up`, `down`, `space`, `enter`, `escape`, `backspace`.
/// Write the plus key as `"ctrl+plus"`; there is no literal `+` key.
///
/// # Errors
/// [`ConfigError::Binding`] for an empty or malformed chord, a repeated
/// modifier, an unknown key, or a missing/extra key.
pub fn parse_chord(s: &str) -> Result<Chord, ConfigError> {
    let bad = |why: &str| ConfigError::Binding(format!("invalid chord {s:?}: {why}"));
    let lower = s.trim().to_ascii_lowercase();
    let mut chord = Chord::default();
    let mut key: Option<&str> = None;
    for part in lower.split('+') {
        let part = part.trim();
        let flag = match part {
            "ctrl" => Some(&mut chord.ctrl),
            "shift" => Some(&mut chord.shift),
            "alt" => Some(&mut chord.alt),
            _ => None,
        };
        if let Some(flag) = flag {
            if *flag {
                return Err(bad("repeated modifier"));
            }
            *flag = true;
        } else if part.is_empty() {
            return Err(bad("empty part (write the plus key as \"plus\")"));
        } else if key.replace(part).is_some() {
            return Err(bad("more than one key"));
        }
    }
    let key = key.ok_or_else(|| bad("no key"))?;
    if !is_known_key(key) {
        return Err(bad(&format!("unknown key {key:?}")));
    }
    key.clone_into(&mut chord.key);
    Ok(chord)
}

fn chord(ctrl: bool, shift: bool, alt: bool, key: &str) -> Chord {
    Chord {
        ctrl,
        shift,
        alt,
        key: key.to_owned(),
    }
}

/// The built-in bindings. Panes use arrows throughout: Alt+arrow moves focus that
/// way and Alt+Shift+arrow splits that way (right or down).
#[must_use]
pub fn default_bindings() -> Vec<(Chord, Action)> {
    #[allow(clippy::enum_glob_use)] // local table; names are unambiguous
    use Action::*;
    vec![
        (chord(true, true, false, "t"), NewTab),
        (chord(true, true, false, "n"), NewWindow),
        (chord(true, true, false, "w"), ClosePane),
        (chord(false, true, true, "right"), SplitRight),
        (chord(false, true, true, "down"), SplitDown),
        (chord(false, false, true, "left"), FocusLeft),
        (chord(false, false, true, "right"), FocusRight),
        (chord(false, false, true, "up"), FocusUp),
        (chord(false, false, true, "down"), FocusDown),
        (chord(true, false, false, "tab"), NextTab),
        (chord(true, true, false, "tab"), PrevTab),
        (chord(true, true, false, "c"), Copy),
        (chord(true, true, false, "v"), Paste),
        (chord(false, true, false, "pageup"), ScrollPageUp),
        (chord(false, true, false, "pagedown"), ScrollPageDown),
        (chord(true, false, false, "plus"), FontBigger),
        (chord(true, false, false, "minus"), FontSmaller),
        (chord(true, false, false, "0"), FontReset),
        (chord(true, true, false, "a"), SelectAll),
        (chord(true, true, false, "p"), CommandPalette),
        (chord(false, false, false, "f12"), ToggleScratch),
        (chord(true, true, false, "r"), ResizeMode),
        (chord(true, true, false, "space"), MenuMode),
        (chord(true, false, true, "1"), GoToTab1),
        (chord(true, false, true, "2"), GoToTab2),
        (chord(true, false, true, "3"), GoToTab3),
        (chord(true, false, true, "4"), GoToTab4),
        (chord(true, false, true, "5"), GoToTab5),
        (chord(true, false, true, "6"), GoToTab6),
        (chord(true, false, true, "7"), GoToTab7),
        (chord(true, false, true, "8"), GoToTab8),
        (chord(true, false, true, "9"), GoToLastTab),
        (chord(true, true, false, "left"), MoveTabLeft),
        (chord(true, true, false, "right"), MoveTabRight),
        (chord(true, true, false, "y"), ToggleActivityPanel),
        (chord(true, true, false, "o"), OpenOverview),
        (chord(true, true, false, "f"), Find),
        (chord(true, true, false, "m"), SelectMode),
        (chord(true, false, false, "comma"), OpenSettings),
    ]
}

/// Rejects bare Ctrl+letter chords, which belong to the terminal program.
///
/// `what` names the setting being checked and prefixes the error.
///
/// # Errors
/// [`ConfigError::Binding`] when `chord` is Ctrl plus one lowercase letter and
/// nothing else.
pub(crate) fn check_reserved(chord: &Chord, what: &str) -> Result<(), ConfigError> {
    if chord.ctrl
        && !chord.shift
        && !chord.alt
        && chord.key.len() == 1
        && chord.key.as_bytes()[0].is_ascii_lowercase()
    {
        return Err(ConfigError::Binding(format!(
            "{what}: bare ctrl+letter is reserved for the terminal program"
        )));
    }
    Ok(())
}

/// Whether `chord` types or edits text unless Ctrl or Alt is held.
///
/// Function keys type nothing. With Shift, so do the navigation keys. Every
/// other key (letters, digits, punctuation, `space`, `enter`, `tab`,
/// `backspace`, `escape`, `delete`, and the navigation keys without Shift)
/// types or edits.
fn takes_typing(chord: &Chord) -> bool {
    if chord.ctrl || chord.alt {
        return false;
    }
    let key = chord.key.as_str();
    let function = key.len() > 1 && key.starts_with('f');
    let navigation = matches!(
        key,
        "pageup" | "pagedown" | "home" | "end" | "insert" | "left" | "right" | "up" | "down"
    );
    !(function || (chord.shift && navigation))
}

/// Rejects a chord that cannot be a binding: bare Ctrl+letter (the terminal
/// program's) and a chord whose key types or edits text without Ctrl or Alt.
///
/// `what` names the setting being checked and prefixes the error.
///
/// # Errors
/// [`ConfigError::Binding`] for either.
pub(crate) fn check_bindable(chord: &Chord, what: &str) -> Result<(), ConfigError> {
    check_reserved(chord, what)?;
    if takes_typing(chord) {
        return Err(ConfigError::Binding(format!(
            "{what}: a key that types needs ctrl or alt, or it would take the typing from the terminal"
        )));
    }
    Ok(())
}

/// One thing wrong with `[keys]`.
#[derive(Debug)]
pub(crate) struct BindingProblem {
    /// The override it is about: the action name as the file spells it.
    pub(crate) action: String,
    /// What is wrong, in words the user reads.
    pub(crate) message: String,
}

/// Every problem in `overrides`, in the order the table lists its actions,
/// then the clashes. Empty when the table resolves.
pub(crate) fn binding_problems(overrides: &KeyOverrides) -> Vec<BindingProblem> {
    resolve(overrides).1
}

fn is_none(text: &str) -> bool {
    text.trim().eq_ignore_ascii_case("none")
}

/// The bindings `overrides` give, and every problem. An override that fails
/// leaves its action's default in place.
fn resolve(overrides: &KeyOverrides) -> (Vec<(Chord, Action)>, Vec<BindingProblem>) {
    let mut problems = Vec::new();
    // Each valid override: Some(chord) rebinds, None unbinds.
    let mut changes: Vec<(&str, Action, Option<Chord>)> = Vec::new();
    for (name, text) in &overrides.0 {
        let mut fail = |message: String| {
            problems.push(BindingProblem {
                action: name.clone(),
                message,
            });
        };
        let action: Action = match name.parse() {
            Ok(a) => a,
            Err(e) => {
                fail(e.to_string());
                continue;
            }
        };
        if is_none(text) {
            changes.push((name, action, None));
            continue;
        }
        let what = format!("{name} = {text:?}");
        match parse_chord(text).and_then(|c| check_bindable(&c, &what).map(|()| c)) {
            Ok(c) => changes.push((name, action, Some(c))),
            Err(e) => fail(e.to_string()),
        }
    }
    let mut out = Vec::new();
    for (chord, action) in default_bindings() {
        match changes.iter().find(|(_, a, _)| *a == action) {
            None => out.push((chord, action)),
            Some((_, _, Some(c))) => out.push((c.clone(), action)),
            Some((_, _, None)) => {}
        }
    }
    for (_, action, chord) in &changes {
        if let Some(c) = chord
            && !out.iter().any(|(_, a)| a == action)
        {
            out.push((c.clone(), *action));
        }
    }
    // A clash is reported once at each overridden action on the chord.
    for (i, (c, a)) in out.iter().enumerate() {
        let Some((name, _, _)) = changes.iter().find(|(_, x, _)| x == a) else {
            continue;
        };
        let others: Vec<&str> = out
            .iter()
            .enumerate()
            .filter(|(j, (o, _))| *j != i && o == c)
            .map(|(_, (_, x))| x.name())
            .collect();
        if !others.is_empty() {
            problems.push(BindingProblem {
                action: (*name).to_owned(),
                message: format!(
                    "{} and {} are bound to the same chord",
                    a.name(),
                    others.join(" and ")
                ),
            });
        }
    }
    (out, problems)
}

/// Applies `overrides` to the defaults: an override replaces that action's
/// chord, and `"none"` removes it.
///
/// # Errors
/// [`ConfigError::Binding`] for the first problem: an unknown action, an
/// unparsable chord, a bare Ctrl+letter chord (reserved for the terminal
/// program), a chord that types without Ctrl or Alt, or two actions bound to
/// the same chord.
pub fn bindings(overrides: &KeyOverrides) -> Result<Vec<(Chord, Action)>, ConfigError> {
    let (out, problems) = resolve(overrides);
    match problems.into_iter().next() {
        Some(p) => Err(ConfigError::Binding(p.message)),
        None => Ok(out),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ov(pairs: &[(&str, &str)]) -> KeyOverrides {
        let mut o = KeyOverrides::default();
        for (k, v) in pairs {
            o.0.insert((*k).to_owned(), (*v).to_owned());
        }
        o
    }

    #[test]
    fn comma_is_a_chord_key() {
        let c = parse_chord("ctrl+comma").expect("valid chord");
        assert!(c.ctrl && !c.shift && !c.alt);
        assert_eq!(c.key, "comma");
        let uses = default_bindings().iter().filter(|(b, _)| *b == c).count();
        assert_eq!(uses, 1);
    }

    #[test]
    fn default_bindings_match_spec() {
        let table = [
            ("ctrl+shift+t", Action::NewTab),
            ("ctrl+shift+n", Action::NewWindow),
            ("ctrl+shift+w", Action::ClosePane),
            ("alt+shift+right", Action::SplitRight),
            ("alt+shift+down", Action::SplitDown),
            ("alt+left", Action::FocusLeft),
            ("alt+right", Action::FocusRight),
            ("alt+up", Action::FocusUp),
            ("alt+down", Action::FocusDown),
            ("ctrl+tab", Action::NextTab),
            ("ctrl+shift+tab", Action::PrevTab),
            ("ctrl+shift+c", Action::Copy),
            ("ctrl+shift+v", Action::Paste),
            ("shift+pageup", Action::ScrollPageUp),
            ("shift+pagedown", Action::ScrollPageDown),
            ("ctrl+plus", Action::FontBigger),
            ("ctrl+minus", Action::FontSmaller),
            ("ctrl+0", Action::FontReset),
            ("ctrl+shift+a", Action::SelectAll),
            ("ctrl+shift+p", Action::CommandPalette),
            ("f12", Action::ToggleScratch),
            ("ctrl+shift+r", Action::ResizeMode),
            ("ctrl+shift+space", Action::MenuMode),
            ("ctrl+alt+1", Action::GoToTab1),
            ("ctrl+alt+2", Action::GoToTab2),
            ("ctrl+alt+3", Action::GoToTab3),
            ("ctrl+alt+4", Action::GoToTab4),
            ("ctrl+alt+5", Action::GoToTab5),
            ("ctrl+alt+6", Action::GoToTab6),
            ("ctrl+alt+7", Action::GoToTab7),
            ("ctrl+alt+8", Action::GoToTab8),
            ("ctrl+alt+9", Action::GoToLastTab),
            ("ctrl+shift+left", Action::MoveTabLeft),
            ("ctrl+shift+right", Action::MoveTabRight),
            ("ctrl+shift+y", Action::ToggleActivityPanel),
            ("ctrl+shift+o", Action::OpenOverview),
            ("ctrl+shift+f", Action::Find),
            ("ctrl+shift+m", Action::SelectMode),
            ("ctrl+comma", Action::OpenSettings),
        ];
        let expected: Vec<_> = table
            .iter()
            .map(|(c, a)| (parse_chord(c).unwrap(), *a))
            .collect();
        assert_eq!(default_bindings(), expected);
        assert_eq!(bindings(&KeyOverrides::default()).unwrap(), expected);
        assert_eq!(Action::ALL.len(), 54);
        for a in Action::ALL {
            assert_eq!(a.name().parse::<Action>().unwrap(), *a);
        }
    }

    #[test]
    fn tab_actions_do_not_clash_with_reserved_or_existing_chords() {
        assert!(bindings(&KeyOverrides::default()).is_ok());
        let defaults = default_bindings();
        for (i, (c, _)) in defaults.iter().enumerate() {
            assert!(check_reserved(c, "default").is_ok(), "{c:?}");
            assert!(!defaults[..i].iter().any(|(o, _)| o == c), "{c:?} repeats");
        }
    }

    #[test]
    fn promote_pane_parses_and_is_unbound_by_default() {
        assert!(
            "promote_pane"
                .parse::<Action>()
                .is_ok_and(|a| a == Action::PromotePane)
        );
        assert!(
            !default_bindings()
                .iter()
                .any(|(_, a)| *a == Action::PromotePane)
        );
    }

    #[test]
    fn f10_is_unbound_by_default_and_bindable() {
        // No default uses F1 to F11 (TUI programs use them); F12 stays on
        // the scratch terminal.
        for (chord, action) in default_bindings() {
            let f = chord
                .key
                .strip_prefix('f')
                .and_then(|n| n.parse::<u8>().ok());
            assert!(
                f.is_none_or(|n| n == 12),
                "{} uses {}",
                action.name(),
                chord.key
            );
        }
        let b = bindings(&ov(&[("menu_mode", "f10")])).unwrap();
        assert!(b.contains(&(parse_chord("f10").unwrap(), Action::MenuMode)));
        assert!(
            !b.iter()
                .any(|(c, _)| *c == parse_chord("ctrl+shift+space").unwrap())
        );
    }

    #[test]
    fn toggle_activity_panel_has_default_chord() {
        assert_eq!(Action::ToggleActivityPanel.name(), "toggle_activity_panel");
        assert_eq!(
            "toggle_activity_panel".parse::<Action>().unwrap(),
            Action::ToggleActivityPanel
        );
        let chord = parse_chord("ctrl+shift+y").unwrap();
        assert!(default_bindings().contains(&(chord.clone(), Action::ToggleActivityPanel)));
        // The only default on that chord, so it resolves without a conflict.
        let b = bindings(&KeyOverrides::default()).unwrap();
        assert_eq!(b.iter().filter(|(c, _)| *c == chord).count(), 1);
        let moved = bindings(&ov(&[("toggle_activity_panel", "ctrl+alt+y")])).unwrap();
        assert!(moved.contains(&(
            parse_chord("ctrl+alt+y").unwrap(),
            Action::ToggleActivityPanel
        )));
        assert!(!moved.iter().any(|(c, _)| *c == chord));
    }

    #[test]
    fn chord_parsing_is_flexible_and_strict() {
        assert_eq!(
            parse_chord("Shift+Ctrl+T").unwrap(),
            parse_chord("ctrl+shift+t").unwrap()
        );
        for bad in [
            "",
            "ctrl",
            "ctrl++",
            "ctrl+a+b",
            "ctrl+ctrl+a",
            "ctrl+f13",
            "ctrl+é",
            "ctrl+f01",
        ] {
            assert!(parse_chord(bad).is_err(), "{bad:?}");
        }
        assert!(parse_chord("alt+f12").is_ok());
    }

    #[test]
    fn bare_ctrl_letter_override_rejected() {
        assert!(bindings(&ov(&[("new_tab", "ctrl+t")])).is_err());
        assert!(bindings(&ov(&[("new_tab", "Ctrl+T")])).is_err());
        assert!(bindings(&ov(&[("new_tab", "ctrl+alt+t")])).is_ok());
    }

    #[test]
    fn override_replaces_and_conflicts_rejected() {
        let b = bindings(&ov(&[("new_tab", "ctrl+shift+k")])).unwrap();
        assert_eq!(b.len(), 39);
        assert!(b.contains(&(parse_chord("ctrl+shift+k").unwrap(), Action::NewTab)));
        assert!(
            !b.iter()
                .any(|(c, _)| *c == parse_chord("ctrl+shift+t").unwrap())
        );
        assert!(bindings(&ov(&[("new_tab", "ctrl+shift+w")])).is_err());
        assert!(bindings(&ov(&[("new_tab", "ctrl+shift+n")])).is_err());
        assert!(bindings(&ov(&[("nope", "ctrl+shift+n")])).is_err());
        assert!(bindings(&ov(&[("new_tab", "ctrl+shift+bogus")])).is_err());
    }

    #[test]
    fn unbound_actions_can_be_bound() {
        let b = bindings(&ov(&[("move_tab_to_new_window", "ctrl+shift+l")])).unwrap();
        assert!(b.contains(&(
            parse_chord("ctrl+shift+l").unwrap(),
            Action::MoveTabToNewWindow
        )));
        assert!(bindings(&ov(&[("toggle_scratch", "ctrl+shift+t")])).is_err());
    }

    #[test]
    fn workspace_actions_parse_by_name_and_ship_unbound() {
        assert_eq!(
            "new_workspace".parse::<Action>().unwrap(),
            Action::NewWorkspace
        );
        assert_eq!(
            "rename_workspace".parse::<Action>().unwrap(),
            Action::RenameWorkspace
        );
        for a in [Action::NewWorkspace, Action::RenameWorkspace] {
            assert!(!default_bindings().iter().any(|(_, b)| *b == a), "{a:?}");
        }
        let b = bindings(&ov(&[("rename_workspace", "ctrl+alt+r")])).unwrap();
        assert!(b.contains(&(parse_chord("ctrl+alt+r").unwrap(), Action::RenameWorkspace)));
    }

    #[test]
    fn end_workspace_action_parses_and_is_unbound() {
        assert_eq!(
            "end_workspace".parse::<Action>().unwrap(),
            Action::EndWorkspace
        );
        assert!(
            !default_bindings()
                .iter()
                .any(|(_, b)| *b == Action::EndWorkspace)
        );
        let b = bindings(&ov(&[("end_workspace", "ctrl+alt+e")])).unwrap();
        assert!(b.contains(&(parse_chord("ctrl+alt+e").unwrap(), Action::EndWorkspace)));
    }

    #[test]
    fn direct_resize_actions_are_bindable() {
        let b = bindings(&ov(&[("resize_left", "ctrl+alt+shift+left")])).unwrap();
        assert!(b.contains(&(
            parse_chord("ctrl+alt+shift+left").unwrap(),
            Action::ResizeLeft
        )));
    }

    #[test]
    fn open_overview_is_bound_to_ctrl_shift_o() {
        assert_eq!(
            "open_overview".parse::<Action>().unwrap(),
            Action::OpenOverview
        );
        assert_eq!(Action::OpenOverview.name(), "open_overview");
        assert!(
            default_bindings()
                .contains(&(parse_chord("ctrl+shift+o").unwrap(), Action::OpenOverview))
        );
    }

    #[test]
    fn typing_chords_are_refused() {
        for bad in [
            "t",
            "shift+a",
            "enter",
            "shift+enter",
            "space",
            "tab",
            "1",
            "comma",
            "left",
            "delete",
            "shift+delete",
            "plus",
            "shift+tab",
            "escape",
            "backspace",
            "home",
        ] {
            assert!(bindings(&ov(&[("new_tab", bad)])).is_err(), "{bad:?}");
        }
        for good in [
            "f5",
            "shift+f5",
            "shift+pageup",
            "shift+insert",
            "alt+t",
            "ctrl+shift+t",
            "shift+left",
            "alt+enter",
            "ctrl+enter",
            "alt+shift+delete",
        ] {
            assert!(
                check_bindable(&parse_chord(good).unwrap(), good).is_ok(),
                "{good:?}"
            );
        }
    }

    #[test]
    fn every_named_key_is_classified() {
        // (key, whether Shift+key types or edits text); bare, every key does.
        const EXPECTED: &[(&str, bool)] = &[
            ("plus", true),
            ("minus", true),
            ("comma", true),
            ("equals", true),
            ("tab", true),
            ("pageup", false),
            ("pagedown", false),
            ("home", false),
            ("end", false),
            ("insert", false),
            ("delete", true),
            ("left", false),
            ("right", false),
            ("up", false),
            ("down", false),
            ("space", true),
            ("enter", true),
            ("escape", true),
            ("backspace", true),
        ];
        let listed: Vec<&str> = EXPECTED.iter().map(|(k, _)| *k).collect();
        assert_eq!(listed, NAMED_KEYS, "a new named key needs a row here");
        for (k, shifted_types) in EXPECTED {
            assert!(takes_typing(&chord(false, false, false, k)), "bare {k}");
            assert_eq!(
                takes_typing(&chord(false, true, false, k)),
                *shifted_types,
                "shift+{k}"
            );
            assert!(!takes_typing(&chord(true, false, false, k)), "ctrl+{k}");
            assert!(!takes_typing(&chord(false, false, true, k)), "alt+{k}");
        }
    }

    #[test]
    fn none_unbinds_a_default() {
        let b = bindings(&ov(&[("new_tab", "none")])).unwrap();
        assert_eq!(b.len(), 38);
        assert!(!b.iter().any(|(_, a)| *a == Action::NewTab));
        // Capitals, and an action that ships unbound.
        assert!(bindings(&ov(&[("copy", "None")])).is_ok());
        assert!(bindings(&ov(&[("promote_pane", "NONE")])).is_ok());
        // The freed chord goes to an action that sorts before the unbound one
        // ("close_pane" < "new_tab") and to one that sorts after ("paste").
        for taker in ["close_pane", "paste"] {
            let b = bindings(&ov(&[("new_tab", "none"), (taker, "ctrl+shift+t")])).unwrap();
            let t = parse_chord("ctrl+shift+t").unwrap();
            assert_eq!(b.iter().filter(|(c, _)| *c == t).count(), 1, "{taker}");
        }
        // Without "none" the same table clashes.
        assert!(bindings(&ov(&[("paste", "ctrl+shift+t")])).is_err());
        // "none" is not a key.
        assert!(parse_chord("none").is_err());
        assert!(parse_chord("ctrl+none").is_err());
    }

    #[test]
    fn every_binding_problem_is_reported() {
        // Relies on two default chords: `new_tab` is Ctrl+Shift+T and
        // `new_window` is Ctrl+Shift+N, so `new_tab = "ctrl+shift+n"` clashes
        // with `new_window`; `paste` is Ctrl+Shift+V, so `copy = "ctrl+shift+v"`
        // clashes with it.
        let o = ov(&[
            ("bogus", "ctrl+shift+k"),
            ("close_pane", "ctrl+shift+bogus"),
            ("new_tab", "ctrl+shift+n"),
            ("copy", "ctrl+shift+v"),
        ]);
        let p = binding_problems(&o);
        let at = |name: &str| p.iter().filter(|x| x.action == name).count();
        assert_eq!(p.len(), 4, "{p:?}");
        assert_eq!(at("bogus"), 1);
        assert_eq!(at("close_pane"), 1);
        assert_eq!(at("new_tab"), 1);
        assert_eq!(at("copy"), 1);
        // Three overridden actions on one chord: one problem at each.
        let o = ov(&[
            ("new_tab", "ctrl+alt+k"),
            ("copy", "ctrl+alt+k"),
            ("paste", "ctrl+alt+k"),
        ]);
        let p = binding_problems(&o);
        assert_eq!(p.len(), 3, "{p:?}");
        assert!(bindings(&o).is_err());
    }

    #[test]
    fn a_failed_override_keeps_its_default_chord() {
        // Pins today's behaviour, noise included: `new_tab = "ctrl+"` fails
        // and `new_tab` keeps its default Ctrl+Shift+T, so `copy` on that
        // chord also reports a clash, naming `new_tab`, though the file never
        // gave `new_tab` that chord.
        let p = binding_problems(&ov(&[("new_tab", "ctrl+"), ("copy", "ctrl+shift+t")]));
        assert_eq!(p.len(), 2, "{p:?}");
        assert_eq!(p[0].action, "new_tab");
        assert_eq!(p[1].action, "copy");
        assert!(p[1].message.contains("new_tab"), "{p:?}");
    }

    #[test]
    fn every_shipped_binding_and_shortcut_is_bindable() {
        let defaults = default_bindings();
        assert_eq!(defaults.len(), 39);
        for (c, a) in &defaults {
            assert!(check_bindable(c, a.name()).is_ok(), "{}: {c:?}", a.name());
        }
        let profiles = crate::schema::profiles::default_profiles();
        for p in &profiles {
            if let Some(text) = &p.shortcut {
                let c = parse_chord(text).unwrap();
                assert!(check_bindable(&c, &p.name).is_ok(), "{}: {text}", p.name);
            }
        }
        assert!(crate::schema::profiles::profile_bindings(&profiles, &defaults).is_ok());
    }
}
