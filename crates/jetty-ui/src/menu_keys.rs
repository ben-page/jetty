//! Menu mode: the menu bar driven from the keyboard.
//!
//! Pure: it reads egui's input types but draws nothing. The leader chord
//! (`menu_mode`, Ctrl+Shift+Space by default) or a lone Alt tap enters menu
//! mode; then a top menu's letter opens it, an entry's letter runs it (or
//! opens its submenu), and Esc backs out one level. While menu mode is on,
//! every key and every `Text` event belongs to it, so nothing reaches a
//! terminal.

use egui::{Event, Key, Modifiers, Pos2};
use jetty_config::{Action, Chord};

use crate::menu_tree::{Entry, EntryKind, TopMenu};
use crate::menus::Command;

/// Where menu mode is.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum MenuBarMode {
    /// Menu mode is off: keys go to the terminal.
    #[default]
    Off,
    /// The bar shows its letters; no menu is open.
    Bar,
    /// A menu is open: the path of indexes, the top menu first, then the
    /// entry index of each open submenu.
    Open(Vec<usize>),
}

/// Menu mode's state: where it is, the highlighted entry, and what the
/// Alt key and the last key that ended the mode left behind.
#[derive(Debug, Default)]
pub struct MenuNav {
    /// Where menu mode is.
    pub mode: MenuBarMode,
    /// The highlighted entry of the deepest open level (`Open`), or the
    /// highlighted top menu (`Bar`); moved by the arrows.
    pub highlight: Option<usize>,
    tap: AltTap,
    /// A key just ended menu mode: the `Text` and key repeats it still
    /// produces are swallowed until the next fresh key press.
    swallow: bool,
}

/// What one key press did in menu mode.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MenuKey {
    /// Used by menu mode (or ignored); menu mode stays on.
    Consumed,
    /// Run this command; menu mode has ended.
    Run(Command),
    /// Menu mode ended by this key.
    Left,
}

/// Detects a lone Alt tap: Alt pressed then released with no other key,
/// pointer button or wheel event between, no Ctrl, Shift or Command held at
/// any point, and with the Alt modifier seen at some point (`AltGr` sends
/// the right Alt key code without it).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AltTap {
    /// Alt is down and nothing else has happened since.
    armed: bool,
    /// The Alt modifier was reported while armed.
    alt_seen: bool,
}

impl AltTap {
    /// Feeds one event; `true` when it completes a lone tap (the release).
    ///
    /// The Alt key's own events are told by `key` (egui-winit falls back to
    /// the physical key, `AltLeft`/`AltRight`); whether their `modifiers`
    /// already show Alt depends on the platform's event order, so any Alt
    /// modifier seen from press to release counts.
    pub fn feed(&mut self, ev: &Event) -> bool {
        match ev {
            Event::Key {
                key: Key::AltLeft | Key::AltRight,
                pressed,
                repeat,
                modifiers,
                ..
            } => {
                if *pressed {
                    if !*repeat {
                        *self = Self {
                            armed: !other_modifier(*modifiers),
                            alt_seen: modifiers.alt,
                        };
                    }
                    false
                } else {
                    let tap = self.armed
                        && (self.alt_seen || modifiers.alt)
                        && !other_modifier(*modifiers);
                    self.reset();
                    tap
                }
            }
            Event::ModifiersChanged(m) => {
                if other_modifier(*m) {
                    self.reset();
                } else {
                    self.alt_seen |= self.armed && m.alt;
                }
                false
            }
            Event::Key { .. }
            | Event::Text(_)
            | Event::Ime(_)
            | Event::Paste(_)
            | Event::Copy
            | Event::Cut
            | Event::PointerButton { .. }
            | Event::MouseWheel { .. }
            | Event::WindowFocused(_) => {
                self.reset();
                false
            }
            _ => false,
        }
    }

    /// Forgets a press in progress (focus lost: the release may never come,
    /// as with Alt+Tab).
    pub fn reset(&mut self) {
        *self = Self::default();
    }
}

/// Ctrl, Shift or Command held: Alt with it is part of a chord, not a tap.
fn other_modifier(m: Modifiers) -> bool {
    m.ctrl || m.shift || m.command || m.mac_cmd
}

/// With `alt_letters` on, Alt plus a top menu's letter opens that menu:
/// `Some(index)`. Alt only: with Ctrl or Shift as well it is a shortcut.
#[must_use]
pub fn alt_letter_opens(tops: &[TopMenu], key: Key, mods: Modifiers) -> Option<usize> {
    if !mods.alt || mods.ctrl || mods.shift || mods.mac_cmd {
        return None;
    }
    let c = key_char(key)?;
    tops.iter().position(|t| t.letter == c)
}

/// The lowercase letter or digit `key` types, if it is one.
fn key_char(key: Key) -> Option<char> {
    let mut name = key.name().chars();
    match (name.next(), name.next()) {
        (Some(c), None) if c.is_ascii_alphanumeric() => Some(c.to_ascii_lowercase()),
        _ => None,
    }
}

/// The letter a key press picks with: a letter or digit, with or without
/// Shift, and no other modifier.
fn pick_char(key: Key, mods: Modifiers) -> Option<char> {
    if mods.alt || mods.ctrl || mods.mac_cmd {
        return None;
    }
    key_char(key)
}

/// Whether an entry can be highlighted (not a separator or a note).
fn selectable(e: &Entry) -> bool {
    !matches!(e.kind, EntryKind::Separator | EntryKind::Note)
}

/// The next selectable index after `from` (before it with `back`),
/// wrapping; from `None`, the first (or last).
fn step(entries: &[Entry], from: Option<usize>, back: bool) -> Option<usize> {
    let n = entries.len();
    if n == 0 {
        return None;
    }
    let mut i = from;
    for _ in 0..n {
        let next = wrap(i, n, back);
        if entries.get(next).is_some_and(selectable) {
            return Some(next);
        }
        i = Some(next);
    }
    None
}

/// One key press in menu mode (`mode != Off`; with it off nothing
/// changes and the key is `Consumed`).
///
/// Letters and digits, with or without Shift and with no other modifier,
/// pick the entry with that letter in the open level (the top menus in
/// `Bar`): a submenu opens, a command returns `Run` and ends the mode, a
/// disabled entry is `Consumed`. Esc goes back one level (`Open([i])` →
/// `Bar`, `Bar` → `Off` = `Left`). Up/Down move `highlight` and Enter
/// activates it; Left/Right switch top menus, or close/open a submenu.
/// Every other key is `Consumed`. The leader chord, the Alt tap and key
/// repeats (only the arrows' act) are [`menu_event`]'s.
///
/// `open_entries(path)` gives the entries of the level `path` opens.
pub fn menu_key(
    nav: &mut MenuNav,
    tops: &[TopMenu],
    open_entries: &dyn Fn(&[usize]) -> Vec<Entry>,
    key: Key,
    mods: Modifiers,
) -> MenuKey {
    match std::mem::take(&mut nav.mode) {
        MenuBarMode::Off => MenuKey::Consumed,
        MenuBarMode::Bar => {
            nav.mode = MenuBarMode::Bar;
            bar_key(nav, tops, key, mods)
        }
        MenuBarMode::Open(mut path) => {
            let out = open_key(nav, &mut path, tops.len(), open_entries, key, mods);
            if out == MenuKey::Consumed && nav.mode == MenuBarMode::Off {
                nav.mode = MenuBarMode::Open(path);
            }
            out
        }
    }
}

/// [`menu_key`] in `Bar`: letters and arrows over the top menus.
fn bar_key(nav: &mut MenuNav, tops: &[TopMenu], key: Key, mods: Modifiers) -> MenuKey {
    let n = tops.len();
    match key {
        Key::Escape => {
            nav.leave();
            return MenuKey::Left;
        }
        Key::ArrowLeft | Key::ArrowRight if n > 0 => {
            nav.highlight = Some(wrap(nav.highlight, n, key == Key::ArrowLeft));
        }
        Key::ArrowDown | Key::Enter if n > 0 => {
            nav.open(nav.highlight.filter(|&i| i < n).unwrap_or(0));
        }
        _ => {
            if let Some(i) =
                pick_char(key, mods).and_then(|c| tops.iter().position(|t| t.letter == c))
            {
                nav.open(i);
            }
        }
    }
    MenuKey::Consumed
}

/// [`menu_key`] in `Open(path)`. `nav.mode` is `Off` on entry; it is left
/// `Off` when the caller should store `path` back as the open path, and
/// set (to `Bar`, or `Off` by a run) otherwise.
fn open_key(
    nav: &mut MenuNav,
    path: &mut Vec<usize>,
    n_tops: usize,
    open_entries: &dyn Fn(&[usize]) -> Vec<Entry>,
    key: Key,
    mods: Modifiers,
) -> MenuKey {
    let entries = open_entries(path);
    let h = nav.highlight;
    let top = path.first().copied().filter(|_| n_tops > 0);
    match key {
        Key::Escape | Key::ArrowLeft if path.len() > 1 => nav.highlight = path.pop(),
        Key::Escape => {
            nav.mode = MenuBarMode::Bar;
            nav.highlight = top;
        }
        Key::ArrowDown | Key::ArrowUp => {
            nav.highlight = step(&entries, h, key == Key::ArrowUp).or(h);
        }
        Key::ArrowRight => {
            let sub = h.filter(|&i| {
                entries
                    .get(i)
                    .is_some_and(|e| matches!(e.kind, EntryKind::Submenu(_)))
            });
            if let Some(i) = sub {
                path.push(i);
                nav.highlight = None;
            } else if let Some(top) = top {
                *path = vec![wrap(Some(top), n_tops, false)];
                nav.highlight = None;
            }
        }
        Key::ArrowLeft => {
            if let Some(top) = top {
                *path = vec![wrap(Some(top), n_tops, true)];
                nav.highlight = None;
            }
        }
        Key::Enter => {
            if let Some(i) = h {
                return activate(nav, path, &entries, i);
            }
        }
        _ => {
            let hit =
                pick_char(key, mods).and_then(|c| entries.iter().position(|e| e.letter == Some(c)));
            if let Some(i) = hit {
                return activate(nav, path, &entries, i);
            }
        }
    }
    MenuKey::Consumed
}

/// The index after `from` (before it with `back`) among `n`, wrapping;
/// from `None`, the first (or last). `n` must not be 0.
fn wrap(from: Option<usize>, n: usize, back: bool) -> usize {
    match (from, back) {
        (None, false) => 0,
        (None, true) => n - 1,
        (Some(i), false) => (i + 1) % n,
        (Some(i), true) => (i + n - 1) % n,
    }
}

/// Picks entry `i` of the open level: a submenu opens (onto `path`), a
/// command, check or radio choice runs and ends the mode, anything else (a
/// disabled entry) is `Consumed`.
fn activate(nav: &mut MenuNav, path: &mut Vec<usize>, entries: &[Entry], i: usize) -> MenuKey {
    match entries.get(i).map(|e| &e.kind) {
        Some(EntryKind::Submenu(_)) => {
            path.push(i);
            nav.highlight = None;
            MenuKey::Consumed
        }
        Some(
            EntryKind::Command {
                command,
                enabled: true,
            }
            | EntryKind::Check {
                command,
                enabled: true,
                ..
            }
            | EntryKind::Radio { command, .. },
        ) => {
            nav.leave();
            MenuKey::Run(*command)
        }
        _ => MenuKey::Consumed,
    }
}

/// What [`menu_event`] needs besides the event.
pub struct MenuInput<'a> {
    /// The bar's menus, in order.
    pub tops: &'a [TopMenu],
    /// The entries of the level a path opens (see [`menu_key`]).
    pub open_entries: &'a dyn Fn(&[usize]) -> Vec<Entry>,
    /// The shortcuts, to find the `menu_mode` chord.
    pub bindings: &'a [(Chord, Action)],
    /// A lone Alt tap enters menu mode (`[menus] alt_tap`).
    pub alt_tap: bool,
    /// Alt plus a top menu's letter opens it (`[menus] alt_letters`).
    pub alt_letters: bool,
    /// Whether a point is inside an open menu (a click elsewhere leaves).
    pub inside_menu: &'a dyn Fn(Pos2) -> bool,
}

/// One input event, seen before anything else routes it. `None`: not menu
/// mode's, route it as usual. `Some`: menu mode used it (every key and
/// `Text` while the mode is on, and the ones that enter it).
///
/// Enters on a lone Alt tap (with `alt_tap`) or Alt+letter (with
/// `alt_letters`); the leader chord enters through the normal shortcut
/// path. Leaves on the leader chord or an Alt tap while on, on focus loss,
/// and on a pointer press outside the open menus.
pub fn menu_event(nav: &mut MenuNav, input: &MenuInput<'_>, ev: &Event) -> Option<MenuKey> {
    let tap = nav.tap.feed(ev);
    match ev {
        Event::WindowFocused(false) => {
            nav.leave();
            return None;
        }
        Event::PointerButton {
            pos, pressed: true, ..
        } if nav.is_on() && !(input.inside_menu)(*pos) => {
            nav.leave();
            return None;
        }
        _ => {}
    }
    if tap {
        if nav.is_on() {
            nav.leave();
            return Some(MenuKey::Left);
        }
        if input.alt_tap {
            nav.enter();
            return Some(MenuKey::Consumed);
        }
        return None;
    }
    if !nav.is_on() {
        return off_event(nav, input, ev);
    }
    match ev {
        Event::Key {
            key,
            physical_key,
            pressed: true,
            repeat,
            modifiers,
        } => {
            let leader =
                crate::shortcuts::match_action(input.bindings, *key, *physical_key, *modifiers)
                    == Some(Action::MenuMode);
            // A held key repeats: only the arrows act on repeats, so holding
            // the letter that opened a menu never picks its entry.
            let arrow = matches!(
                key,
                Key::ArrowUp | Key::ArrowDown | Key::ArrowLeft | Key::ArrowRight
            );
            if *repeat && !arrow {
                return Some(MenuKey::Consumed);
            }
            let out = if leader {
                nav.leave();
                MenuKey::Left
            } else if let Some(i) = alt_letter(input, *key, *modifiers) {
                nav.open(i);
                MenuKey::Consumed
            } else {
                menu_key(nav, input.tops, input.open_entries, *key, *modifiers)
            };
            nav.swallow = !nav.is_on();
            Some(out)
        }
        Event::Key { .. } | Event::Text(_) | Event::Ime(_) => Some(MenuKey::Consumed),
        _ => None,
    }
}

/// An event while menu mode is off: swallows what the key that ended the
/// mode still produces, and opens a menu on Alt+letter (`alt_letters`).
fn off_event(nav: &mut MenuNav, input: &MenuInput<'_>, ev: &Event) -> Option<MenuKey> {
    if nav.swallow {
        match ev {
            Event::Text(_) | Event::Key { repeat: true, .. } => return Some(MenuKey::Consumed),
            Event::Key { pressed: true, .. } => nav.swallow = false,
            _ => {}
        }
    }
    if let Event::Key {
        key,
        pressed: true,
        repeat: false,
        modifiers,
        ..
    } = ev
        && let Some(i) = alt_letter(input, *key, *modifiers)
    {
        nav.open(i);
        return Some(MenuKey::Consumed);
    }
    None
}

/// [`alt_letter_opens`] when `alt_letters` is on.
fn alt_letter(input: &MenuInput<'_>, key: Key, mods: Modifiers) -> Option<usize> {
    if input.alt_letters {
        alt_letter_opens(input.tops, key, mods)
    } else {
        None
    }
}

impl MenuNav {
    /// Whether menu mode is on.
    #[must_use]
    pub fn is_on(&self) -> bool {
        self.mode != MenuBarMode::Off
    }

    /// Enters menu mode at the bar.
    pub fn enter(&mut self) {
        self.mode = MenuBarMode::Bar;
        self.highlight = None;
    }

    /// Opens the top menu at `index`.
    pub fn open(&mut self, index: usize) {
        self.mode = MenuBarMode::Open(vec![index]);
        self.highlight = None;
    }

    /// Leaves menu mode.
    pub fn leave(&mut self) {
        self.mode = MenuBarMode::Off;
        self.highlight = None;
    }

    /// Forgets an Alt press in progress (focus lost, a dialog opened).
    pub fn reset_tap(&mut self) {
        self.tap.reset();
    }
}

#[cfg(test)]
mod tests;
