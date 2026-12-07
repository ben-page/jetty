//! The bar's menus as entries, one builder per noun (D3).
//!
//! Every built-in entry is always present, so its letter never depends on
//! the window's state; one that cannot act now is disabled.

use jetty_config::{Action, TabStyle};
use jetty_protocol::SplitDir;

use super::{Command, MenuContext, chord_label, profile_chord_label, session_label};
use crate::menu_tree::{Entry, list_key};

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
pub(super) fn terminal_entries(cx: &MenuContext<'_>) -> Vec<Entry> {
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
pub(super) fn tab_entries(cx: &MenuContext<'_>) -> Vec<Entry> {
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
pub(super) fn workspace_entries(cx: &MenuContext<'_>) -> Vec<Entry> {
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
pub(super) fn window_entries(cx: &MenuContext<'_>) -> Vec<Entry> {
    vec![
        bound(cx, "New Window", Command::NewWindow, Action::NewWindow),
        Entry::separator(),
        bound(
            cx,
            "Close Window",
            Command::CloseWindow,
            Action::CloseWindow,
        ),
        bound(
            cx,
            "Quit and End Everything",
            Command::QuitAll,
            Action::QuitAll,
        ),
    ]
}

/// The palette; the font size; the tab bar.
pub(super) fn view_entries(cx: &MenuContext<'_>) -> Vec<Entry> {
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
