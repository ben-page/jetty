//! Tests for the menu bar's entries and the chord labels.

use super::*;
use crate::workspaces::SwitcherEntry;
use jetty_config::{TabPosition, WindowMode, default_bindings, default_profiles, parse_chord};
use jetty_protocol::{TabId, WorkspaceId};
use std::fmt::Write as _;

/// The window state the menu tests share: default bindings, two
/// profiles (the second with a shortcut), two closed sessions, a
/// focused terminal, a selection, two tabs, a scratch terminal, and two
/// workspaces (this window's, and one another window shows).
struct Fixture {
    bindings: Vec<(Chord, Action)>,
    profiles: Vec<Profile>,
    profile_bindings: Vec<(Chord, usize)>,
    closed: Vec<SessionView>,
    tabs: Vec<TabView>,
    workspaces: Vec<SwitcherEntry>,
}

fn workspace(id: u64, name: &str, here: bool) -> SwitcherEntry {
    SwitcherEntry {
        id: WorkspaceId::from(id),
        name: name.to_owned(),
        here,
        elsewhere: !here,
    }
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

fn tab(id: u64, title: &str) -> TabView {
    let mut t = TabView::default();
    t.id = TabId::from(id);
    t.title = title.to_owned();
    t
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
        tabs: vec![tab(1, "zsh"), tab(2, "vim")],
        workspaces: vec![workspace(1, "jetty", true), workspace(2, "notes", false)],
    }
}

fn full(f: &Fixture) -> MenuContext<'_> {
    MenuContext {
        focused: Some(term()),
        key_target: Some(term()),
        closed: &f.closed,
        tab_style: TabStyle::Wrap,
        tab_position: TabPosition::Top,
        has_selection: true,
        active_tab: Some(0),
        tabs: &f.tabs,
        has_scratch: true,
        bindings: &f.bindings,
        profiles: &f.profiles,
        profile_bindings: &f.profile_bindings,
        workspaces: &f.workspaces,
        focused_alone: false,
        focused_alone_in_tab: false,
        activity_panel: PanelItem {
            open: true,
            too_narrow: false,
        },
        has_workspace: true,
        window_mode: WindowMode::Window,
    }
}

/// No terminal, no selection, no tab, no scratch terminal, nothing
/// closed, no activity panel open, the Scroll tab style.
fn bare(f: &Fixture) -> MenuContext<'_> {
    MenuContext {
        focused: None,
        key_target: None,
        closed: &[],
        tab_style: TabStyle::Scroll,
        tab_position: TabPosition::Bottom,
        has_selection: false,
        active_tab: None,
        tabs: &[],
        has_scratch: false,
        workspaces: &[],
        focused_alone: true,
        focused_alone_in_tab: true,
        activity_panel: PanelItem::default(),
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
        EntryKind::Command { command, .. }
        | EntryKind::Check { command, .. }
        | EntryKind::Radio { command, .. } => Some(command),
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

/// The top menu and the entry labeled `label`, if any menu has it.
fn find_label(cx: &MenuContext<'_>, label: &str) -> Option<(&'static str, Entry)> {
    TOP_MENUS.iter().find_map(|m| {
        let entries = menu_entries(m, cx);
        flat(&entries)
            .into_iter()
            .find(|e| e.label == label)
            .map(|e| (m.title, e.clone()))
    })
}

fn enabled(e: &Entry) -> bool {
    match e.kind {
        EntryKind::Command { enabled, .. } | EntryKind::Check { enabled, .. } => enabled,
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

/// The submenus whose contents are dynamic lists: their length varies.
const DYNAMIC: [&str; 6] = [
    "New Tab with Profile",
    "Go to Tab",
    "Recently Closed",
    "Switch to Workspace",
    "Move Tab to Workspace",
    "Move Pane to Workspace",
];

/// Every lettered entry as (path, letter), dynamic lists' contents left out.
fn letter_map(entries: &[Entry], path: &str, out: &mut Vec<(String, Option<char>)>) {
    for e in entries {
        if matches!(e.kind, EntryKind::Separator | EntryKind::Note) {
            continue;
        }
        let here = format!("{path} › {}", e.label);
        out.push((here.clone(), e.letter));
        if let EntryKind::Submenu(sub) = &e.kind
            && !DYNAMIC.contains(&e.label.as_str())
        {
            letter_map(sub, &here, out);
        }
    }
}

#[test]
fn built_in_letters_do_not_depend_on_window_state() {
    let f = fixture();
    for m in TOP_MENUS {
        let (mut full_map, mut bare_map) = (Vec::new(), Vec::new());
        letter_map(&menu_entries(m, &full(&f)), m.title, &mut full_map);
        letter_map(&menu_entries(m, &bare(&f)), m.title, &mut bare_map);
        assert_eq!(full_map, bare_map, "{}", m.title);
    }
}

#[test]
fn top_menus_read_file_edit_pane_tab_workspace_help() {
    let got: Vec<(&str, char)> = TOP_MENUS.iter().map(|m| (m.title, m.letter)).collect();
    assert_eq!(
        got,
        [
            ("File", 'f'),
            ("Edit", 'e'),
            ("Pane", 'p'),
            ("Tab", 't'),
            ("Workspace", 'w'),
            ("Help", 'h')
        ]
    );
}

#[test]
fn top_letters_are_unique() {
    let ids: Vec<MenuId> = TOP_MENUS.iter().map(|m| m.id).collect();
    assert_eq!(
        ids,
        [
            MenuId::File,
            MenuId::Edit,
            MenuId::Pane,
            MenuId::Tab,
            MenuId::Workspace,
            MenuId::Help
        ]
    );
    let letters: Vec<char> = TOP_MENUS.iter().map(|m| m.letter).collect();
    for (i, a) in letters.iter().enumerate() {
        assert!(a.is_ascii_lowercase());
        assert!(!letters[i + 1..].contains(a), "{a:?} repeats");
    }
}

/// There is no Window menu: File starts with New Window (left out in single
/// window mode) and Workspace has Open Overview, each with its configured
/// shortcut.
#[test]
fn new_window_is_in_file_and_open_overview_in_workspace() {
    let f = fixture();
    let cx = full(&f);
    assert!(TOP_MENUS.iter().all(|m| m.title != "Window"));
    let file = menu_entries(top("File"), &cx);
    assert_eq!(file[0].label, "New Window");
    assert_eq!(command_of(&file[0]), Some(Command::NewWindow));
    let workspace = menu_entries(top("Workspace"), &cx);
    let open = workspace
        .iter()
        .find(|e| e.label == "Open Overview")
        .expect("Workspace has Open Overview");
    assert_eq!(command_of(open), Some(Command::OpenOverview));
    assert!(enabled(open));
    assert_eq!(open.shortcut.as_deref(), Some("Ctrl+Shift+O"));
    // Rebound: the menu shows the new chord.
    let mut rebound = fixture();
    rebound
        .bindings
        .retain(|(_, a)| *a != jetty_config::Action::OpenOverview);
    rebound.bindings.push((
        parse_chord("ctrl+alt+o").unwrap(),
        jetty_config::Action::OpenOverview,
    ));
    let workspace = menu_entries(top("Workspace"), &full(&rebound));
    let open = workspace.iter().find(|e| e.label == "Open Overview");
    assert_eq!(open.and_then(|e| e.shortcut.as_deref()), Some("Ctrl+Alt+O"));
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
    // By label and command: a profile's label is also in Pane › Split with
    // Profile, and a closed session's command also in Reopen Last Closed.
    for (label, command, on) in old {
        let e = TOP_MENUS
            .iter()
            .find_map(|m| {
                flat(&menu_entries(m, &cx))
                    .into_iter()
                    .find(|e| e.label == label && command_of(e) == Some(command))
                    .cloned()
            })
            .unwrap_or_else(|| panic!("{label} is missing"));
        assert_eq!(enabled(&e), on, "{label}");
    }
    let (_, wrap) = find(&cx, Command::SetTabStyle(TabStyle::Wrap)).unwrap();
    assert!(matches!(wrap.kind, EntryKind::Radio { selected: true, .. }));

    // The bare state: every built-in item is still there (letters never
    // depend on the window's state); what has no target or cannot act is
    // disabled.
    let cx = bare(&f);
    for (label, on) in [
        ("Copy", false),
        ("Paste", false),
        ("Select All", false),
        ("Split Right", false),
        ("Split Down", false),
        ("Resize Panes", false),
        ("Close Pane", false),
        ("Rename Tab…", false),
        ("Close Tab", false),
        ("Close Other Tabs", false),
        ("Move Tab Left", false),
        ("Move Tab Right", false),
        ("Reopen Last Closed", false),
        ("Move Tab to New Window", false),
        ("Promote Scratch to Tab", false),
        ("Activity panel", false),
        ("New Tab", true),
        ("New Window", true),
        ("Open Overview", true),
        ("Close Window", true),
        ("Quit and End Everything", true),
        ("Scratch Terminal", true),
        ("Command Palette…", true),
    ] {
        let (_, e) = find_label(&cx, label).unwrap_or_else(|| panic!("{label} is missing"));
        assert_eq!(enabled(&e), on, "{label}");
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
        tabs: &f.tabs[..1],
        ..full(&f)
    };
    assert!(!enabled(&find(&cx, Command::CloseOtherTabs(0)).unwrap().1));
    assert!(enabled(&find(&cx, Command::RenameTab(0)).unwrap().1));
    // No active tab: no tab to act on, so shown but disabled.
    let cx = MenuContext {
        active_tab: None,
        ..full(&f)
    };
    for label in ["Rename Tab…", "Close Other Tabs", "Move Tab to New Window"] {
        let (_, e) = find_label(&cx, label).unwrap_or_else(|| panic!("{label} is missing"));
        assert!(!enabled(&e), "{label}");
    }
}

#[test]
fn promote_pane_is_disabled_for_a_lone_pane() {
    let f = fixture();
    let t = term();
    let cx = full(&f);
    assert!(enabled(&find(&cx, Command::PromotePane(t)).unwrap().1));
    let lone = MenuContext {
        focused_alone_in_tab: true,
        ..full(&f)
    };
    assert!(!enabled(&find(&lone, Command::PromotePane(t)).unwrap().1));
}

#[test]
fn items_sit_in_their_noun_menus() {
    let t = term();
    let f = fixture();
    let cx = full(&f);
    for (menu, command) in [
        ("Edit", Command::Copy),
        ("Edit", Command::Paste(t)),
        ("Edit", Command::SelectAll(t)),
        ("Edit", Command::Find(t)),
        ("Edit", Command::SelectMode(t)),
        ("Edit", Command::FontBigger),
        ("Edit", Command::FontSmaller),
        ("Edit", Command::FontReset),
        ("Edit", Command::SaveFontSize),
        ("Pane", Command::Split(t, SplitDir::Right)),
        ("Pane", Command::Split(t, SplitDir::Down)),
        ("Pane", Command::SplitWith(t, SplitDir::Right, 0)),
        ("Pane", Command::SplitWith(t, SplitDir::Right, 1)),
        ("Pane", Command::ResizeMode),
        ("Pane", Command::CloseTerminal(t)),
        (
            "Pane",
            Command::MovePaneToWorkspace(t, WorkspaceChoice::New),
        ),
        ("Pane", Command::ToggleActivityPanel(t)),
        ("File", Command::OpenPalette),
        ("File", Command::OpenSettings),
        ("File", Command::CloseWindow),
        ("File", Command::QuitAll),
        ("Tab", Command::SetTabStyle(TabStyle::Wrap)),
        ("Tab", Command::SetTabPosition(TabPosition::Top)),
        ("Tab", Command::NewTab),
        ("Tab", Command::NewTabWith(0)),
        ("Tab", Command::RenameTab(0)),
        ("Tab", Command::CloseOtherTabs(0)),
        ("Tab", Command::MoveTabToNewWindow(0)),
        ("Tab", Command::CloseTab(0)),
        ("Tab", Command::MoveTab { from: 0, to: 1 }),
        ("Tab", Command::SelectTab(0)),
        ("Tab", Command::ReopenClosed(SessionId::from(7))),
        ("Workspace", Command::NewWorkspace),
        ("Workspace", Command::RenameWorkspace),
        ("Workspace", Command::EndWorkspace(WorkspaceId::from(1))),
        ("Workspace", Command::OpenWorkspace(WorkspaceId::from(1))),
        (
            "Workspace",
            Command::MoveTabToWorkspace(0, WorkspaceChoice::New),
        ),
        ("Pane", Command::PromotePane(t)),
        ("Workspace", Command::ToggleScratch),
        ("Workspace", Command::PromoteScratch),
        ("File", Command::NewWindow),
        ("Workspace", Command::OpenOverview),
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
            EntryKind::Check {
                checked, enabled, ..
            } => {
                write!(out, "{pad}{letter} {}", e.label).unwrap();
                if let Some(s) = &e.shortcut {
                    write!(out, " [{s}]").unwrap();
                }
                if *checked {
                    out.push_str(" (checked)");
                }
                if !enabled {
                    out.push_str(" (disabled)");
                }
                out.push('\n');
            }
        }
    }
}

#[test]
fn help_menu_has_its_three_items() {
    let f = fixture();
    let entries = menu_entries(top("Help"), &full(&f));
    let got: Vec<(&str, Option<char>, Option<Command>)> = entries
        .iter()
        .map(|e| (e.label.as_str(), e.letter, command_of(e)))
        .collect();
    assert_eq!(
        got,
        [
            (
                "Keyboard Shortcuts",
                Some('k'),
                Some(Command::ShowShortcuts)
            ),
            ("User Guides", Some('u'), Some(Command::OpenUserGuides)),
            ("About Jetty", Some('a'), Some(Command::ShowAbout)),
        ]
    );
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
fn close_window_and_quit_show_their_configured_shortcuts() {
    let mut f = fixture();
    f.bindings
        .push((parse_chord("ctrl+shift+q").unwrap(), Action::QuitAll));
    f.bindings
        .push((parse_chord("ctrl+alt+w").unwrap(), Action::CloseWindow));
    let cx = full(&f);
    let (_, close) = find(&cx, Command::CloseWindow).unwrap();
    let (_, quit) = find(&cx, Command::QuitAll).unwrap();
    assert_eq!(close.shortcut.as_deref(), Some("Ctrl+Alt+W"));
    assert_eq!(quit.shortcut.as_deref(), Some("Ctrl+Shift+Q"));
}

/// Built-in entries with no `Action` yet, so no shortcut to show.
const NO_ACTION: [&str; 10] = [
    "Settings…",
    "Close Other Tabs",
    "Wrap",
    "Scroll",
    "Top",
    "Bottom",
    "Keyboard Shortcuts",
    "User Guides",
    "About Jetty",
    "Save Font Size as Default",
];

#[test]
fn every_entry_with_an_action_shows_its_shortcut() {
    let mut f = fixture();
    // Every action bound, each to its own chord.
    f.bindings = Action::ALL
        .iter()
        .enumerate()
        .map(|(i, &a)| {
            let mut chord = Chord::default();
            chord.ctrl = true;
            chord.key = format!("k{i}");
            (chord, a)
        })
        .collect();
    let cx = full(&f);
    for m in TOP_MENUS {
        let entries = menu_entries(m, &cx);
        for e in flat(&entries) {
            // Dynamic lists: profiles show their own shortcuts (tested
            // above); closed sessions and workspaces have none.
            let built_in = match command_of(e) {
                Some(
                    Command::NewTabWith(_)
                    | Command::SplitWith(..)
                    | Command::SelectTab(_)
                    | Command::OpenWorkspace(_)
                    | Command::MoveTabToWorkspace(..)
                    | Command::MovePaneToWorkspace(..),
                )
                | None => false,
                Some(Command::ReopenClosed(_)) => e.label == "Reopen Last Closed",
                Some(_) => !NO_ACTION.contains(&e.label.as_str()),
            };
            if built_in {
                assert!(
                    e.shortcut.is_some(),
                    "{} › {} shows no shortcut",
                    m.title,
                    e.label
                );
            }
        }
    }
}

#[test]
fn tab_menu_offers_tab_style_and_position() {
    let f = fixture();
    for (cx, top_on, bottom_on) in [(full(&f), true, false), (bare(&f), false, true)] {
        let tab = menu_entries(top("Tab"), &cx);
        let pos = tab.iter().find(|e| e.label == "Tab Position").unwrap();
        assert_eq!(pos.letter, Some('o'));
        let EntryKind::Submenu(sub) = &pos.kind else {
            panic!("Tab Position is not a submenu");
        };
        let sel = |label: &str| {
            let e = sub.iter().find(|e| e.label == label).unwrap();
            let EntryKind::Radio { selected, .. } = e.kind else {
                panic!("{label} is not a radio");
            };
            (command_of(e), selected)
        };
        assert_eq!(
            sel("Top"),
            (Some(Command::SetTabPosition(TabPosition::Top)), top_on)
        );
        assert_eq!(
            sel("Bottom"),
            (
                Some(Command::SetTabPosition(TabPosition::Bottom)),
                bottom_on
            )
        );
        // Tab Style sits right above Tab Position.
        let at = |l: &str| tab.iter().position(|e| e.label == l).unwrap();
        assert_eq!(at("Tab Position"), at("Tab Style") + 1);
    }
}

#[test]
fn pane_menu_checks_the_focused_terminals_activity_panel() {
    let f = fixture();
    let t = term();
    let (menu, e) = find(&full(&f), Command::ToggleActivityPanel(t)).unwrap();
    assert_eq!(
        (menu, e.label.as_str(), e.letter),
        ("Pane", "Activity panel", Some('a'))
    );
    assert_eq!(e.shortcut.as_deref(), Some("Ctrl+Shift+Y"));
    assert!(matches!(
        e.kind,
        EntryKind::Check {
            checked: true,
            enabled: true,
            ..
        }
    ));
    // Closed, or no focused terminal to act on.
    let cx = MenuContext {
        activity_panel: PanelItem::default(),
        ..full(&f)
    };
    let (_, e) = find(&cx, Command::ToggleActivityPanel(t)).unwrap();
    assert!(matches!(e.kind, EntryKind::Check { checked: false, .. }));
    let (_, e) = find_label(&bare(&f), "Activity panel").unwrap();
    assert!(!enabled(&e));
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
fn shortcut_keys_split_into_boxes_with_display_names() {
    assert_eq!(
        chord_keys(&parse_chord("ctrl+pageup").unwrap()),
        ["Ctrl", "PgUp"]
    );
    assert_eq!(
        chord_keys(&parse_chord("ctrl+alt+shift+plus").unwrap()),
        ["Ctrl", "Alt", "Shift", "Plus"]
    );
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
fn panel_item_says_when_the_terminal_is_too_narrow() {
    let item = |open, too_narrow| PanelItem { open, too_narrow };
    assert_eq!(panel_item_label(item(false, false)), "Activity panel");
    assert_eq!(panel_item_label(item(true, false)), "Activity panel");
    assert_eq!(
        panel_item_label(item(true, true)),
        "Activity panel (terminal too narrow)"
    );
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

/// The entries of the Tab menu's submenu `label`.
fn tab_sub(cx: &MenuContext<'_>, label: &str) -> Vec<Entry> {
    let tab = menu_entries(top("Tab"), cx);
    let e = tab.iter().find(|e| e.label == label).unwrap();
    let EntryKind::Submenu(sub) = &e.kind else {
        panic!("{label} is not a submenu");
    };
    sub.clone()
}

#[test]
fn tab_keyboard_entries_follow_the_active_tab_and_show_shortcuts() {
    let f = fixture();
    let tab_labels = |cx: &MenuContext<'_>| -> Vec<String> {
        menu_entries(top("Tab"), cx)
            .iter()
            .filter(|e| !matches!(e.kind, EntryKind::Separator))
            .map(|e| e.label.clone())
            .collect()
    };
    assert_eq!(
        tab_labels(&full(&f)),
        [
            "New Tab",
            "New Tab with Profile",
            "Rename Tab…",
            "Close Tab",
            "Close Other Tabs",
            "Move Tab Left",
            "Move Tab Right",
            "Move Tab to New Window",
            "Go to Tab",
            "Reopen Last Closed",
            "Recently Closed",
            "Tab Style",
            "Tab Position",
        ]
    );
    // First tab of two: can move right, not left.
    let cx = full(&f);
    let (_, left) = find_label(&cx, "Move Tab Left").unwrap();
    assert!(!enabled(&left));
    assert_eq!(left.letter, Some('h'));
    let (_, right) = find(&cx, Command::MoveTab { from: 0, to: 1 }).unwrap();
    assert!(enabled(&right));
    assert_eq!(right.letter, Some('l'));
    assert_eq!(right.shortcut.as_deref(), Some("Ctrl+Shift+Right"));
    // Last tab of two: the other way round.
    let cx = MenuContext {
        active_tab: Some(1),
        ..full(&f)
    };
    let (_, left) = find(&cx, Command::MoveTab { from: 1, to: 0 }).unwrap();
    assert!(enabled(&left));
    assert_eq!(left.shortcut.as_deref(), Some("Ctrl+Shift+Left"));
    assert!(!enabled(&find_label(&cx, "Move Tab Right").unwrap().1));
    // Close Tab and Reopen Last Closed.
    let (_, close) = find(&cx, Command::CloseTab(1)).unwrap();
    assert!(enabled(&close));
    // The closed list is newest first: Reopen Last Closed reopens [0].
    let (_, reopen) = find_label(&cx, "Reopen Last Closed").unwrap();
    assert_eq!(
        command_of(&reopen),
        Some(Command::ReopenClosed(SessionId::from(7)))
    );
    assert!(enabled(&reopen));
    assert!(!enabled(
        &find_label(&bare(&f), "Reopen Last Closed").unwrap().1
    ));
}

#[test]
fn go_to_tab_lists_the_tabs_with_list_keys_and_stays_when_empty() {
    let f = fixture();
    let sub = tab_sub(&full(&f), "Go to Tab");
    let got: Vec<_> = sub
        .iter()
        .map(|e| {
            (
                e.label.as_str(),
                e.letter,
                command_of(e),
                e.shortcut.clone(),
            )
        })
        .collect();
    assert_eq!(
        got,
        [
            (
                "zsh",
                Some('1'),
                Some(Command::SelectTab(0)),
                Some("Ctrl+Alt+1".into())
            ),
            (
                "vim",
                Some('2'),
                Some(Command::SelectTab(1)),
                Some("Ctrl+Alt+2".into())
            ),
        ]
    );
    // No tabs: the entry is still there, with a note.
    assert_eq!(
        tab_sub(&bare(&f), "Go to Tab").as_slice(),
        [Entry::note("No tabs")]
    );
}

fn workspace_sub(cx: &MenuContext<'_>, label: &str) -> Vec<Entry> {
    let menu = if label == "Move Pane to Workspace" {
        "Pane"
    } else {
        "Workspace"
    };
    let entries = menu_entries(top(menu), cx);
    match entries
        .into_iter()
        .find(|e| e.label == label)
        .map(|e| e.kind)
    {
        Some(EntryKind::Submenu(sub)) => sub,
        other => panic!("{label}: {other:?}"),
    }
}

/// (label, command, enabled, radio mark) of each entry; separators and
/// notes as their label alone.
fn summary(entries: &[Entry]) -> Vec<(String, Option<Command>, bool, bool)> {
    entries
        .iter()
        .map(|e| {
            let selected = matches!(e.kind, EntryKind::Radio { selected: true, .. });
            (e.label.clone(), command_of(e), enabled(e), selected)
        })
        .collect()
}

#[test]
fn switch_to_workspace_lists_every_workspace_and_marks_this_one() {
    let f = fixture();
    let row = |l: &str, id: u64, sel: bool| {
        let open = Command::OpenWorkspace(WorkspaceId::from(id));
        (l.to_owned(), Some(open), true, sel)
    };
    assert_eq!(
        summary(&workspace_sub(&full(&f), "Switch to Workspace")),
        vec![
            row("jetty", 1, true),
            row("notes (in another window)", 2, false),
        ]
    );
    let none = workspace_sub(&bare(&f), "Switch to Workspace");
    assert!(matches!(
        none[..],
        [Entry {
            kind: EntryKind::Note,
            ..
        }]
    ));
}

#[test]
fn move_to_workspace_offers_the_others_then_a_new_one() {
    let f = fixture();
    let t = term();
    let other = WorkspaceChoice::Existing(WorkspaceId::from(2));
    let sep = (String::new(), None, true, false);
    assert_eq!(
        summary(&workspace_sub(&full(&f), "Move Tab to Workspace")),
        vec![
            (
                "notes (in another window)".to_owned(),
                Some(Command::MoveTabToWorkspace(0, other)),
                true,
                false
            ),
            sep.clone(),
            (
                "New Workspace".to_owned(),
                Some(Command::MoveTabToWorkspace(0, WorkspaceChoice::New)),
                true,
                false
            ),
        ]
    );
    assert_eq!(
        summary(&workspace_sub(&full(&f), "Move Pane to Workspace")),
        vec![
            (
                "notes (in another window)".to_owned(),
                Some(Command::MovePaneToWorkspace(t, other)),
                true,
                false
            ),
            sep,
            (
                "New Workspace".to_owned(),
                Some(Command::MovePaneToWorkspace(t, WorkspaceChoice::New)),
                true,
                false
            ),
        ]
    );
    // A lone tab, or a workspace's only terminal, cannot move: a note says so.
    let lone = MenuContext {
        tabs: &f.tabs[..1],
        focused_alone: true,
        ..full(&f)
    };
    for label in ["Move Tab to Workspace", "Move Pane to Workspace"] {
        let sub = workspace_sub(&lone, label);
        assert!(
            matches!(
                sub[..],
                [Entry {
                    kind: EntryKind::Note,
                    ..
                }]
            ),
            "{label}: {sub:?}"
        );
    }
}

#[test]
fn a_window_with_no_workspace_disables_what_needs_one() {
    let f = fixture();
    // Even with stale targets: nothing here may act on a workspace.
    let cx = MenuContext {
        has_workspace: false,
        ..full(&f)
    };
    let t = term();
    for command in [
        Command::Copy,
        Command::Paste(t),
        Command::SelectAll(t),
        Command::Split(t, SplitDir::Right),
        Command::Split(t, SplitDir::Down),
        Command::SplitWith(t, SplitDir::Right, 0),
        Command::ResizeMode,
        Command::PromotePane(t),
        Command::CloseTerminal(t),
        Command::RenameTab(0),
        Command::CloseTab(0),
        Command::CloseOtherTabs(0),
        Command::MoveTab { from: 0, to: 1 },
        Command::MoveTabToNewWindow(0),
        Command::SelectTab(1),
        Command::RenameWorkspace,
        Command::EndWorkspace(WorkspaceId::from(1)),
        Command::ToggleScratch,
        Command::PromoteScratch,
        Command::ToggleActivityPanel(t),
    ] {
        let (_, e) = find(&cx, command).unwrap_or_else(|| panic!("{command:?} is missing"));
        assert!(!enabled(&e), "{command:?} is enabled");
    }
    // The moves offer no destination (a note stands in their submenus).
    for command in [
        Command::MoveTabToWorkspace(0, WorkspaceChoice::New),
        Command::MovePaneToWorkspace(t, WorkspaceChoice::New),
    ] {
        assert!(find(&cx, command).is_none(), "{command:?} is offered");
    }
    // What attaches a new workspace in place, and what needs none, stays.
    for command in [
        Command::NewTab,
        Command::NewTabWith(0),
        Command::NewWorkspace,
        Command::NewWindow,
        Command::OpenOverview,
        Command::CloseWindow,
        Command::QuitAll,
        Command::ReopenClosed(f.closed[0].id),
        Command::OpenPalette,
        Command::OpenSettings,
        Command::FontBigger,
    ] {
        let (_, e) = find(&cx, command).unwrap_or_else(|| panic!("{command:?} is missing"));
        assert!(enabled(&e), "{command:?} is disabled");
    }
}

#[test]
fn badge_counts_and_caps() {
    assert_eq!(badge_text(0), None);
    assert_eq!(badge_text(1).as_deref(), Some("1"));
    assert_eq!(badge_text(99).as_deref(), Some("99"));
    assert_eq!(badge_text(100).as_deref(), Some("99+"));
}

/// Runs one headless frame of the menu bar (menu mode off) in a window
/// 1440 wide and returns what it picked.
fn bar_frame(
    ctx: &egui::Context,
    f: &Fixture,
    overview: OverviewButton,
    events: Vec<egui::Event>,
) -> Option<Command> {
    bar_frame_at(ctx, f, overview, events, 1440.0)
}

/// [`bar_frame`] in a window `width` wide.
fn bar_frame_at(
    ctx: &egui::Context,
    f: &Fixture,
    overview: OverviewButton,
    events: Vec<egui::Event>,
    width: f32,
) -> Option<Command> {
    let colors = crate::chrome::chrome_colors(&jetty_config::scheme("crisp-dark").unwrap());
    crate::chrome::apply_style(ctx, &colors);
    let mut picked = None;
    let mut out = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(width, 900.0),
            )),
            events,
            ..Default::default()
        },
        |ui| {
            egui::Panel::top("jetty-menu")
                .frame(crate::chrome::menu_frame(&colors))
                .show_separator_line(false)
                .show(ui, |ui| {
                    picked = menu_bar(ui, &full(f), &MenuBarMode::Off, None, &colors, overview);
                });
        },
    );
    out.textures_delta.clear();
    SHAPES.with(|c| *c.borrow_mut() = out.shapes);
    OUTPUT.with(|c| *c.borrow_mut() = out.platform_output.events);
    picked
}

thread_local! {
    /// The shapes of the last [`bar_frame`].
    static SHAPES: std::cell::RefCell<Vec<egui::epaint::ClippedShape>> =
        const { std::cell::RefCell::new(Vec::new()) };
    /// The output events (clicks with their widget info) of the last
    /// [`bar_frame`].
    static OUTPUT: std::cell::RefCell<Vec<egui::output::OutputEvent>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// The colour the last frame drew the text `s` in.
fn text_color(s: &str) -> Color32 {
    SHAPES.with(|c| {
        c.borrow()
            .iter()
            .find_map(|cs| match &cs.shape {
                egui::Shape::Text(t) if t.galley.text() == s => {
                    Some(t.override_text_color.unwrap_or_else(|| {
                        let own = t.galley.job.sections[0].format.color;
                        if own == Color32::PLACEHOLDER {
                            t.fallback_color
                        } else {
                            own
                        }
                    }))
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("no text {s:?} drawn"))
    })
}

/// The labels of the widgets the last frame reported clicked.
fn clicked_labels() -> Vec<String> {
    OUTPUT.with(|c| {
        c.borrow()
            .iter()
            .filter_map(|e| match e {
                egui::output::OutputEvent::Clicked(info) => info.label.clone(),
                _ => None,
            })
            .collect()
    })
}

/// The vertical centre of the text `s` the last frame drew.
fn text_center_y(s: &str) -> f32 {
    SHAPES.with(|c| {
        c.borrow()
            .iter()
            .find_map(|cs| match &cs.shape {
                egui::Shape::Text(t) if t.galley.text() == s => {
                    Some(t.visual_bounding_rect().center().y)
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("no text {s:?} drawn"))
    })
}

#[test]
fn the_overview_label_shares_the_menu_titles_line() {
    let f = fixture();
    let ctx = egui::Context::default();
    ctx.set_fonts(crate::chrome::fonts());
    let shown = OverviewButton {
        count: 0,
        open: false,
        shown: true,
    };
    let _ = bar_frame(&ctx, &f, shown, vec![]);
    let _ = bar_frame(&ctx, &f, shown, vec![]);
    let (title, label) = (text_center_y("Pane"), text_center_y("Overview"));
    assert!((title - label).abs() < 1.0, "title {title}, label {label}");
}

#[test]
fn badge_text_is_readable_on_every_scheme() {
    let marker = crate::status::marker(StatusView::NeedsYou).unwrap().color;
    for name in jetty_config::SCHEME_NAMES {
        let colors = crate::chrome::chrome_colors(&jetty_config::scheme(name).unwrap());
        let ink = badge_text_color(&colors, marker);
        let r = crate::chrome::contrast32(ink, marker);
        assert!(r >= 4.5, "{name}: badge text contrast {r}");
    }
}

fn click_at(pos: egui::Pos2) -> Vec<egui::Event> {
    let button = |pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    vec![egui::Event::PointerMoved(pos), button(true), button(false)]
}

#[test]
fn the_overview_button_sits_at_the_right_and_a_click_opens_it() {
    let f = fixture();
    let ctx = egui::Context::default();
    ctx.set_fonts(crate::chrome::fonts());
    let shown = OverviewButton {
        count: 3,
        open: false,
        shown: true,
    };
    let _ = bar_frame(&ctx, &f, shown, vec![]);
    let at = egui::pos2(1400.0, 15.0);
    let _ = bar_frame(&ctx, &f, shown, vec![egui::Event::PointerMoved(at)]);
    assert_eq!(
        bar_frame(&ctx, &f, shown, click_at(at)),
        Some(Command::OpenOverview)
    );
}

#[test]
fn no_button_when_the_window_has_no_workspace() {
    let f = fixture();
    let ctx = egui::Context::default();
    ctx.set_fonts(crate::chrome::fonts());
    let hidden = OverviewButton {
        count: 3,
        open: false,
        shown: false,
    };
    let _ = bar_frame(&ctx, &f, hidden, vec![]);
    let at = egui::pos2(1400.0, 15.0);
    let _ = bar_frame(&ctx, &f, hidden, vec![egui::Event::PointerMoved(at)]);
    assert_eq!(bar_frame(&ctx, &f, hidden, click_at(at)), None);
}

/// The galley rect of the text `s` the last frame drew.
fn text_rect(s: &str) -> egui::Rect {
    SHAPES.with(|c| {
        c.borrow()
            .iter()
            .find_map(|cs| match &cs.shape {
                egui::Shape::Text(t) if t.galley.text() == s => {
                    Some(egui::Rect::from_min_size(t.pos, t.galley.size()))
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("no text {s:?} drawn"))
    })
}

/// The rectangle filled with `fill` holding `at` that the last frame drew.
fn filled_rect_at(fill: Color32, at: egui::Pos2) -> Option<egui::Rect> {
    SHAPES.with(|c| {
        c.borrow().iter().find_map(|cs| match &cs.shape {
            egui::Shape::Rect(r) if r.fill == fill && r.rect.contains(at) => Some(r.rect),
            _ => None,
        })
    })
}

fn crisp_dark() -> ChromeColors {
    crate::chrome::chrome_colors(&jetty_config::scheme("crisp-dark").unwrap())
}

const NO_OVERVIEW: OverviewButton = OverviewButton {
    count: 0,
    open: false,
    shown: false,
};

#[test]
fn a_menu_title_has_the_chrome_padding() {
    let f = fixture();
    let ctx = egui::Context::default();
    ctx.set_fonts(crate::chrome::fonts());
    let _ = bar_frame(&ctx, &f, NO_OVERVIEW, vec![]);
    let _ = bar_frame(&ctx, &f, NO_OVERVIEW, vec![]);
    let text = text_rect("Pane");
    let _ = bar_frame(
        &ctx,
        &f,
        NO_OVERVIEW,
        vec![egui::Event::PointerMoved(text.center())],
    );
    let _ = bar_frame(&ctx, &f, NO_OVERVIEW, vec![]);
    let fill = filled_rect_at(crisp_dark().hover, text.center()).expect("no hovered title fill");
    let expansion = ctx.global_style().visuals.widgets.hovered.expansion;
    let want = text.width() + 2.0 * 10.0 + 2.0 * expansion;
    assert!(
        (fill.width() - want).abs() < 0.5,
        "title fill {} wide for text {} wide (want {want})",
        fill.width(),
        text.width()
    );
}

#[test]
fn a_hovered_menu_row_gets_the_pop_up_fill_and_padding() {
    let f = fixture();
    let ctx = egui::Context::default();
    ctx.set_fonts(crate::chrome::fonts());
    let _ = bar_frame(&ctx, &f, NO_OVERVIEW, vec![]);
    let _ = bar_frame(&ctx, &f, NO_OVERVIEW, vec![]);
    let _ = bar_frame(&ctx, &f, NO_OVERVIEW, click_at(text_rect("Help").center()));
    let _ = bar_frame(&ctx, &f, NO_OVERVIEW, vec![]);
    let row = text_rect("About Jetty");
    let _ = bar_frame(
        &ctx,
        &f,
        NO_OVERVIEW,
        vec![egui::Event::PointerMoved(row.center())],
    );
    // Past the pop-up's fade-in, which draws its fills translucent.
    for _ in 0..10 {
        let _ = bar_frame(&ctx, &f, NO_OVERVIEW, vec![]);
    }
    let fill = filled_rect_at(crisp_dark().popup_hover, row.center())
        .expect("no hovered row in the pop-up hover fill");
    assert!(
        fill.height() >= row.height() + 2.0 * 5.0,
        "row fill {} high for text {} high",
        fill.height(),
        row.height()
    );
}

const THREE: OverviewButton = OverviewButton {
    count: 3,
    open: false,
    shown: true,
};

#[test]
fn the_overview_label_turns_strong_when_hovered_or_open_like_the_titles() {
    let f = fixture();
    let ctx = egui::Context::default();
    ctx.set_fonts(crate::chrome::fonts());
    let colors = crisp_dark();
    let _ = bar_frame(&ctx, &f, THREE, vec![]);
    let _ = bar_frame(&ctx, &f, THREE, vec![]);
    assert_eq!(text_color("Overview"), colors.text, "at rest");
    let at = text_rect("Overview").center();
    let _ = bar_frame(&ctx, &f, THREE, vec![egui::Event::PointerMoved(at)]);
    let _ = bar_frame(&ctx, &f, THREE, vec![]);
    assert_eq!(text_color("Overview"), colors.strong, "hovered");
    let open = OverviewButton {
        open: true,
        ..THREE
    };
    let _ = bar_frame(&ctx, &f, open, vec![egui::Event::PointerGone]);
    assert_eq!(text_color("Overview"), colors.strong, "open");
}

#[test]
fn the_overview_button_names_itself_and_its_count() {
    let f = fixture();
    let ctx = egui::Context::default();
    ctx.set_fonts(crate::chrome::fonts());
    let _ = bar_frame(&ctx, &f, THREE, vec![]);
    let _ = bar_frame(&ctx, &f, THREE, vec![]);
    let at = text_rect("Overview").center();
    let _ = bar_frame(&ctx, &f, THREE, vec![egui::Event::PointerMoved(at)]);
    let _ = bar_frame(&ctx, &f, THREE, click_at(at));
    assert_eq!(
        clicked_labels(),
        vec!["Overview, 3 terminals need you".to_owned()]
    );
    let none = OverviewButton { count: 0, ..THREE };
    let _ = bar_frame(&ctx, &f, none, vec![]);
    let _ = bar_frame(&ctx, &f, none, click_at(at));
    assert_eq!(clicked_labels(), vec!["Overview".to_owned()]);
}

#[test]
fn in_a_narrow_window_the_overview_button_leaves_the_menus_their_clicks() {
    let f = fixture();
    let ctx = egui::Context::default();
    ctx.set_fonts(crate::chrome::fonts());
    let wide = OverviewButton {
        count: 100,
        ..THREE
    };
    let _ = bar_frame(&ctx, &f, wide, vec![]);
    let _ = bar_frame(&ctx, &f, wide, vec![]);
    // Room for every title, but not for the Overview button beside them.
    let help = text_rect("Help");
    let width = help.right() + 10.0 + 10.0 + 20.0;
    let _ = bar_frame_at(&ctx, &f, wide, vec![], width);
    let _ = bar_frame_at(&ctx, &f, wide, vec![], width);
    let at = text_rect("Help").center();
    let _ = bar_frame_at(&ctx, &f, wide, vec![egui::Event::PointerMoved(at)], width);
    let picked = bar_frame_at(&ctx, &f, wide, click_at(at), width);
    assert_eq!(picked, None, "the click went to the Overview button");
    let _ = bar_frame_at(&ctx, &f, wide, vec![], width);
    let _ = text_rect("About Jetty"); // the Help menu opened
}

#[test]
fn the_overview_button_is_filled_with_the_chromes_hover_and_active_colours() {
    let f = fixture();
    let ctx = egui::Context::default();
    ctx.set_fonts(crate::chrome::fonts());
    let colors = crisp_dark();
    let _ = bar_frame(&ctx, &f, THREE, vec![]);
    let _ = bar_frame(&ctx, &f, THREE, vec![]);
    let at = text_rect("Overview").center();
    for fill in [colors.hover, colors.active] {
        assert_eq!(filled_rect_at(fill, at), None, "{fill:?} at rest");
    }
    let _ = bar_frame(&ctx, &f, THREE, vec![egui::Event::PointerMoved(at)]);
    let _ = bar_frame(&ctx, &f, THREE, vec![]);
    assert!(filled_rect_at(colors.hover, at).is_some(), "hover fill");
    assert_eq!(filled_rect_at(colors.active, at), None, "only hover");
    let open = OverviewButton {
        open: true,
        ..THREE
    };
    let _ = bar_frame(&ctx, &f, open, vec![egui::Event::PointerGone]);
    assert!(filled_rect_at(colors.active, at).is_some(), "open fill");
    assert_eq!(filled_rect_at(colors.hover, at), None, "only active");
}

#[test]
fn the_badge_is_a_needs_you_pill_with_readable_text() {
    let f = fixture();
    let ctx = egui::Context::default();
    ctx.set_fonts(crate::chrome::fonts());
    let colors = crisp_dark();
    let marker = crate::status::marker(StatusView::NeedsYou).unwrap().color;
    let _ = bar_frame(&ctx, &f, THREE, vec![]);
    let _ = bar_frame(&ctx, &f, THREE, vec![]);
    let digit = text_rect("3").center();
    let pill = filled_rect_at(marker, digit).expect("no pill behind the count");
    assert!(pill.width() >= pill.height(), "a pill is as wide as tall");
    let ink = text_color("3");
    assert_eq!(ink, badge_text_color(&colors, marker));
    let ratio = crate::chrome::contrast32(ink, marker);
    assert!(ratio >= 4.5, "the count reads on the pill: {ratio:.2}");
    let none = OverviewButton { count: 0, ..THREE };
    let _ = bar_frame(&ctx, &f, none, vec![]);
    assert_eq!(filled_rect_at(marker, digit), None, "no badge at zero");
}

/// Every command the bar's menus offer for `cx`, submenus included.
fn all_commands(cx: &MenuContext<'_>) -> Vec<Command> {
    TOP_MENUS
        .iter()
        .flat_map(|m| {
            let entries = menu_entries(m, cx);
            flat(&entries)
                .into_iter()
                .filter_map(command_of)
                .collect::<Vec<_>>()
        })
        .collect()
}

#[test]
fn single_mode_hides_new_window_entries() {
    let f = fixture();
    let opens_window =
        |c: &Command| matches!(c, Command::NewWindow | Command::MoveTabToNewWindow(_));
    let single = MenuContext {
        window_mode: WindowMode::Single,
        ..full(&f)
    };
    let offered: Vec<Command> = all_commands(&single)
        .into_iter()
        .filter(opens_window)
        .collect();
    assert_eq!(offered, vec![], "single window mode offers no new window");
    assert!(find(&single, Command::NewWorkspace).is_some());
    // Open Overview keeps its letter.
    let (_, overview) = find(&single, Command::OpenOverview).expect("Open Overview");
    let (_, before) = find(&full(&f), Command::OpenOverview).expect("Open Overview");
    assert_eq!(overview.letter, before.letter);
    for mode in [WindowMode::Window, WindowMode::Switcher] {
        let cx = MenuContext {
            window_mode: mode,
            ..full(&f)
        };
        assert_eq!(
            all_commands(&cx).iter().filter(|c| opens_window(c)).count(),
            2,
            "New Window and Move Tab to New Window in {mode:?}"
        );
    }
}
