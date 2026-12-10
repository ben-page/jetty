//! The bar's menus as entries, one builder per noun.
//!
//! Every built-in entry is always present, so its letter never depends on
//! the window's state; one that cannot act now is disabled, and so is all
//! that acts on a workspace in a window that has none (New Tab, New Window
//! and New Workspace attach one in place there). Single window mode, a
//! setting, leaves out New Window and Move Tab to New Window.

use jetty_config::{Action, TabPosition, TabStyle};
use jetty_protocol::{SplitDir, TabView};

use super::{
    Command, MenuContext, WorkspaceChoice, chord_label, panel_item_label, profile_chord_label,
    session_label,
};
use crate::menu_tree::{Entry, list_key};
use crate::workspaces::{SwitcherEntry, entry_label, opens_windows};

/// An entry for `command` showing `action`'s shortcut, if it has one.
fn bound(cx: &MenuContext<'_>, label: &str, command: Command, action: Action) -> Entry {
    Entry::command(label, command).shortcut(chord_label(cx.bindings, action))
}

/// The command for `target`, and whether there is one (in a window with a
/// workspace). Without a target the
/// command carries a default placeholder (terminal 0, tab 0); the caller
/// disables the entry, and a disabled entry never runs (it is drawn with
/// `add_enabled(false, ..)`), so the placeholder never reaches the app.
fn targeted<T: Default>(
    cx: &MenuContext<'_>,
    target: Option<T>,
    make: impl FnOnce(T) -> Command,
) -> (Command, bool) {
    let exists = cx.has_workspace && target.is_some();
    (make(target.unwrap_or_default()), exists)
}

/// End Workspace… for this window's workspace (disabled without one).
fn end_workspace_entry(cx: &MenuContext<'_>) -> Entry {
    let here = cx.workspaces.iter().find(|e| e.here).map(|e| e.id);
    let (command, exists) = targeted(cx, here, Command::EndWorkspace);
    bound(cx, "End Workspace…", command, Action::EndWorkspace).enabled(exists)
}

/// A tab's title for Go to Tab; an untitled tab reads "(untitled)".
fn tab_label(t: &TabView) -> &str {
    if t.title.is_empty() {
        "(untitled)"
    } else {
        &t.title
    }
}

/// The action that goes to the tab at `index`, for the first eight tabs.
fn go_to_action(index: usize) -> Option<Action> {
    Some(match index {
        0 => Action::GoToTab1,
        1 => Action::GoToTab2,
        2 => Action::GoToTab3,
        3 => Action::GoToTab4,
        4 => Action::GoToTab5,
        5 => Action::GoToTab6,
        6 => Action::GoToTab7,
        7 => Action::GoToTab8,
        _ => return None,
    })
}

/// The palette and settings; closing the window and quitting.
pub(super) fn file_entries(cx: &MenuContext<'_>) -> Vec<Entry> {
    vec![
        bound(
            cx,
            "Command Palette…",
            Command::OpenPalette,
            Action::CommandPalette,
        ),
        Entry::command("Settings…", Command::OpenSettings),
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

/// Copy, Paste, Select All, Find, Select Mode; the font size.
pub(super) fn edit_entries(cx: &MenuContext<'_>) -> Vec<Entry> {
    let (paste, has_key_target) = targeted(cx, cx.key_target, Command::Paste);
    let (select_all, _) = targeted(cx, cx.key_target, Command::SelectAll);
    let (find, _) = targeted(cx, cx.key_target, Command::Find);
    let (select_mode, _) = targeted(cx, cx.key_target, Command::SelectMode);
    vec![
        bound(cx, "Copy", Command::Copy, Action::Copy)
            .enabled(cx.has_workspace && cx.has_selection),
        bound(cx, "Paste", paste, Action::Paste).enabled(has_key_target),
        bound(cx, "Select All", select_all, Action::SelectAll).enabled(has_key_target),
        Entry::separator(),
        bound(cx, "Find…", find, Action::Find).enabled(has_key_target),
        bound(cx, "Select Mode", select_mode, Action::SelectMode).enabled(has_key_target),
        Entry::separator(),
        bound(cx, "Font Bigger", Command::FontBigger, Action::FontBigger),
        bound(
            cx,
            "Font Smaller",
            Command::FontSmaller,
            Action::FontSmaller,
        ),
        bound(cx, "Font Reset", Command::FontReset, Action::FontReset),
        Entry::command("Save Font Size as Default", Command::SaveFontSize).key('d'),
    ]
}

/// The focused pane: split, resize, promote to a tab, move to a workspace, its activity
/// panel, close.
pub(super) fn pane_entries(cx: &MenuContext<'_>) -> Vec<Entry> {
    let (close, has_key_target) = targeted(cx, cx.key_target, Command::CloseTerminal);
    let (right, has_focus) = targeted(cx, cx.focused, |t| Command::Split(t, SplitDir::Right));
    let (down, _) = targeted(cx, cx.focused, |t| Command::Split(t, SplitDir::Down));
    let split_with = cx
        .profiles
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let (split, _) = targeted(cx, cx.focused, |t| {
                Command::SplitWith(t, SplitDir::Right, i)
            });
            Entry::command(crate::profiles::item_text(p), split)
                .key(list_key(i))
                .enabled(has_focus)
        })
        .collect();
    let (promote, _) = targeted(cx, cx.focused, Command::PromotePane);
    let (toggle_panel, _) = targeted(cx, cx.focused, Command::ToggleActivityPanel);
    let movable_pane = cx.focused.filter(|_| cx.has_workspace && !cx.focused_alone);
    let move_pane = match movable_pane {
        Some(t) => move_choices(cx.workspaces, |c| Command::MovePaneToWorkspace(t, c)),
        None => vec![Entry::note("The only terminal cannot move")],
    };
    vec![
        bound(cx, "Split Right", right, Action::SplitRight).enabled(has_focus),
        bound(cx, "Split Down", down, Action::SplitDown).enabled(has_focus),
        Entry::submenu("Split with Profile", split_with),
        bound(cx, "Resize Panes", Command::ResizeMode, Action::ResizeMode).enabled(has_focus),
        Entry::separator(),
        bound(cx, "Promote Pane to Tab", promote, Action::PromotePane)
            .enabled(has_focus && !cx.focused_alone_in_tab),
        Entry::submenu("Move Pane to Workspace", move_pane),
        Entry::check(
            panel_item_label(cx.activity_panel),
            toggle_panel,
            cx.activity_panel.open,
        )
        .shortcut(chord_label(cx.bindings, Action::ToggleActivityPanel))
        .key('a')
        .enabled(has_focus),
        Entry::separator(),
        bound(cx, "Close Pane", close, Action::ClosePane).enabled(has_key_target),
    ]
}

/// New tabs; the active tab; moving and choosing tabs; reopening; the tab
/// bar's style and position.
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
    let (rename, has_tab) = targeted(cx, cx.active_tab, Command::RenameTab);
    let (close, _) = targeted(cx, cx.active_tab, Command::CloseTab);
    let (close_others, _) = targeted(cx, cx.active_tab, Command::CloseOtherTabs);
    let (move_away, _) = targeted(cx, cx.active_tab, Command::MoveTabToNewWindow);
    let count = cx.tabs.len();
    let others = has_tab && count > 1;
    let active = cx.active_tab.unwrap_or_default();
    let can_left = has_tab && active > 0;
    let can_right = has_tab && active + 1 < count;
    let left = Command::MoveTab {
        from: active,
        to: active.saturating_sub(1),
    };
    let right = Command::MoveTab {
        from: active,
        to: active + 1,
    };
    let go_to = if cx.tabs.is_empty() {
        vec![Entry::note("No tabs")]
    } else {
        cx.tabs
            .iter()
            .enumerate()
            .map(|(i, t)| {
                Entry::command(tab_label(t), Command::SelectTab(i))
                    .key(list_key(i))
                    .shortcut(go_to_action(i).and_then(|a| chord_label(cx.bindings, a)))
                    .enabled(cx.has_workspace)
            })
            .collect()
    };
    // Reopening needs no workspace: the server opens the session for this
    // window either way.
    let reopen = Command::ReopenClosed(cx.closed.first().map_or_default(|s| s.id));
    let has_closed = !cx.closed.is_empty();
    let mut v = vec![
        bound(cx, "New Tab", Command::NewTab, Action::NewTab),
        Entry::submenu("New Tab with Profile", profiles),
        Entry::separator(),
        bound(cx, "Rename Tab…", rename, Action::RenameTab).enabled(has_tab),
        bound(cx, "Close Tab", close, Action::CloseTab).enabled(has_tab),
        Entry::command("Close Other Tabs", close_others).enabled(others),
        Entry::separator(),
        bound(cx, "Move Tab Left", left, Action::MoveTabLeft)
            .key(Some('h'))
            .enabled(can_left),
        bound(cx, "Move Tab Right", right, Action::MoveTabRight)
            .key(Some('l'))
            .enabled(can_right),
    ];
    if opens_windows(cx.window_mode) {
        v.push(
            bound(
                cx,
                "Move Tab to New Window",
                move_away,
                Action::MoveTabToNewWindow,
            )
            .enabled(others),
        );
    }
    v.extend([
        Entry::separator(),
        Entry::submenu("Go to Tab", go_to),
        bound(cx, "Reopen Last Closed", reopen, Action::ReopenClosed).enabled(has_closed),
    ]);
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
    v.push(Entry::separator());
    v.extend(tab_bar_look(cx));
    v
}

/// The tab bar's Tab Style and Tab Position submenus, the current ones
/// selected.
fn tab_bar_look(cx: &MenuContext<'_>) -> [Entry; 2] {
    let styles = [(TabStyle::Wrap, "Wrap"), (TabStyle::Scroll, "Scroll")]
        .into_iter()
        .map(|(style, label)| {
            Entry::radio(label, Command::SetTabStyle(style), cx.tab_style == style)
        })
        .collect();
    let positions = [(TabPosition::Top, "Top"), (TabPosition::Bottom, "Bottom")]
        .into_iter()
        .map(|(position, label)| {
            Entry::radio(
                label,
                Command::SetTabPosition(position),
                cx.tab_position == position,
            )
        })
        .collect();
    [
        Entry::submenu("Tab Style", styles),
        Entry::submenu("Tab Position", positions).key('o'),
    ]
}

/// New, rename and switch workspaces; move the active tab to another; the
/// scratch terminal, which belongs to the workspace (ADR-0014).
pub(super) fn workspace_entries(cx: &MenuContext<'_>) -> Vec<Entry> {
    let switch = if cx.workspaces.is_empty() {
        vec![Entry::note("No workspaces")]
    } else {
        cx.workspaces
            .iter()
            .enumerate()
            .map(|(i, e)| {
                Entry::radio(entry_label(e), Command::OpenWorkspace(e.id), e.here).key(list_key(i))
            })
            .collect()
    };
    let movable_tab = cx
        .active_tab
        .filter(|_| cx.has_workspace && cx.tabs.len() > 1);
    let move_tab = match movable_tab {
        Some(i) => move_choices(cx.workspaces, |c| Command::MoveTabToWorkspace(i, c)),
        None => vec![Entry::note("The only tab cannot move")],
    };
    vec![
        bound(
            cx,
            "New Workspace",
            Command::NewWorkspace,
            Action::NewWorkspace,
        ),
        bound(
            cx,
            "Rename Workspace…",
            Command::RenameWorkspace,
            Action::RenameWorkspace,
        )
        .enabled(cx.has_workspace),
        end_workspace_entry(cx),
        Entry::submenu("Switch to Workspace", switch).key('w'),
        Entry::separator(),
        Entry::submenu("Move Tab to Workspace", move_tab),
        Entry::separator(),
        bound(
            cx,
            "Scratch Terminal",
            Command::ToggleScratch,
            Action::ToggleScratch,
        )
        .key('s')
        .enabled(cx.has_workspace),
        bound(
            cx,
            "Promote Scratch to Tab",
            Command::PromoteScratch,
            Action::PromoteScratch,
        )
        .key('p')
        .enabled(cx.has_workspace && cx.has_scratch),
    ]
}

/// The destinations of a move: every workspace but this window's, then New
/// Workspace.
fn move_choices(
    workspaces: &[SwitcherEntry],
    make: impl Fn(WorkspaceChoice) -> Command,
) -> Vec<Entry> {
    let mut v: Vec<Entry> = workspaces
        .iter()
        .filter(|e| !e.here)
        .enumerate()
        .map(|(i, e)| {
            Entry::command(
                entry_label(e).into_owned(),
                make(WorkspaceChoice::Existing(e.id)),
            )
            .key(list_key(i))
        })
        .collect();
    if !v.is_empty() {
        v.push(Entry::separator());
    }
    v.push(Entry::command("New Workspace", make(WorkspaceChoice::New)).key('n'));
    v
}

/// New Window (not in single window mode) and Open Overview.
pub(super) fn window_entries(cx: &MenuContext<'_>) -> Vec<Entry> {
    let mut v = Vec::with_capacity(2);
    if opens_windows(cx.window_mode) {
        v.push(bound(
            cx,
            "New Window",
            Command::NewWindow,
            Action::NewWindow,
        ));
    }
    v.push(bound(
        cx,
        "Open Overview",
        Command::OpenOverview,
        Action::OpenOverview,
    ));
    v
}

/// The shortcut list, the user guides, About.
pub(super) fn help_entries() -> Vec<Entry> {
    vec![
        Entry::command("Keyboard Shortcuts", Command::ShowShortcuts),
        Entry::command("User Guides", Command::OpenUserGuides),
        Entry::command("About Jetty", Command::ShowAbout),
    ]
}
