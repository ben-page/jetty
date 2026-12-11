//! Tests for menu mode's keys, over the real bar order (File 0, Edit 1,
//! Pane 2, Tab 3, Workspace 4, Help 5) with test entries.

use super::*;
use crate::menu_tree::{TOP_MENUS, assign_letters};
use jetty_config::{default_bindings, parse_chord};
use jetty_protocol::TerminalId;

fn term() -> TerminalId {
    TerminalId::from(1)
}

/// The entries of one top menu: Terminal has a disabled Copy, a submenu
/// at index 1, a separator and Paste; Tab has New Tab with Profile (two
/// profiles keyed 1 and 2); Workspace has New Window keyed w (the letter
/// that opens Workspace).
fn menu(top: usize) -> Vec<Entry> {
    let mut v = match top {
        0 => vec![
            Entry::command("Copy", Command::Copy).enabled(false),
            Entry::submenu(
                "More",
                vec![Entry::command("Select All", Command::SelectAll(term()))],
            ),
            Entry::separator(),
            Entry::command("Paste", Command::Paste(term())),
        ],
        1 => vec![
            Entry::command("New Tab", Command::NewTab),
            Entry::submenu(
                "New Tab with Profile",
                vec![
                    Entry::command("Shell", Command::NewTabWith(0)).key('1'),
                    Entry::command("Claude Code", Command::NewTabWith(1)).key('2'),
                ],
            ),
        ],
        4 => vec![
            Entry::command("New Window", Command::NewWindow).key('w'),
            Entry::separator(),
            Entry::command("Close Window", Command::CloseWindow),
        ],
        _ => vec![Entry::command("Font Bigger", Command::FontBigger)],
    };
    assign_letters(&mut v);
    v
}

/// The entries of the level `path` opens.
fn open(path: &[usize]) -> Vec<Entry> {
    let Some((&top, rest)) = path.split_first() else {
        return Vec::new();
    };
    let mut level = menu(top);
    for &i in rest {
        level = match level.into_iter().nth(i).map(|e| e.kind) {
            Some(EntryKind::Submenu(sub)) => sub,
            _ => return Vec::new(),
        };
    }
    level
}

/// The letter of the entry labelled `label` in the level `path` opens.
fn letter(path: &[usize], label: &str) -> char {
    open(path)
        .iter()
        .find(|e| e.label == label)
        .and_then(|e| e.letter)
        .unwrap()
}

/// The egui key that types `c`.
fn key_of(c: char) -> Key {
    Key::from_name(&c.to_ascii_uppercase().to_string()).unwrap()
}

fn none() -> Modifiers {
    Modifiers::NONE
}

fn press(nav: &mut MenuNav, key: Key) -> MenuKey {
    menu_key(nav, TOP_MENUS, &open, key, none())
}

fn nav(mode: MenuBarMode) -> MenuNav {
    MenuNav {
        mode,
        ..MenuNav::default()
    }
}

fn opened(path: &[usize]) -> MenuBarMode {
    MenuBarMode::Open(path.to_vec())
}

#[test]
fn letter_opens_then_runs() {
    let mut n = nav(MenuBarMode::Bar);
    assert_eq!(press(&mut n, Key::W), MenuKey::Consumed);
    assert_eq!(n.mode, opened(&[4]));
    let new_window = key_of(letter(&[4], "New Window"));
    assert_eq!(press(&mut n, new_window), MenuKey::Run(Command::NewWindow));
    assert_eq!(n.mode, MenuBarMode::Off);
}

#[test]
fn shift_letter_picks_too() {
    let mut n = nav(MenuBarMode::Bar);
    assert_eq!(
        menu_key(&mut n, TOP_MENUS, &open, Key::W, Modifiers::SHIFT),
        MenuKey::Consumed
    );
    assert_eq!(n.mode, opened(&[4]));
}

#[test]
fn submenu_chain() {
    let mut n = nav(MenuBarMode::Bar);
    press(&mut n, Key::E);
    assert_eq!(n.mode, opened(&[1]));
    let with_profile = key_of(letter(&[1], "New Tab with Profile"));
    assert_eq!(press(&mut n, with_profile), MenuKey::Consumed);
    assert_eq!(n.mode, opened(&[1, 1]));
    assert_eq!(
        press(&mut n, Key::Num2),
        MenuKey::Run(Command::NewTabWith(1))
    );
    assert_eq!(n.mode, MenuBarMode::Off);
}

#[test]
fn esc_backs_out_one_level_then_leaves() {
    let mut n = nav(opened(&[0, 1]));
    assert_eq!(press(&mut n, Key::Escape), MenuKey::Consumed);
    assert_eq!(n.mode, opened(&[0]));
    assert_eq!(press(&mut n, Key::Escape), MenuKey::Consumed);
    assert_eq!(n.mode, MenuBarMode::Bar);
    assert_eq!(press(&mut n, Key::Escape), MenuKey::Left);
    assert_eq!(n.mode, MenuBarMode::Off);
}

#[test]
fn unknown_key_is_consumed_and_changes_nothing() {
    let cases: &[(MenuBarMode, Key, Modifiers)] = &[
        // No top menu has q.
        (MenuBarMode::Bar, Key::Q, none()),
        // Nothing in Workspace has z.
        (opened(&[4]), Key::Z, none()),
        // A letter with Ctrl or Alt is not a pick.
        (opened(&[4]), Key::W, Modifiers::CTRL),
        (MenuBarMode::Bar, Key::W, Modifiers::ALT),
        (opened(&[4]), Key::F5, none()),
        (opened(&[4]), Key::Space, none()),
        (opened(&[4]), Key::Backspace, none()),
    ];
    for (mode, key, mods) in cases {
        let mut n = nav(mode.clone());
        n.highlight = Some(0);
        assert_eq!(
            menu_key(&mut n, TOP_MENUS, &open, *key, *mods),
            MenuKey::Consumed,
            "{key:?}"
        );
        assert_eq!(&n.mode, mode, "{key:?}");
        assert_eq!(n.highlight, Some(0), "{key:?}");
    }
}

#[test]
fn disabled_entry_letter_is_consumed() {
    let mut n = nav(opened(&[0]));
    let copy = key_of(letter(&[0], "Copy"));
    assert_eq!(press(&mut n, copy), MenuKey::Consumed);
    assert_eq!(n.mode, opened(&[0]));
    // Enter on the highlighted disabled entry does nothing either.
    n.highlight = Some(0);
    assert_eq!(press(&mut n, Key::Enter), MenuKey::Consumed);
    assert_eq!(n.mode, opened(&[0]));
}

#[test]
fn arrows_and_enter_navigate() {
    let mut n = nav(MenuBarMode::Bar);
    // Down opens the first menu.
    press(&mut n, Key::ArrowDown);
    assert_eq!((n.mode.clone(), n.highlight), (opened(&[0]), None));
    press(&mut n, Key::ArrowDown);
    assert_eq!(n.highlight, Some(0));
    press(&mut n, Key::ArrowDown);
    assert_eq!(n.highlight, Some(1));
    // Right on a submenu opens it.
    press(&mut n, Key::ArrowRight);
    assert_eq!((n.mode.clone(), n.highlight), (opened(&[0, 1]), None));
    press(&mut n, Key::ArrowDown);
    assert_eq!(n.highlight, Some(0));
    // Left closes it, highlighting it in its parent.
    press(&mut n, Key::ArrowLeft);
    assert_eq!((n.mode.clone(), n.highlight), (opened(&[0]), Some(1)));
    // Down skips the separator; Up wraps.
    press(&mut n, Key::ArrowDown);
    assert_eq!(n.highlight, Some(3));
    press(&mut n, Key::ArrowDown);
    assert_eq!(n.highlight, Some(0));
    press(&mut n, Key::ArrowUp);
    assert_eq!(n.highlight, Some(3));
    assert_eq!(
        press(&mut n, Key::Enter),
        MenuKey::Run(Command::Paste(term()))
    );
    assert_eq!(n.mode, MenuBarMode::Off);

    // Left and Right switch top menus, wrapping.
    let mut n = nav(opened(&[4]));
    press(&mut n, Key::ArrowRight);
    assert_eq!(n.mode, opened(&[5]));
    press(&mut n, Key::ArrowRight);
    assert_eq!(n.mode, opened(&[0]));
    press(&mut n, Key::ArrowRight);
    assert_eq!(n.mode, opened(&[1]));
    press(&mut n, Key::ArrowLeft);
    assert_eq!(n.mode, opened(&[0]));

    // In the bar, Left and Right move the highlight; Enter opens it.
    let mut n = nav(MenuBarMode::Bar);
    press(&mut n, Key::ArrowLeft);
    assert_eq!(n.highlight, Some(5));
    press(&mut n, Key::ArrowRight);
    assert_eq!(n.highlight, Some(0));
    press(&mut n, Key::ArrowRight);
    press(&mut n, Key::Enter);
    assert_eq!((n.mode.clone(), n.highlight), (opened(&[1]), None));

    // Esc from a menu highlights it in the bar.
    press(&mut n, Key::Escape);
    assert_eq!((n.mode.clone(), n.highlight), (MenuBarMode::Bar, Some(1)));
}

// ---- Events: the leader chord, the Alt tap, Alt+letter ----

fn bindings() -> Vec<(Chord, Action)> {
    default_bindings()
}

fn outside(_: Pos2) -> bool {
    false
}

fn input(bindings: &[(Chord, Action)], alt_tap: bool, alt_letters: bool) -> MenuInput<'_> {
    MenuInput {
        tops: TOP_MENUS,
        open_entries: &open,
        bindings,
        alt_tap,
        alt_letters,
        inside_menu: &outside,
    }
}

fn key_ev(key: Key, pressed: bool, modifiers: Modifiers) -> Event {
    Event::Key {
        key,
        physical_key: Some(key),
        pressed,
        repeat: false,
        modifiers,
    }
}

fn alt_down() -> Event {
    // On Wayland the modifiers arrive after the key: not yet Alt.
    key_ev(Key::AltLeft, true, none())
}

fn alt_up() -> Event {
    key_ev(Key::AltLeft, false, Modifiers::ALT)
}

fn ctrl_shift() -> Modifiers {
    Modifiers::CTRL | Modifiers::SHIFT
}

#[test]
fn leader_and_tap_toggle_off() {
    let b = bindings();
    let inp = input(&b, true, false);
    let leader = key_ev(Key::Space, true, ctrl_shift());
    assert_eq!(
        b.iter()
            .find(|(_, a)| *a == Action::MenuMode)
            .map(|(c, _)| c),
        Some(&parse_chord("ctrl+shift+space").unwrap())
    );

    for mode in [MenuBarMode::Bar, opened(&[1]), opened(&[1, 1])] {
        let mut n = nav(mode.clone());
        assert_eq!(menu_event(&mut n, &inp, &leader), Some(MenuKey::Left));
        assert_eq!(n.mode, MenuBarMode::Off, "{mode:?}");

        let mut n = nav(mode.clone());
        assert_eq!(
            menu_event(&mut n, &inp, &alt_down()),
            Some(MenuKey::Consumed)
        );
        assert_eq!(menu_event(&mut n, &inp, &alt_up()), Some(MenuKey::Left));
        assert_eq!(n.mode, MenuBarMode::Off, "{mode:?}");
    }

    // Holding the leader repeats it: a repeat does not toggle.
    let mut n = nav(MenuBarMode::Bar);
    let repeat = Event::Key {
        key: Key::Space,
        physical_key: Some(Key::Space),
        pressed: true,
        repeat: true,
        modifiers: ctrl_shift(),
    };
    assert_eq!(menu_event(&mut n, &inp, &repeat), Some(MenuKey::Consumed));
    assert_eq!(n.mode, MenuBarMode::Bar);

    // Off: the tap enters, unless `alt_tap` is off.
    let mut n = MenuNav::default();
    assert_eq!(menu_event(&mut n, &inp, &alt_down()), None);
    assert_eq!(menu_event(&mut n, &inp, &alt_up()), Some(MenuKey::Consumed));
    assert_eq!(n.mode, MenuBarMode::Bar);
    let no_tap = input(&b, false, false);
    let mut n = MenuNav::default();
    assert_eq!(menu_event(&mut n, &no_tap, &alt_down()), None);
    assert_eq!(menu_event(&mut n, &no_tap, &alt_up()), None);
    assert_eq!(n.mode, MenuBarMode::Off);
}

#[test]
fn alt_tap_detects_only_a_lone_tap() {
    let mut t = AltTap::default();
    assert!(!t.feed(&alt_down()));
    assert!(t.feed(&alt_up()));

    // Alt+B (back a word in bash) is not a tap.
    let mut t = AltTap::default();
    t.feed(&alt_down());
    t.feed(&key_ev(Key::B, true, Modifiers::ALT));
    t.feed(&key_ev(Key::B, false, Modifiers::ALT));
    assert!(!t.feed(&alt_up()));

    let mut t = AltTap::default();
    t.feed(&alt_down());
    t.feed(&Event::PointerButton {
        pos: Pos2::ZERO,
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: Modifiers::ALT,
    });
    assert!(!t.feed(&alt_up()));

    let mut t = AltTap::default();
    t.feed(&alt_down());
    t.feed(&Event::MouseWheel {
        unit: egui::MouseWheelUnit::Line,
        delta: egui::vec2(0.0, 1.0),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Unknown,
        modifiers: Modifiers::ALT,
    });
    assert!(!t.feed(&alt_up()));

    // Pointer motion does not count; modifier changes do not either.
    let mut t = AltTap::default();
    t.feed(&alt_down());
    t.feed(&Event::PointerMoved(Pos2::ZERO));
    t.feed(&Event::ModifiersChanged(Modifiers::ALT));
    assert!(t.feed(&key_ev(Key::AltLeft, false, none())));

    // The right Alt key taps too; a release alone is not a tap.
    let mut t = AltTap::default();
    t.feed(&key_ev(Key::AltRight, true, Modifiers::ALT));
    assert!(t.feed(&key_ev(Key::AltRight, false, none())));
    assert!(!t.feed(&alt_up()));
}

#[test]
fn held_letters_and_enter_do_not_repeat_but_arrows_do() {
    let b = bindings();
    let inp = input(&b, true, false);
    let repeat = |key| Event::Key {
        key,
        physical_key: Some(key),
        pressed: true,
        repeat: true,
        modifiers: none(),
    };
    let mut n = nav(MenuBarMode::Bar);
    assert_eq!(
        menu_event(&mut n, &inp, &key_ev(Key::W, true, none())),
        Some(MenuKey::Consumed)
    );
    assert_eq!(n.mode, opened(&[4]));
    // The repeat of the W that opened Workspace must not pick New Window (w).
    assert_eq!(
        menu_event(&mut n, &inp, &repeat(Key::W)),
        Some(MenuKey::Consumed)
    );
    assert_eq!(n.mode, opened(&[4]));
    // Arrows repeat; Enter and Esc do not.
    assert_eq!(
        menu_event(&mut n, &inp, &repeat(Key::ArrowDown)),
        Some(MenuKey::Consumed)
    );
    assert_eq!(n.highlight, Some(0));
    assert_eq!(
        menu_event(&mut n, &inp, &repeat(Key::Enter)),
        Some(MenuKey::Consumed)
    );
    assert_eq!(
        menu_event(&mut n, &inp, &repeat(Key::Escape)),
        Some(MenuKey::Consumed)
    );
    assert_eq!((n.mode.clone(), n.highlight), (opened(&[4]), Some(0)));
}

#[test]
fn alt_with_another_modifier_is_not_a_tap() {
    // Ctrl or Shift held before Alt: the press shows it.
    for other in [Modifiers::CTRL, Modifiers::SHIFT, Modifiers::COMMAND] {
        let mut t = AltTap::default();
        t.feed(&key_ev(Key::AltLeft, true, other));
        assert!(
            !t.feed(&key_ev(Key::AltLeft, false, other | Modifiers::ALT)),
            "{other:?}"
        );
    }
    // Pressed during the tap: a modifier change shows it, even with no
    // key event (the Shift key's own event would disarm anyway).
    let mut t = AltTap::default();
    t.feed(&alt_down());
    t.feed(&Event::ModifiersChanged(Modifiers::ALT | Modifiers::SHIFT));
    t.feed(&Event::ModifiersChanged(Modifiers::ALT));
    assert!(!t.feed(&alt_up()));
    // Seen only on the release.
    let mut t = AltTap::default();
    t.feed(&alt_down());
    assert!(!t.feed(&key_ev(
        Key::AltLeft,
        false,
        Modifiers::ALT | Modifiers::CTRL
    )));
}

#[test]
fn altgr_is_not_a_tap() {
    // AltGr sends the right Alt key code, but never the Alt modifier.
    let mut t = AltTap::default();
    t.feed(&key_ev(Key::AltRight, true, none()));
    t.feed(&Event::ModifiersChanged(none()));
    assert!(!t.feed(&key_ev(Key::AltRight, false, none())));
}

#[test]
fn alt_tab_away_is_not_a_tap() {
    let mut t = AltTap::default();
    t.feed(&alt_down());
    t.reset();
    assert!(!t.feed(&alt_up()));

    // Focus loss as an event does the same.
    let mut t = AltTap::default();
    t.feed(&alt_down());
    t.feed(&Event::WindowFocused(false));
    t.feed(&Event::WindowFocused(true));
    assert!(!t.feed(&alt_up()));
}

#[test]
fn alt_letter_opens_only_top_letters() {
    assert_eq!(alt_letter_opens(TOP_MENUS, Key::T, Modifiers::ALT), Some(3));
    assert_eq!(alt_letter_opens(TOP_MENUS, Key::W, Modifiers::ALT), Some(4));
    assert_eq!(alt_letter_opens(TOP_MENUS, Key::N, Modifiers::ALT), None);
    assert_eq!(alt_letter_opens(TOP_MENUS, Key::Q, Modifiers::ALT), None);
    assert_eq!(
        alt_letter_opens(TOP_MENUS, Key::T, Modifiers::ALT | Modifiers::SHIFT),
        None
    );
    assert_eq!(
        alt_letter_opens(TOP_MENUS, Key::T, Modifiers::ALT | Modifiers::CTRL),
        None
    );
    assert_eq!(alt_letter_opens(TOP_MENUS, Key::T, none()), None);
}

#[test]
fn alt_letters_open_the_new_menus() {
    for (key, index) in [
        (Key::F, Some(0)),
        (Key::E, Some(1)),
        (Key::P, Some(2)),
        (Key::T, Some(3)),
        (Key::V, None),
        (Key::A, None),
    ] {
        assert_eq!(
            alt_letter_opens(TOP_MENUS, key, Modifiers::ALT),
            index,
            "{key:?}"
        );
    }
}

#[test]
fn alt_letters_open_menus_only_when_on() {
    let b = bindings();
    let alt_f = key_ev(Key::F, true, Modifiers::ALT);
    let mut n = MenuNav::default();
    assert_eq!(menu_event(&mut n, &input(&b, true, false), &alt_f), None);
    assert_eq!(n.mode, MenuBarMode::Off);
    assert_eq!(
        menu_event(&mut n, &input(&b, true, true), &alt_f),
        Some(MenuKey::Consumed)
    );
    assert_eq!(n.mode, opened(&[0]));
}

#[test]
fn a_click_outside_the_menus_leaves() {
    let b = bindings();
    let click = Event::PointerButton {
        pos: Pos2::new(5.0, 5.0),
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: none(),
    };
    let mut n = nav(opened(&[1]));
    let inside = |_: Pos2| true;
    let inp = MenuInput {
        inside_menu: &inside,
        ..input(&b, true, false)
    };
    // Inside: egui handles the click; the mode stays.
    assert_eq!(menu_event(&mut n, &inp, &click), None);
    assert_eq!(n.mode, opened(&[1]));
    // Outside: the mode ends, and the click goes on as usual.
    assert_eq!(menu_event(&mut n, &input(&b, true, false), &click), None);
    assert_eq!(n.mode, MenuBarMode::Off);
}
