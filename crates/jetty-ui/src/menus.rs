//! The menu bar (File, Edit, View, Window) and the right-click menus of
//! tabs, panes and the scratch terminal (spec §6.3). Menus only report the
//! [`Command`] the user picked; the app carries it out.

use egui::{Button, Ui};
use jetty_config::{Action, Chord, Profile, TabStyle};
use jetty_core::FocusDir;
use jetty_protocol::{SessionId, SessionView, SplitDir, TerminalId};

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
pub fn menu_bar(ui: &mut Ui, cx: &MenuContext<'_>) -> Option<Command> {
    let mut picked = None;
    egui::MenuBar::new().ui(ui, |ui| {
        ui.menu_button("File", |ui| file_menu(ui, cx, &mut picked));
        ui.menu_button("Edit", |ui| edit_menu(ui, cx, &mut picked));
        ui.menu_button("View", |ui| view_menu(ui, cx, &mut picked));
        ui.menu_button("Window", |ui| window_menu(ui, cx, &mut picked));
    });
    picked
}

/// A menu item with its shortcut, if `action` has one.
fn item(
    ui: &mut Ui,
    label: &str,
    action: Option<Action>,
    cx: &MenuContext<'_>,
    enabled: bool,
) -> bool {
    let shortcut = action
        .and_then(|a| chord_label(cx.bindings, a))
        .unwrap_or_default();
    ui.add_enabled(enabled, Button::new(label).shortcut_text(shortcut))
        .clicked()
}

fn file_menu(ui: &mut Ui, cx: &MenuContext<'_>, picked: &mut Option<Command>) {
    let has_term = cx.key_target.is_some();
    if item(ui, "New Tab", Some(Action::NewTab), cx, true) {
        *picked = Some(Command::NewTab);
    }
    ui.menu_button("New Tab with Profile", |ui| {
        for (i, p) in cx.profiles.iter().enumerate() {
            let shortcut = profile_chord_label(cx.profile_bindings, i).unwrap_or_default();
            let label = crate::profiles::item_text(p);
            if ui.add(Button::new(label).shortcut_text(shortcut)).clicked() {
                *picked = Some(Command::NewTabWith(i));
            }
        }
    });
    if item(ui, "New Window", Some(Action::NewWindow), cx, true) {
        *picked = Some(Command::NewWindow);
    }
    if let Some(t) = cx.focused {
        if item(ui, "Split Right", Some(Action::SplitRight), cx, true) {
            *picked = Some(Command::Split(t, SplitDir::Right));
        }
        if item(ui, "Split Down", Some(Action::SplitDown), cx, true) {
            *picked = Some(Command::Split(t, SplitDir::Down));
        }
    }
    ui.menu_button("Recently Closed", |ui| {
        if cx.closed.is_empty() {
            ui.add_enabled(false, Button::new("Nothing closed yet"));
        }
        for s in cx.closed {
            if ui.button(session_label(s)).clicked() {
                *picked = Some(Command::ReopenClosed(s.id));
            }
        }
    });
    ui.separator();
    if let Some(t) = cx.key_target
        && item(ui, "Close Pane", Some(Action::ClosePane), cx, has_term)
    {
        *picked = Some(Command::CloseTerminal(t));
    }
    if item(ui, "Close Window", None, cx, true) {
        *picked = Some(Command::CloseWindow);
    }
    if item(ui, "Quit and End Everything", None, cx, true) {
        *picked = Some(Command::QuitAll);
    }
}

fn edit_menu(ui: &mut Ui, cx: &MenuContext<'_>, picked: &mut Option<Command>) {
    if item(ui, "Copy", Some(Action::Copy), cx, cx.has_selection) {
        *picked = Some(Command::Copy);
    }
    if let Some(t) = cx.key_target {
        if item(ui, "Paste", Some(Action::Paste), cx, true) {
            *picked = Some(Command::Paste(t));
        }
        if item(ui, "Select All", Some(Action::SelectAll), cx, true) {
            *picked = Some(Command::SelectAll(t));
        }
    }
}

fn view_menu(ui: &mut Ui, cx: &MenuContext<'_>, picked: &mut Option<Command>) {
    if item(
        ui,
        "Command Palette…",
        Some(Action::CommandPalette),
        cx,
        true,
    ) {
        *picked = Some(Command::OpenPalette);
    }
    if item(
        ui,
        "Scratch Terminal",
        Some(Action::ToggleScratch),
        cx,
        true,
    ) {
        *picked = Some(Command::ToggleScratch);
    }
    if item(
        ui,
        "Resize Panes",
        Some(Action::ResizeMode),
        cx,
        cx.focused.is_some(),
    ) {
        *picked = Some(Command::ResizeMode);
    }
    ui.separator();
    if item(ui, "Font Bigger", Some(Action::FontBigger), cx, true) {
        *picked = Some(Command::FontBigger);
    }
    if item(ui, "Font Smaller", Some(Action::FontSmaller), cx, true) {
        *picked = Some(Command::FontSmaller);
    }
    if item(ui, "Font Reset", Some(Action::FontReset), cx, true) {
        *picked = Some(Command::FontReset);
    }
    ui.menu_button("Tab Style", |ui| {
        for (style, label) in [(TabStyle::Wrap, "Wrap"), (TabStyle::Scroll, "Scroll")] {
            if ui.radio(cx.tab_style == style, label).clicked() {
                *picked = Some(Command::SetTabStyle(style));
                ui.close();
            }
        }
    });
}

fn window_menu(ui: &mut Ui, cx: &MenuContext<'_>, picked: &mut Option<Command>) {
    let movable = cx.active_tab.filter(|_| cx.tab_count > 1);
    if item(
        ui,
        "Move Tab to New Window",
        Some(Action::MoveTabToNewWindow),
        cx,
        movable.is_some(),
    ) && let Some(i) = movable
    {
        *picked = Some(Command::MoveTabToNewWindow(i));
    }
    if item(
        ui,
        "Promote Scratch to Tab",
        Some(Action::PromoteScratch),
        cx,
        cx.has_scratch,
    ) {
        *picked = Some(Command::PromoteScratch);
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
mod tests {
    use super::*;
    use jetty_config::default_bindings;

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
}
