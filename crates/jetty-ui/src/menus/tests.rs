//! Tests for the menu bar's entries and the chord labels.

use super::*;
use jetty_config::{default_bindings, default_profiles, parse_chord};
use std::fmt::Write as _;

/// The window state the menu tests share: default bindings, two
/// profiles (the second with a shortcut), two closed sessions, a
/// focused terminal, a selection, two tabs and a scratch terminal.
struct Fixture {
    bindings: Vec<(Chord, Action)>,
    profiles: Vec<Profile>,
    profile_bindings: Vec<(Chord, usize)>,
    closed: Vec<SessionView>,
}

fn term() -> TerminalId {
    TerminalId::from(1)
}

fn closed_session(id: u64, title: &str, cwd: Option<&str>) -> SessionView {
    let mut s = SessionView::default();
    s.id = SessionId::from(id);
    s.title = title.to_owned();
    s.cwd = cwd.map(str::to_owned);
    s
}

fn fixture() -> Fixture {
    Fixture {
        bindings: default_bindings(),
        profiles: default_profiles(),
        profile_bindings: vec![(parse_chord("ctrl+shift+l").unwrap(), 1)],
        closed: vec![
            closed_session(7, "vim", Some("/tmp")),
            closed_session(8, "htop", None),
        ],
    }
}

fn full(f: &Fixture) -> MenuContext<'_> {
    MenuContext {
        focused: Some(term()),
        key_target: Some(term()),
        closed: &f.closed,
        tab_style: TabStyle::Wrap,
        has_selection: true,
        active_tab: Some(0),
        tab_count: 2,
        has_scratch: true,
        bindings: &f.bindings,
        profiles: &f.profiles,
        profile_bindings: &f.profile_bindings,
    }
}

/// No terminal, no selection, one tab, no scratch terminal, nothing
/// closed, the Scroll tab style.
fn bare(f: &Fixture) -> MenuContext<'_> {
    MenuContext {
        focused: None,
        key_target: None,
        closed: &[],
        tab_style: TabStyle::Scroll,
        has_selection: false,
        tab_count: 1,
        has_scratch: false,
        ..full(f)
    }
}

fn top(title: &str) -> &'static TopMenu {
    TOP_MENUS.iter().find(|m| m.title == title).unwrap()
}

/// Every entry of `entries`, submenus' entries included.
fn flat(entries: &[Entry]) -> Vec<&Entry> {
    let mut out = Vec::new();
    for e in entries {
        out.push(e);
        if let EntryKind::Submenu(sub) = &e.kind {
            out.extend(flat(sub));
        }
    }
    out
}

fn command_of(e: &Entry) -> Option<Command> {
    match e.kind {
        EntryKind::Command { command, .. } | EntryKind::Radio { command, .. } => Some(command),
        _ => None,
    }
}

/// The top menu and the entry that runs `command`, if any menu has it.
fn find(cx: &MenuContext<'_>, command: Command) -> Option<(&'static str, Entry)> {
    TOP_MENUS.iter().find_map(|m| {
        let entries = menu_entries(m, cx);
        flat(&entries)
            .into_iter()
            .find(|e| command_of(e) == Some(command))
            .map(|e| (m.title, e.clone()))
    })
}

fn enabled(e: &Entry) -> bool {
    match e.kind {
        EntryKind::Command { enabled, .. } => enabled,
        _ => true,
    }
}

fn check_levels(entries: &[Entry], path: &str) {
    let mut seen = Vec::new();
    for e in entries {
        if command_of(e).is_some() || matches!(e.kind, EntryKind::Submenu(_)) {
            let letter = e
                .letter
                .unwrap_or_else(|| panic!("{path} › {} has no letter", e.label));
            assert!(
                letter.is_ascii_lowercase() || letter.is_ascii_digit(),
                "{path} › {}: {letter:?}",
                e.label
            );
            assert!(
                !seen.contains(&letter),
                "{path} › {} repeats {letter:?}",
                e.label
            );
            seen.push(letter);
        }
        if let EntryKind::Submenu(sub) = &e.kind {
            check_levels(sub, &format!("{path} › {}", e.label));
        }
    }
}

#[test]
fn every_command_in_every_menu_has_a_unique_letter() {
    let f = fixture();
    for cx in [full(&f), bare(&f)] {
        for m in TOP_MENUS {
            check_levels(&menu_entries(m, &cx), m.title);
        }
    }
}

#[test]
fn every_top_menu_has_entries() {
    let f = fixture();
    for m in TOP_MENUS {
        assert!(
            !menu_entries(m, &full(&f)).is_empty(),
            "{} is empty",
            m.title
        );
    }
}

#[test]
fn top_letters_are_unique() {
    let titles: Vec<&str> = TOP_MENUS.iter().map(|m| m.title).collect();
    assert_eq!(titles, ["Terminal", "Tab", "Workspace", "Window", "View"]);
    let letters: Vec<char> = TOP_MENUS.iter().map(|m| m.letter).collect();
    assert_eq!(letters, ['t', 'a', 'w', 'n', 'v']);
    for (i, a) in letters.iter().enumerate() {
        assert!(a.is_ascii_lowercase());
        assert!(!letters[i + 1..].contains(a), "{a:?} repeats");
    }
}

/// Every item the File, Edit, View and Window menus offered at a7174c9,
/// with its label and enabled rule.
#[test]
fn every_old_item_is_still_in_the_menus() {
    let t = term();
    let f = fixture();
    let cx = full(&f);
    let old = [
        ("New Tab", Command::NewTab, true),
        (">_  Shell", Command::NewTabWith(0), true),
        ("*  Claude Code here", Command::NewTabWith(1), true),
        ("New Window", Command::NewWindow, true),
        ("Split Right", Command::Split(t, SplitDir::Right), true),
        ("Split Down", Command::Split(t, SplitDir::Down), true),
        (
            "vim — /tmp",
            Command::ReopenClosed(SessionId::from(7)),
            true,
        ),
        ("htop", Command::ReopenClosed(SessionId::from(8)), true),
        ("Close Pane", Command::CloseTerminal(t), true),
        ("Close Window", Command::CloseWindow, true),
        ("Quit and End Everything", Command::QuitAll, true),
        ("Copy", Command::Copy, true),
        ("Paste", Command::Paste(t), true),
        ("Select All", Command::SelectAll(t), true),
        ("Command Palette…", Command::OpenPalette, true),
        ("Scratch Terminal", Command::ToggleScratch, true),
        ("Resize Panes", Command::ResizeMode, true),
        ("Font Bigger", Command::FontBigger, true),
        ("Font Smaller", Command::FontSmaller, true),
        ("Font Reset", Command::FontReset, true),
        ("Wrap", Command::SetTabStyle(TabStyle::Wrap), true),
        ("Scroll", Command::SetTabStyle(TabStyle::Scroll), true),
        (
            "Move Tab to New Window",
            Command::MoveTabToNewWindow(0),
            true,
        ),
        ("Promote Scratch to Tab", Command::PromoteScratch, true),
    ];
    for (label, command, on) in old {
        let (_, e) = find(&cx, command).unwrap_or_else(|| panic!("{label} is missing"));
        assert_eq!(e.label, label);
        assert_eq!(enabled(&e), on, "{label}");
    }
    let (_, wrap) = find(&cx, Command::SetTabStyle(TabStyle::Wrap)).unwrap();
    assert!(matches!(wrap.kind, EntryKind::Radio { selected: true, .. }));

    // The same items in the bare state: what needs a terminal is gone,
    // what cannot act is disabled, as before.
    let cx = bare(&f);
    for gone in [
        Command::Split(t, SplitDir::Right),
        Command::Split(t, SplitDir::Down),
        Command::CloseTerminal(t),
        Command::Paste(t),
        Command::SelectAll(t),
    ] {
        assert!(find(&cx, gone).is_none(), "{gone:?} is shown");
    }
    for (command, on) in [
        (Command::Copy, false),
        (Command::ResizeMode, false),
        (Command::MoveTabToNewWindow(0), false),
        (Command::PromoteScratch, false),
        (Command::NewTab, true),
        (Command::CloseWindow, true),
    ] {
        let (_, e) = find(&cx, command).unwrap();
        assert_eq!(enabled(&e), on, "{command:?}");
    }
    let (_, scroll) = find(&cx, Command::SetTabStyle(TabStyle::Scroll)).unwrap();
    assert!(matches!(
        scroll.kind,
        EntryKind::Radio { selected: true, .. }
    ));
    let tab = menu_entries(top("Tab"), &cx);
    let closed = tab.iter().find(|e| e.label == "Recently Closed").unwrap();
    let EntryKind::Submenu(sub) = &closed.kind else {
        panic!("Recently Closed is not a submenu");
    };
    assert_eq!(sub.as_slice(), [Entry::note("Nothing closed yet")]);
}

#[test]
fn tab_entries_act_on_the_active_tab() {
    let f = fixture();
    let cx = MenuContext {
        active_tab: Some(1),
        ..full(&f)
    };
    for (label, command) in [
        ("Rename Tab…", Command::RenameTab(1)),
        ("Close Other Tabs", Command::CloseOtherTabs(1)),
        ("Move Tab to New Window", Command::MoveTabToNewWindow(1)),
    ] {
        let (menu, e) = find(&cx, command).unwrap_or_else(|| panic!("{label} is missing"));
        assert_eq!((menu, e.label.as_str()), ("Tab", label));
        assert!(enabled(&e));
    }
    // One tab: nothing else to close or move away.
    let cx = MenuContext {
        tab_count: 1,
        ..full(&f)
    };
    assert!(!enabled(&find(&cx, Command::CloseOtherTabs(0)).unwrap().1));
    assert!(enabled(&find(&cx, Command::RenameTab(0)).unwrap().1));
    // No active tab: no tab to act on.
    let cx = MenuContext {
        active_tab: None,
        ..full(&f)
    };
    assert!(find(&cx, Command::RenameTab(0)).is_none());
    assert!(find(&cx, Command::CloseOtherTabs(0)).is_none());
}

#[test]
fn items_sit_in_their_noun_menus() {
    let t = term();
    let f = fixture();
    let cx = full(&f);
    for (menu, command) in [
        ("Terminal", Command::Copy),
        ("Terminal", Command::Paste(t)),
        ("Terminal", Command::SelectAll(t)),
        ("Terminal", Command::Split(t, SplitDir::Right)),
        ("Terminal", Command::Split(t, SplitDir::Down)),
        ("Terminal", Command::ResizeMode),
        ("Terminal", Command::CloseTerminal(t)),
        ("Tab", Command::NewTab),
        ("Tab", Command::NewTabWith(0)),
        ("Tab", Command::RenameTab(0)),
        ("Tab", Command::CloseOtherTabs(0)),
        ("Tab", Command::MoveTabToNewWindow(0)),
        ("Tab", Command::ReopenClosed(SessionId::from(7))),
        ("Workspace", Command::ToggleScratch),
        ("Workspace", Command::PromoteScratch),
        ("Window", Command::NewWindow),
        ("Window", Command::CloseWindow),
        ("Window", Command::QuitAll),
        ("View", Command::OpenPalette),
        ("View", Command::FontBigger),
        ("View", Command::FontSmaller),
        ("View", Command::FontReset),
        ("View", Command::SetTabStyle(TabStyle::Wrap)),
    ] {
        let (found, _) = find(&cx, command).unwrap_or_else(|| panic!("{command:?} is missing"));
        assert_eq!(found, menu, "{command:?}");
    }
}

fn render(out: &mut String, entries: &[Entry], depth: usize) {
    let pad = "  ".repeat(depth + 1);
    for e in entries {
        let letter = e.letter.unwrap_or('-');
        match &e.kind {
            EntryKind::Separator => writeln!(out, "{pad}---").unwrap(),
            EntryKind::Note => writeln!(out, "{pad}{letter} {} (note)", e.label).unwrap(),
            EntryKind::Submenu(sub) => {
                writeln!(out, "{pad}{letter} {} ›", e.label).unwrap();
                render(out, sub, depth + 1);
            }
            EntryKind::Command { enabled, .. } => {
                write!(out, "{pad}{letter} {}", e.label).unwrap();
                if let Some(s) = &e.shortcut {
                    write!(out, " [{s}]").unwrap();
                }
                if !enabled {
                    out.push_str(" (disabled)");
                }
                out.push('\n');
            }
            EntryKind::Radio { selected, .. } => {
                let mark = if *selected { " (selected)" } else { "" };
                writeln!(out, "{pad}{letter} {}{mark}", e.label).unwrap();
            }
        }
    }
}

#[test]
fn built_in_letters_are_pinned() {
    let f = fixture();
    let cx = full(&f);
    let mut out = String::new();
    for m in TOP_MENUS {
        writeln!(out, "{} ({})", m.title, m.letter).unwrap();
        render(&mut out, &menu_entries(m, &cx), 0);
    }
    insta::assert_snapshot!(out);
}

#[test]
fn profiles_and_closed_sessions_use_list_keys() {
    let f = fixture();
    let tab = menu_entries(top("Tab"), &full(&f));
    let sub = |label: &str| -> Vec<Entry> {
        let e = tab.iter().find(|e| e.label == label).unwrap();
        let EntryKind::Submenu(sub) = &e.kind else {
            panic!("{label} is not a submenu");
        };
        sub.clone()
    };
    for label in ["New Tab with Profile", "Recently Closed"] {
        let sub = sub(label);
        let keys: Vec<_> = sub.iter().map(|e| (e.key, e.letter)).collect();
        assert_eq!(
            keys,
            [(Some('1'), Some('1')), (Some('2'), Some('2'))],
            "{label}"
        );
    }
    let profiles = sub("New Tab with Profile");
    assert_eq!(profiles[0].shortcut, None);
    assert_eq!(profiles[1].shortcut.as_deref(), Some("Ctrl+Shift+L"));
}

#[test]
fn chord_labels_read_like_shortcuts() {
    let b = default_bindings();
    assert_eq!(
        chord_label(&b, Action::NewTab).as_deref(),
        Some("Ctrl+Shift+T")
    );
    assert_eq!(
        chord_label(&b, Action::SplitRight).as_deref(),
        Some("Alt+Shift+Right")
    );
    assert_eq!(
        chord_label(&b, Action::ScrollPageUp).as_deref(),
        Some("Shift+PgUp")
    );
    assert_eq!(chord_label(&[], Action::NewTab), None);
}

#[test]
fn session_labels_show_the_folder() {
    let mut s = SessionView::default();
    s.title = "vim".into();
    s.cwd = Some("/tmp".into());
    assert_eq!(session_label(&s), "vim — /tmp");
    s.cwd = None;
    s.title.clear();
    assert_eq!(session_label(&s), "(untitled)");
}
