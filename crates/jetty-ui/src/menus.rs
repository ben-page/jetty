//! The menu bar and the right-click menus of tabs, panes and the scratch
//! terminal (spec §6.3). Menus only report the [`Command`] the user picked;
//! the app carries it out.
//!
//! The bar's menus are arranged by noun (D3): Terminal, Tab, Workspace,
//! Window, View. Each is built as [`Entry`] data by [`menu_entries`], with
//! chord letters from [`crate::menu_tree`], and drawn from that data.

use egui::text::{LayoutJob, TextFormat};
use egui::{Button, Color32, Stroke, Ui};
use jetty_config::{Action, Chord, Profile, TabStyle};
use jetty_core::FocusDir;
use jetty_protocol::{SessionId, SessionView, SplitDir, TerminalId};

use crate::menu_tree::{
    Entry, EntryKind, TOP_MENUS, TopMenu, assign_letters, letter_span, list_key,
};

/// Something the user asked for through a menu, the tab bar or a shortcut.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Command {
    /// Open a tab with the default profile (in the focused terminal's
    /// folder when the profile starts in the current folder).
    NewTab,
    /// Open a tab with the profile at this index of the settings' profiles.
    NewTabWith(usize),
    /// Open a window on a new workspace (its tab in the focused terminal's
    /// folder).
    NewWindow,
    /// Split a terminal.
    Split(TerminalId, SplitDir),
    /// Close a terminal (asks first if a program is running in it).
    CloseTerminal(TerminalId),
    /// Detach and close this window; the workspace keeps running.
    CloseWindow,
    /// End every terminal and stop the server.
    QuitAll,
    /// Copy the selection.
    Copy,
    /// Paste the clipboard into a terminal.
    Paste(TerminalId),
    /// Select everything in a terminal, scrollback included.
    SelectAll(TerminalId),
    /// Font size up.
    FontBigger,
    /// Font size down.
    FontSmaller,
    /// Font size back to the configured one.
    FontReset,
    /// Change how the tab bar handles overflow.
    SetTabStyle(TabStyle),
    /// Reopen a recently closed session (asking first whether to run its
    /// last command again, when it has one).
    ReopenClosed(SessionId),
    /// Activate the tab at an index.
    SelectTab(usize),
    /// Move a tab.
    MoveTab {
        /// Current index.
        from: usize,
        /// New index.
        to: usize,
    },
    /// Close the tab at an index (asks first if a program is running in it).
    CloseTab(usize),
    /// Close every tab but this one.
    CloseOtherTabs(usize),
    /// Start renaming the tab at an index.
    RenameTab(usize),
    /// Open the command palette.
    OpenPalette,
    /// Show or hide the scratch terminal.
    ToggleScratch,
    /// Turn the scratch terminal into a tab.
    PromoteScratch,
    /// Move the tab at an index into a new window (with one tab, a notice
    /// says so instead).
    MoveTabToNewWindow(usize),
    /// Enter resize mode: arrows move the focused pane's edges.
    ResizeMode,
    /// Move the focused pane's edge one cell this way.
    Resize(FocusDir),
}

/// What the menus need to know about the window.
pub struct MenuContext<'a> {
    /// The focused pane, if any (what splits act on).
    pub focused: Option<TerminalId>,
    /// The terminal the keyboard drives: the scratch terminal when it has
    /// focus, else the focused pane (what Close Pane, Paste and Select All
    /// act on).
    pub key_target: Option<TerminalId>,
    /// Recently closed sessions, newest first.
    pub closed: &'a [SessionView],
    /// The current tab style.
    pub tab_style: TabStyle,
    /// Whether there is a selection to copy.
    pub has_selection: bool,
    /// The active tab's index, if any.
    pub active_tab: Option<usize>,
    /// How many tabs the workspace has.
    pub tab_count: usize,
    /// Whether the workspace has a scratch terminal (shown or hidden).
    pub has_scratch: bool,
    /// The shortcut bindings, for the labels.
    pub bindings: &'a [(Chord, Action)],
    /// The configured profiles, for New Tab with Profile.
    pub profiles: &'a [Profile],
    /// The profiles' shortcuts (chord, profile index), for the labels.
    pub profile_bindings: &'a [(Chord, usize)],
}

/// The window's menu bar. Returns the command picked this frame, if any.
///
/// With every menu closed it draws only the `&'static` titles: a menu's
/// entries are built only inside its open closure.
pub fn menu_bar(ui: &mut Ui, cx: &MenuContext<'_>) -> Option<Command> {
    let mut picked = None;
    egui::MenuBar::new().ui(ui, |ui| {
        for top in TOP_MENUS {
            ui.menu_button(top.title, |ui| {
                let entries = menu_entries(top, cx);
                draw_entries(ui, &entries, &mut picked);
            });
        }
    });
    picked
}

/// The entries of one top menu, with letters assigned.
///
/// Every built-in entry is always present, so its letter never depends on
/// the window's state: one that cannot act now (no selection, no focused
/// terminal, no active tab) is disabled. Only the dynamic lists (profiles,
/// Recently Closed) vary in length.
#[must_use]
pub fn menu_entries(menu: &TopMenu, cx: &MenuContext<'_>) -> Vec<Entry> {
    let mut entries = match menu.title {
        "Terminal" => terminal_entries(cx),
        "Tab" => tab_entries(cx),
        "Workspace" => workspace_entries(cx),
        "Window" => window_entries(cx),
        "View" => view_entries(cx),
        _ => Vec::new(),
    };
    assign_letters(&mut entries);
    entries
}

/// An entry for `command` showing `action`'s shortcut, if it has one.
fn bound(cx: &MenuContext<'_>, label: &str, command: Command, action: Action) -> Entry {
    Entry::command(label, command).shortcut(chord_label(cx.bindings, action))
}

/// The command for `target`, and whether there is one. Without a target the
/// command carries a default placeholder (terminal 0, tab 0); the caller
/// disables the entry, and a disabled entry never runs (it is drawn with
/// `add_enabled(false, ..)`), so the placeholder never reaches the app.
fn targeted<T: Default>(target: Option<T>, make: impl FnOnce(T) -> Command) -> (Command, bool) {
    let exists = target.is_some();
    (make(target.unwrap_or_default()), exists)
}

/// Copy, Paste, Select All; the panes.
fn terminal_entries(cx: &MenuContext<'_>) -> Vec<Entry> {
    let (paste, has_key_target) = targeted(cx.key_target, Command::Paste);
    let (select_all, _) = targeted(cx.key_target, Command::SelectAll);
    let (close, _) = targeted(cx.key_target, Command::CloseTerminal);
    let (right, has_focus) = targeted(cx.focused, |t| Command::Split(t, SplitDir::Right));
    let (down, _) = targeted(cx.focused, |t| Command::Split(t, SplitDir::Down));
    vec![
        bound(cx, "Copy", Command::Copy, Action::Copy).enabled(cx.has_selection),
        bound(cx, "Paste", paste, Action::Paste).enabled(has_key_target),
        bound(cx, "Select All", select_all, Action::SelectAll).enabled(has_key_target),
        Entry::separator(),
        bound(cx, "Split Right", right, Action::SplitRight).enabled(has_focus),
        bound(cx, "Split Down", down, Action::SplitDown).enabled(has_focus),
        bound(cx, "Resize Panes", Command::ResizeMode, Action::ResizeMode).enabled(has_focus),
        bound(cx, "Close Pane", close, Action::ClosePane).enabled(has_key_target),
    ]
}

/// New tabs; the active tab; Recently Closed.
fn tab_entries(cx: &MenuContext<'_>) -> Vec<Entry> {
    let profiles = cx
        .profiles
        .iter()
        .enumerate()
        .map(|(i, p)| {
            Entry::command(crate::profiles::item_text(p), Command::NewTabWith(i))
                .key(list_key(i))
                .shortcut(profile_chord_label(cx.profile_bindings, i))
        })
        .collect();
    let (rename, has_tab) = targeted(cx.active_tab, Command::RenameTab);
    let (close_others, _) = targeted(cx.active_tab, Command::CloseOtherTabs);
    let (move_away, _) = targeted(cx.active_tab, Command::MoveTabToNewWindow);
    let others = has_tab && cx.tab_count > 1;
    let mut v = vec![
        bound(cx, "New Tab", Command::NewTab, Action::NewTab),
        Entry::submenu("New Tab with Profile", profiles),
        Entry::separator(),
        Entry::command("Rename Tab…", rename).enabled(has_tab),
        Entry::command("Close Other Tabs", close_others).enabled(others),
        bound(
            cx,
            "Move Tab to New Window",
            move_away,
            Action::MoveTabToNewWindow,
        )
        .enabled(others),
        Entry::separator(),
    ];
    let closed = if cx.closed.is_empty() {
        vec![Entry::note("Nothing closed yet")]
    } else {
        cx.closed
            .iter()
            .enumerate()
            .map(|(i, s)| {
                Entry::command(session_label(s), Command::ReopenClosed(s.id)).key(list_key(i))
            })
            .collect()
    };
    v.push(Entry::submenu("Recently Closed", closed));
    v
}

/// The scratch terminal, which belongs to the workspace (ADR-0014).
fn workspace_entries(cx: &MenuContext<'_>) -> Vec<Entry> {
    vec![
        bound(
            cx,
            "Scratch Terminal",
            Command::ToggleScratch,
            Action::ToggleScratch,
        ),
        bound(
            cx,
            "Promote Scratch to Tab",
            Command::PromoteScratch,
            Action::PromoteScratch,
        )
        .enabled(cx.has_scratch),
    ]
}

/// New Window; Close Window and Quit side by side.
fn window_entries(cx: &MenuContext<'_>) -> Vec<Entry> {
    vec![
        bound(cx, "New Window", Command::NewWindow, Action::NewWindow),
        Entry::separator(),
        Entry::command("Close Window", Command::CloseWindow),
        Entry::command("Quit and End Everything", Command::QuitAll),
    ]
}

/// The palette; the font size; the tab bar.
fn view_entries(cx: &MenuContext<'_>) -> Vec<Entry> {
    let styles = [(TabStyle::Wrap, "Wrap"), (TabStyle::Scroll, "Scroll")]
        .into_iter()
        .map(|(style, label)| {
            Entry::radio(label, Command::SetTabStyle(style), cx.tab_style == style)
        })
        .collect();
    vec![
        bound(
            cx,
            "Command Palette…",
            Command::OpenPalette,
            Action::CommandPalette,
        ),
        Entry::separator(),
        bound(cx, "Font Bigger", Command::FontBigger, Action::FontBigger),
        bound(
            cx,
            "Font Smaller",
            Command::FontSmaller,
            Action::FontSmaller,
        ),
        bound(cx, "Font Reset", Command::FontReset, Action::FontReset),
        Entry::separator(),
        Entry::submenu("Tab Style", styles),
    ]
}

/// Draws `entries` into an open menu, recording a pick in `picked`.
fn draw_entries(ui: &mut Ui, entries: &[Entry], picked: &mut Option<Command>) {
    for e in entries {
        match &e.kind {
            EntryKind::Separator => {
                ui.separator();
            }
            EntryKind::Note => {
                ui.add_enabled(false, Button::new(e.label.as_str()));
            }
            EntryKind::Command { command, enabled } => {
                let mut button = Button::new(entry_text(ui, e));
                if let Some(shortcut) = &e.shortcut {
                    button = button.shortcut_text(shortcut.as_str());
                }
                if ui.add_enabled(*enabled, button).clicked() {
                    *picked = Some(*command);
                    ui.close();
                }
            }
            EntryKind::Radio { command, selected } => {
                if ui.radio(*selected, entry_text(ui, e)).clicked() {
                    *picked = Some(*command);
                    ui.close();
                }
            }
            EntryKind::Submenu(children) => {
                ui.menu_button(entry_text(ui, e), |ui| draw_entries(ui, children, picked));
            }
        }
    }
}

/// An entry's label with its letter subtly underlined. A letter the label
/// lacks (a list key such as `1`) is shown before it, weak.
fn entry_text(ui: &Ui, e: &Entry) -> LayoutJob {
    let weak = ui.visuals().weak_text_color();
    let plain = TextFormat {
        font_id: egui::TextStyle::Button.resolve(ui.style()),
        // Resolved to the widget's own text color, so hover still shows.
        color: Color32::PLACEHOLDER,
        ..TextFormat::default()
    };
    let marked = TextFormat {
        underline: Stroke::new(1.0, weak),
        ..plain.clone()
    };
    let mut job = LayoutJob::default();
    let label = e.label.as_str();
    match e.letter.map(|l| (l, letter_span(label, l))) {
        Some((_, Some(span))) => {
            append(&mut job, &label[..span.start], &plain);
            append(&mut job, &label[span.clone()], &marked);
            append(&mut job, &label[span.end..], &plain);
        }
        Some((letter, None)) => {
            let mut buf = [0u8; 4];
            let key = TextFormat {
                color: weak,
                ..marked
            };
            append(&mut job, letter.encode_utf8(&mut buf), &key);
            append(&mut job, "  ", &plain);
            append(&mut job, label, &plain);
        }
        None => append(&mut job, label, &plain),
    }
    job
}

fn append(job: &mut LayoutJob, text: &str, format: &TextFormat) {
    if !text.is_empty() {
        job.append(text, 0.0, format.clone());
    }
}

/// The right-click menu of a tab.
pub fn tab_menu(ui: &mut Ui, index: usize, tab_count: usize) -> Option<Command> {
    let mut picked = None;
    if ui.button("Close").clicked() {
        picked = Some(Command::CloseTab(index));
    }
    if ui
        .add_enabled(tab_count > 1, Button::new("Close Others"))
        .clicked()
    {
        picked = Some(Command::CloseOtherTabs(index));
    }
    if ui.button("Rename").clicked() {
        picked = Some(Command::RenameTab(index));
    }
    if ui
        .add_enabled(tab_count > 1, Button::new("Move to New Window"))
        .clicked()
    {
        picked = Some(Command::MoveTabToNewWindow(index));
    }
    picked
}

/// The right-click menu of a pane.
pub fn pane_menu(ui: &mut Ui, term: TerminalId, has_selection: bool) -> Option<Command> {
    let mut picked = None;
    if ui.add_enabled(has_selection, Button::new("Copy")).clicked() {
        picked = Some(Command::Copy);
    }
    if ui.button("Paste").clicked() {
        picked = Some(Command::Paste(term));
    }
    ui.separator();
    if ui.button("Split Right").clicked() {
        picked = Some(Command::Split(term, SplitDir::Right));
    }
    if ui.button("Split Down").clicked() {
        picked = Some(Command::Split(term, SplitDir::Down));
    }
    ui.separator();
    if ui.button("Close").clicked() {
        picked = Some(Command::CloseTerminal(term));
    }
    picked
}

/// The right-click menu of the scratch terminal.
pub fn scratch_menu(ui: &mut Ui, term: TerminalId, has_selection: bool) -> Option<Command> {
    let mut picked = None;
    if ui.add_enabled(has_selection, Button::new("Copy")).clicked() {
        picked = Some(Command::Copy);
    }
    if ui.button("Paste").clicked() {
        picked = Some(Command::Paste(term));
    }
    ui.separator();
    if ui.button("Promote to Tab").clicked() {
        picked = Some(Command::PromoteScratch);
    }
    if ui.button("Hide").clicked() {
        picked = Some(Command::ToggleScratch);
    }
    picked
}

/// "title — folder" for a Recently Closed entry.
pub(crate) fn session_label(s: &SessionView) -> String {
    let title = if s.title.is_empty() {
        "(untitled)"
    } else {
        s.title.as_str()
    };
    match &s.cwd {
        Some(cwd) if !cwd.is_empty() => format!("{title} — {cwd}"),
        _ => title.to_owned(),
    }
}

/// "Ctrl+Shift+T"-style text for the chord bound to `action`.
#[must_use]
pub fn chord_label(bindings: &[(Chord, Action)], action: Action) -> Option<String> {
    let (chord, _) = bindings.iter().find(|(_, a)| *a == action)?;
    Some(chord_text(chord))
}

/// "Ctrl+Shift+L"-style text for the chord of the profile at `index`.
#[must_use]
pub fn profile_chord_label(bindings: &[(Chord, usize)], index: usize) -> Option<String> {
    let (chord, _) = bindings.iter().find(|(_, i)| *i == index)?;
    Some(chord_text(chord))
}

/// "Ctrl+Shift+T"-style text for a chord.
#[must_use]
pub fn chord_text(chord: &Chord) -> String {
    let mut s = String::new();
    for (on, name) in [
        (chord.ctrl, "Ctrl+"),
        (chord.alt, "Alt+"),
        (chord.shift, "Shift+"),
    ] {
        if on {
            s.push_str(name);
        }
    }
    let key = match chord.key.as_str() {
        "plus" => "Plus".to_owned(),
        "minus" => "Minus".to_owned(),
        "pageup" => "PgUp".to_owned(),
        "pagedown" => "PgDn".to_owned(),
        k => {
            let mut c = k.chars();
            c.next()
                .map_or_default(|f| f.to_uppercase().chain(c).collect())
        }
    };
    s.push_str(&key);
    s
}

#[cfg(test)]
mod tests;
