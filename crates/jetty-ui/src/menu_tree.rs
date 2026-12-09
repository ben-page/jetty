//! The menu bar as data (D3): the top menus by noun, each menu's entries,
//! and the chord letters that pick them from the keyboard.
//!
//! Pure: no egui types. `menus` builds the entries from the window's state
//! and draws them; menu mode walks the same tree with letters.
//!
//! Letters are auto-derived and stable: an explicit `key` wins, then the
//! first free word-start letter of the label, then any free letter, then a
//! free digit. A snapshot test in `menus` pins every built-in letter.

use std::ops::Range;

use crate::menus::Command;

/// Which menu of the bar a [`TopMenu`] is, so building its entries is an
/// exhaustive match.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuId {
    /// The palette, settings, closing the window and quitting.
    File,
    /// Copy, paste, find, select mode and the font size.
    Edit,
    /// The focused pane: split, resize, move, activity panel, close.
    Pane,
    /// Tabs: new, rename, close, move, reopen, the tab bar's look.
    Tab,
    /// The workspace: switching, moving tabs, the scratch terminal.
    Workspace,
    /// Windows: new, and the Overview.
    Window,
    /// Keyboard shortcuts, the user guides, About.
    Help,
}

/// A menu in the bar: its title and the letter that opens it in menu mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TopMenu {
    /// Which menu this is.
    pub id: MenuId,
    /// The title shown in the bar.
    pub title: &'static str,
    /// The lowercase letter that opens it.
    pub letter: char,
}

/// The bar, in order (D3): File `f`, Edit `e`, Pane `p`, Tab `t`,
/// Workspace `w`, Window `n`, Help `h`.
pub const TOP_MENUS: &[TopMenu] = &[
    TopMenu {
        id: MenuId::File,
        title: "File",
        letter: 'f',
    },
    TopMenu {
        id: MenuId::Edit,
        title: "Edit",
        letter: 'e',
    },
    TopMenu {
        id: MenuId::Pane,
        title: "Pane",
        letter: 'p',
    },
    TopMenu {
        id: MenuId::Tab,
        title: "Tab",
        letter: 't',
    },
    TopMenu {
        id: MenuId::Workspace,
        title: "Workspace",
        letter: 'w',
    },
    TopMenu {
        id: MenuId::Window,
        title: "Window",
        letter: 'n',
    },
    TopMenu {
        id: MenuId::Help,
        title: "Help",
        letter: 'h',
    },
];

/// One line of a menu.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    /// What the entry says.
    pub label: String,
    /// An explicit letter, which wins over the derived one unless an
    /// earlier entry already claimed it.
    pub key: Option<char>,
    /// The letter that picks the entry, filled by [`assign_letters`].
    pub letter: Option<char>,
    /// The direct shortcut, as "Ctrl+Shift+T".
    pub shortcut: Option<String>,
    /// What the entry is.
    pub kind: EntryKind,
}

/// What a menu entry is.
#[derive(Clone, Debug, PartialEq)]
pub enum EntryKind {
    /// Runs a command.
    Command {
        /// The command.
        command: Command,
        /// Whether it can run now (shown greyed out when not).
        enabled: bool,
    },
    /// One choice of several, with a mark on the current one.
    Radio {
        /// The command that makes this the choice.
        command: Command,
        /// Whether this is the current choice.
        selected: bool,
    },
    /// Turns something on or off, with a check mark while it is on.
    Check {
        /// The command that flips it.
        command: Command,
        /// Whether it is on.
        checked: bool,
        /// Whether it can run now (shown greyed out when not).
        enabled: bool,
    },
    /// Opens a submenu.
    Submenu(Vec<Entry>),
    /// A line between groups.
    Separator,
    /// Greyed-out text that does nothing ("Nothing closed yet").
    Note,
}

impl Entry {
    fn new(label: impl Into<String>, kind: EntryKind) -> Self {
        Self {
            label: label.into(),
            key: None,
            letter: None,
            shortcut: None,
            kind,
        }
    }

    /// An enabled entry that runs `command`.
    #[must_use]
    pub fn command(label: impl Into<String>, command: Command) -> Self {
        Self::new(
            label,
            EntryKind::Command {
                command,
                enabled: true,
            },
        )
    }

    /// A radio choice that runs `command`.
    #[must_use]
    pub fn radio(label: impl Into<String>, command: Command, selected: bool) -> Self {
        Self::new(label, EntryKind::Radio { command, selected })
    }

    /// An enabled on/off entry that runs `command`.
    #[must_use]
    pub fn check(label: impl Into<String>, command: Command, checked: bool) -> Self {
        Self::new(
            label,
            EntryKind::Check {
                command,
                checked,
                enabled: true,
            },
        )
    }

    /// An entry that opens a submenu of `entries`.
    #[must_use]
    pub fn submenu(label: impl Into<String>, entries: Vec<Entry>) -> Self {
        Self::new(label, EntryKind::Submenu(entries))
    }

    /// A line between groups.
    #[must_use]
    pub fn separator() -> Self {
        Self::new(String::new(), EntryKind::Separator)
    }

    /// Greyed-out text that does nothing.
    #[must_use]
    pub fn note(label: impl Into<String>) -> Self {
        Self::new(label, EntryKind::Note)
    }

    /// Sets an explicit letter (`None` leaves it derived).
    #[must_use]
    pub fn key(mut self, key: impl Into<Option<char>>) -> Self {
        self.key = key.into();
        self
    }

    /// Sets the direct shortcut text, if there is one.
    #[must_use]
    pub fn shortcut(mut self, shortcut: Option<String>) -> Self {
        self.shortcut = shortcut;
        self
    }

    /// Enables or disables a command or check entry (other kinds are
    /// unchanged).
    #[must_use]
    pub fn enabled(mut self, on: bool) -> Self {
        if let EntryKind::Command { enabled, .. } | EntryKind::Check { enabled, .. } =
            &mut self.kind
        {
            *enabled = on;
        }
        self
    }

    /// Whether the entry can carry a letter (not a separator or a note).
    fn takes_letter(&self) -> bool {
        !matches!(self.kind, EntryKind::Separator | EntryKind::Note)
    }
}

/// Fills `letter` for every entry, recursively: explicit `key`s first (a
/// repeated explicit key falls back to auto), then for each entry in order
/// the first free character among its words' first letters, then any letter
/// of the label, then digits 1–9, 0. Letters are lowercase ASCII;
/// separators and notes get none. Past 36 entries a level can run out, and
/// the rest get none.
pub fn assign_letters(entries: &mut [Entry]) {
    let mut taken: Vec<char> = Vec::with_capacity(entries.len());
    for e in entries.iter_mut() {
        e.letter = None;
        if !e.takes_letter() {
            continue;
        }
        let key = e
            .key
            .map(|k| k.to_ascii_lowercase())
            .filter(|k| k.is_ascii_lowercase() || k.is_ascii_digit());
        if let Some(k) = key.filter(|k| !taken.contains(k)) {
            e.letter = Some(k);
            taken.push(k);
        }
    }
    for e in entries.iter_mut() {
        if let EntryKind::Submenu(sub) = &mut e.kind {
            assign_letters(sub);
        }
        if e.letter.is_some() || !e.takes_letter() {
            continue;
        }
        let word_starts = e.label.split_whitespace().filter_map(|w| w.chars().next());
        let letters = e.label.chars();
        let digits = "1234567890".chars();
        e.letter = word_starts
            .chain(letters)
            .filter(char::is_ascii_alphabetic)
            .map(|c| c.to_ascii_lowercase())
            .chain(digits)
            .find(|c| !taken.contains(c));
        if let Some(c) = e.letter {
            taken.push(c);
        }
    }
}

/// Keys for a dynamic list: 1..9, 0, then a..z; `None` past 36.
#[must_use]
pub fn list_key(index: usize) -> Option<char> {
    const KEYS: &[u8; 36] = b"1234567890abcdefghijklmnopqrstuvwxyz";
    KEYS.get(index).map(|&b| char::from(b))
}

/// Where `letter` sits in `label`, to underline it: the first word start
/// that matches (ignoring case), else the first match anywhere. `None` when
/// the label lacks it (a list key such as `1`).
#[must_use]
pub fn letter_span(label: &str, letter: char) -> Option<Range<usize>> {
    let matches = |c: char| c.to_ascii_lowercase() == letter;
    let mut word_start = true;
    let mut first = None;
    for (i, c) in label.char_indices() {
        if matches(c) {
            let span = i..i + c.len_utf8();
            if word_start {
                return Some(span);
            }
            first.get_or_insert(span);
        }
        word_start = c.is_whitespace();
    }
    first
}

#[cfg(test)]
mod tests {
    use super::*;

    fn letters(entries: &[Entry]) -> Vec<Option<char>> {
        entries.iter().map(|e| e.letter).collect()
    }

    fn cmd(label: &str) -> Entry {
        Entry::command(label, Command::NewTab)
    }

    #[test]
    fn explicit_letters_win_and_autos_fill_gaps() {
        let mut e = vec![cmd("New Tab").key('n'), cmd("New Window"), cmd("Notes")];
        assign_letters(&mut e);
        assert_eq!(letters(&e), [Some('n'), Some('w'), Some('o')]);

        // An explicit key claims its letter before any auto entry, even a
        // later one: "Copy" cannot take `c`, so it takes `o`.
        let mut e = vec![cmd("Copy"), cmd("Close").key('c'), cmd("Open")];
        assign_letters(&mut e);
        assert_eq!(letters(&e), [Some('o'), Some('c'), Some('p')]);

        // Explicit keys are lowercased; word starts are tried in order.
        let mut e = vec![
            cmd("Split Right").key('S'),
            cmd("Split Down"),
            cmd("Select All"),
        ];
        assign_letters(&mut e);
        assert_eq!(letters(&e), [Some('s'), Some('d'), Some('a')]);
    }

    #[test]
    fn letters_fall_back_to_any_letter_then_digits() {
        // "ab" takes its word start a, "ba" its word start b. "Ab" and "BA"
        // find every letter taken and take digits; "…" has no letter at all.
        let mut e = vec![cmd("ab"), cmd("ba"), cmd("Ab"), cmd("BA"), cmd("…")];
        assign_letters(&mut e);
        assert_eq!(
            letters(&e),
            [Some('a'), Some('b'), Some('1'), Some('2'), Some('3')]
        );
    }

    #[test]
    fn a_level_can_run_out_of_letters() {
        let mut e: Vec<Entry> = (0..37).map(|_| cmd("x")).collect();
        assign_letters(&mut e);
        assert_eq!(e[0].letter, Some('x'));
        assert_eq!(e[1].letter, Some('1'));
        assert_eq!(e[9].letter, Some('9'));
        assert_eq!(e[10].letter, Some('0'));
        // Only 11 distinct characters are reachable from "x".
        assert_eq!(e[11].letter, None);
        assert_eq!(e[36].letter, None);
    }

    #[test]
    fn repeated_explicit_key_falls_back_to_auto() {
        let mut e = vec![cmd("Move Left").key('h'), cmd("Hide").key('h')];
        assign_letters(&mut e);
        // "Hide": h is taken, no other word, so its next free letter, i.
        assert_eq!(letters(&e), [Some('h'), Some('i')]);
    }

    #[test]
    fn explicit_key_that_is_not_a_letter_or_digit_falls_back_to_auto() {
        let mut e = vec![cmd("Paste").key('+')];
        assign_letters(&mut e);
        assert_eq!(letters(&e), [Some('p')]);
    }

    #[test]
    fn assignment_is_deterministic() {
        let build = || {
            vec![
                cmd("New Tab"),
                cmd("Move Tab Left").key('h'),
                cmd("Rename Tab…"),
                Entry::separator(),
                cmd("Recently Closed"),
            ]
        };
        let mut a = build();
        let mut b = build();
        assign_letters(&mut a);
        assign_letters(&mut b);
        assert_eq!(a, b);

        // Appending an entry (even one with a clashing explicit key) never
        // changes an earlier entry with an explicit key.
        let mut c = build();
        c.push(cmd("Hello").key('h'));
        c.push(cmd("Anything"));
        assign_letters(&mut c);
        assert_eq!(c[1].letter, Some('h'));
        assert_eq!(c[5].letter, Some('e'));
    }

    #[test]
    fn separators_and_notes_get_no_letter() {
        let mut e = vec![
            Entry::note("Nothing closed yet"),
            Entry::separator(),
            cmd("New Tab"),
        ];
        assign_letters(&mut e);
        // The note does not hold `n` back from New Tab.
        assert_eq!(letters(&e), [None, None, Some('n')]);
    }

    #[test]
    fn submenus_are_lettered_independently() {
        let mut e = vec![
            cmd("Wrap"),
            Entry::submenu(
                "Tab Style",
                vec![
                    Entry::radio("Wrap", Command::NewTab, true),
                    Entry::radio("Scroll", Command::NewTab, false),
                ],
            ),
        ];
        assign_letters(&mut e);
        assert_eq!(letters(&e), [Some('w'), Some('t')]);
        let EntryKind::Submenu(sub) = &e[1].kind else {
            panic!("not a submenu");
        };
        // `w` is taken in the parent but free in the submenu.
        assert_eq!(letters(sub), [Some('w'), Some('s')]);
    }

    #[test]
    fn list_key_runs_digits_then_letters() {
        assert_eq!(list_key(0), Some('1'));
        assert_eq!(list_key(8), Some('9'));
        assert_eq!(list_key(9), Some('0'));
        assert_eq!(list_key(10), Some('a'));
        assert_eq!(list_key(35), Some('z'));
        assert_eq!(list_key(36), None);
        assert_eq!(list_key(usize::MAX), None);
    }

    #[test]
    fn letter_span_prefers_word_starts() {
        assert_eq!(letter_span("Close Other Tabs", 'o'), Some(6..7));
        assert_eq!(letter_span("Resize Panes", 'e'), Some(1..2));
        assert_eq!(letter_span("New Tab", 'n'), Some(0..1));
        assert_eq!(letter_span("Command Palette…", 'p'), Some(8..9));
        assert_eq!(letter_span(">_  Shell", '1'), None);
        // Byte offsets, not char offsets.
        assert_eq!(letter_span("é x", 'x'), Some(3..4));
    }
}
