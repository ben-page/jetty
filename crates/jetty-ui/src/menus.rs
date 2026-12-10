//! The menu bar and the right-click menus of tabs, panes and the scratch
//! terminal (spec §6.3). Menus only report the [`Command`] the user picked;
//! the app carries it out.
//!
//! The bar's menus are arranged by noun: File, Edit, Pane, Tab,
//! Workspace, Window, Help. Each is built as [`Entry`] data by [`menu_entries`], with
//! chord letters from [`crate::menu_tree`], and drawn from that data. Menu
//! mode ([`crate::menu_keys`]) draws the same entries with key badges.

use egui::text::{LayoutJob, TextFormat};
use egui::{Atom, Button, Checkbox, Color32, RichText, Stroke, Ui};
use jetty_config::{Action, Chord, Profile, TabPosition, TabStyle, WindowMode};
use jetty_core::FocusDir;
use jetty_protocol::{
    MAX_TITLE, SessionId, SessionView, SplitDir, StatusView, TabView, TerminalId, WorkspaceId,
};

use crate::chrome::{ChromeColors, MenuStyles};
use crate::menu_keys::MenuBarMode;
use crate::menu_tree::{Entry, EntryKind, MenuId, TOP_MENUS, TopMenu, assign_letters, letter_span};
use crate::workspaces::{SwitcherEntry, entry_label};

mod entries;
mod keyboard;

pub(crate) use keyboard::keycap_format;

/// Something the user asked for through a menu, the tab bar or a shortcut.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Command {
    /// Open a tab with the default profile (in the keyboard's terminal's
    /// folder when the profile starts in the current folder).
    NewTab,
    /// Open a tab with the profile at this index of the settings' profiles.
    NewTabWith(usize),
    /// Open a window on a new workspace (its tab in the keyboard's
    /// terminal's folder).
    NewWindow,
    /// Split a terminal: a shell in the same place (`profiles::split_launch`).
    Split(TerminalId, SplitDir),
    /// Split a terminal with the profile at this index of the settings' profiles.
    SplitWith(TerminalId, SplitDir, usize),
    /// Close a terminal (asks first if a program is running in it).
    CloseTerminal(TerminalId),
    /// Open or close the Overview in this window (no round trip to the
    /// server).
    OpenOverview,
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
    /// Open the search bar on a terminal.
    Find(TerminalId),
    /// Turn select mode on in a terminal (keyboard select-and-copy).
    SelectMode(TerminalId),
    /// Font size up.
    FontBigger,
    /// Font size down.
    FontSmaller,
    /// Font size back to the configured one.
    FontReset,
    /// Write this window's font size to the config file as the default.
    SaveFontSize,
    /// Change how the tab bar handles overflow.
    SetTabStyle(TabStyle),
    /// Put the tab bar at the top or the bottom of the window.
    SetTabPosition(TabPosition),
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
    /// Open the settings (a notice says where the file is, until the
    /// settings window exists).
    OpenSettings,
    /// Show or hide the scratch terminal.
    ToggleScratch,
    /// Turn the scratch terminal into a tab.
    PromoteScratch,
    /// Move a pane out of its split into a new tab after its own.
    PromotePane(TerminalId),
    /// Move the tab at an index into a new window (with one tab, a notice
    /// says so instead).
    MoveTabToNewWindow(usize),
    /// Enter resize mode: arrows move the focused pane's edges.
    ResizeMode,
    /// Move the focused pane's edge one cell this way.
    Resize(FocusDir),
    /// Show the list of keyboard shortcuts.
    ShowShortcuts,
    /// Open the user guides in the browser.
    OpenUserGuides,
    /// Show the About dialog.
    ShowAbout,
    /// Start a new workspace: in switcher mode this window shows it, in
    /// window mode a new window opens for it.
    NewWorkspace,
    /// Start renaming this window's workspace.
    RenameWorkspace,
    /// Ask, then end this workspace and every terminal in it.
    EndWorkspace(WorkspaceId),
    /// Show this workspace: in switcher mode here, in window mode in its own
    /// window.
    OpenWorkspace(WorkspaceId),
    /// Move the tab at an index to a workspace (with one tab, a notice says
    /// so instead).
    MoveTabToWorkspace(usize, WorkspaceChoice),
    /// Move a pane to a workspace (the workspace's only terminal: a notice
    /// says so instead).
    MovePaneToWorkspace(TerminalId, WorkspaceChoice),
    /// Show or hide a terminal's activity panel (in this window only).
    ToggleActivityPanel(TerminalId),
}

/// Where a tab or pane moved from a menu goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorkspaceChoice {
    /// This workspace.
    Existing(WorkspaceId),
    /// A new workspace.
    New,
}

/// What the menus need to know about the window.
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent facts the menus read about the window, not one state"
)]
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
    /// The current tab position.
    pub tab_position: TabPosition,
    /// Whether there is a selection to copy.
    pub has_selection: bool,
    /// The active tab's index, if any.
    pub active_tab: Option<usize>,
    /// The workspace's tabs, in order (Go to Tab lists them).
    pub tabs: &'a [TabView],
    /// Whether the workspace has a scratch terminal (shown or hidden).
    pub has_scratch: bool,
    /// The shortcut bindings, for the labels.
    pub bindings: &'a [(Chord, Action)],
    /// The configured profiles, for New Tab with Profile.
    pub profiles: &'a [Profile],
    /// The profiles' shortcuts (chord, profile index), for the labels.
    pub profile_bindings: &'a [(Chord, usize)],
    /// Every workspace, as the switcher lists them.
    pub workspaces: &'a [SwitcherEntry],
    /// Whether the focused pane is its workspace's only terminal (it cannot
    /// be moved to another workspace).
    pub focused_alone: bool,
    /// Whether the focused pane is its tab's only terminal (it cannot be
    /// promoted to a tab).
    pub focused_alone_in_tab: bool,
    /// The focused pane's activity panel.
    pub activity_panel: PanelItem,
    /// Whether the window shows a workspace (a window showing only the
    /// Overview has none: what acts on a workspace is disabled there).
    pub has_workspace: bool,
    /// The window mode: single window mode hides the entries that open
    /// another window (see [`crate::workspaces::opens_windows`]).
    pub window_mode: WindowMode,
}

/// A terminal's activity panel, as its menu item shows it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PanelItem {
    /// The panel is open (the item is checked).
    pub open: bool,
    /// It is open, but the terminal is too narrow to show it.
    pub too_narrow: bool,
}

/// The Overview button at the bar's right end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OverviewButton {
    /// Terminals that need the user (the badge); 0 draws no badge.
    pub count: u32,
    /// The Overview is open (the button is drawn pressed).
    pub open: bool,
    /// Draw the button. False in a window with no workspace, where the
    /// Overview is all the window shows and the button would close it.
    pub shown: bool,
}

/// The badge's text: nothing for 0, the count up to 99, then `99+`.
#[must_use]
pub fn badge_text(count: u32) -> Option<String> {
    match count {
        0 => None,
        1..=99 => Some(count.to_string()),
        _ => Some("99+".to_owned()),
    }
}

/// The window's menu bar. Returns the command picked this frame, if any.
///
/// With menu mode off and every menu closed it builds no entries: a menu's
/// entries are built only inside its open closure. Its text (the titles,
/// the Overview label and badge) is laid out through egui's galley cache
/// like any egui widget's, and the Overview button's size is measured once
/// and kept (see `OverviewSizes`). In menu
/// mode (`Bar` or `Open`) the titles carry key badges, a breadcrumb follows
/// them, and the open path (with `highlight` in its deepest level) drops
/// down without a click.
pub fn menu_bar(
    ui: &mut Ui,
    cx: &MenuContext<'_>,
    mode: &MenuBarMode,
    highlight: Option<usize>,
    colors: &ChromeColors,
    overview: OverviewButton,
) -> Option<Command> {
    let mut picked = None;
    let styles = crate::chrome::menu_styles(ui.ctx(), colors);
    let bar = egui::MenuBar::new()
        .style(styles.bar.clone())
        .config(styles.config());
    bar.ui(ui, |ui| {
        if *mode == MenuBarMode::Off {
            for top in TOP_MENUS {
                ui.menu_button(top.title, |ui| {
                    let entries = menu_entries(top, cx);
                    draw_entries(ui, &entries, &mut picked);
                });
            }
        } else {
            keyboard::keyboard_bar(ui, cx, mode, highlight, &styles, &mut picked);
        }
        if overview.shown {
            let sizes = OverviewSizes::of(ui, overview.count);
            // Drawn only beside the menus, never over them: in a window too
            // narrow for it the menus keep their clicks.
            if ui.available_width() >= sizes.width(ui) {
                // One menu button's height, so the label shares the titles'
                // line (the bar's row is taller; centring in it sits low).
                let size = egui::vec2(ui.available_width(), overview_height(ui));
                let layout = egui::Layout::right_to_left(egui::Align::Center);
                ui.allocate_ui_with_layout(size, layout, |ui| {
                    if overview_button(ui, colors, overview, sizes) {
                        picked = Some(Command::OpenOverview);
                    }
                });
            }
        }
    });
    picked
}

/// The height of a menu button: its text plus the button padding.
fn overview_height(ui: &Ui) -> f32 {
    let text = ui.text_style_height(&egui::TextStyle::Button);
    (text + ui.spacing().button_padding.y * 2.0).max(ui.spacing().interact_size.y)
}

/// The badge text's colour: the chrome background or strong text, whichever
/// contrasts more with the Needs-you marker's colour (the background alone
/// is unreadable on a light scheme), else black or white.
fn badge_text_color(colors: &ChromeColors, marker: Color32) -> Color32 {
    let ratio = |c: Color32| crate::chrome::contrast32(c, marker);
    let best = if ratio(colors.bg) >= ratio(colors.strong) {
        colors.bg
    } else {
        colors.strong
    };
    if ratio(best) >= crate::chrome::MIN_CONTRAST {
        return best;
    }
    // A scheme whose colours both sit near the marker's (solarized-light).
    if ratio(Color32::BLACK) >= ratio(Color32::WHITE) {
        Color32::BLACK
    } else {
        Color32::WHITE
    }
}

/// The Overview button's measurements: the label's and the badge pill's
/// sizes, measured once per font size, pixel density and count and kept in
/// the context (as `new_button` keeps its halves), so the bar does not lay
/// them out twice a frame to see whether the button fits. Galleys are not
/// kept: they point into egui's font atlas, which egui rebuilds when it
/// fills (epaint `Fonts::begin_pass`), and painting goes through egui's
/// own galley cache.
#[derive(Clone, Copy)]
struct OverviewSizes {
    label: egui::Vec2,
    pill: Option<egui::Vec2>,
}

/// The Overview button's label.
const OVERVIEW: &str = "Overview";
/// Space inside the badge's pill.
const PILL_PAD: egui::Vec2 = egui::vec2(6.0, 1.0);
/// Space between the Overview label and its badge.
const BADGE_GAP: f32 = 6.0;

/// The badge's font.
fn badge_font() -> egui::FontId {
    crate::chrome::medium(11.0)
}

impl OverviewSizes {
    fn of(ui: &Ui, count: u32) -> Self {
        let font = egui::TextStyle::Button.resolve(ui.style());
        let key = (
            font.size.to_bits(),
            ui.ctx().pixels_per_point().to_bits(),
            count,
        );
        let id = egui::Id::unique("jetty-overview-button");
        if let Some((k, sizes)) = ui.data(|d| d.get_temp::<((u32, u32, u32), Self)>(id))
            && k == key
        {
            return sizes;
        }
        let painter = ui.painter();
        let measure =
            |text: String, font| painter.layout_no_wrap(text, font, Color32::WHITE).size();
        let sizes = Self {
            label: measure(OVERVIEW.to_owned(), font),
            pill: badge_text(count).map(|text| measure(text, badge_font()) + PILL_PAD * 2.0),
        };
        ui.data_mut(|d| d.insert_temp(id, (key, sizes)));
        sizes
    }

    /// The button's width: the label, the badge and the button padding.
    fn width(&self, ui: &Ui) -> f32 {
        let content = self.label.x + self.pill.map_or(0.0, |p| BADGE_GAP + p.x);
        content + ui.spacing().button_padding.x * 2.0
    }
}

/// Draws the Overview button and its badge; true when clicked.
fn overview_button(
    ui: &mut Ui,
    colors: &ChromeColors,
    overview: OverviewButton,
    sizes: OverviewSizes,
) -> bool {
    // The menu bar's button padding, so the label lines up with the titles.
    let pad = ui.spacing().button_padding;
    let marker = crate::status::marker(StatusView::NeedsYou).map_or(colors.text, |m| m.color);
    let height = overview_height(ui);
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(sizes.width(ui), height), egui::Sense::click());
    let count = overview.count;
    response.widget_info(|| {
        let label = match (count, badge_text(count)) {
            (1, _) => "Overview, 1 terminal needs you".to_owned(),
            (_, Some(n)) => format!("Overview, {n} terminals need you"),
            (_, None) => OVERVIEW.to_owned(),
        };
        egui::WidgetInfo::labeled(egui::Role::Button, true, label)
    });
    let fill = if overview.open {
        colors.active
    } else if response.hovered() {
        colors.hover
    } else {
        Color32::TRANSPARENT
    };
    // Like the menu titles: strong when hovered or open.
    let ink = if overview.open || response.hovered() {
        colors.strong
    } else {
        colors.text
    };
    let painter = ui.painter();
    painter.rect_filled(rect, 6.0, fill);
    let font = egui::TextStyle::Button.resolve(ui.style());
    let x = rect.left() + pad.x;
    painter.text(
        egui::pos2(x, rect.center().y),
        egui::Align2::LEFT_CENTER,
        OVERVIEW,
        font,
        ink,
    );
    // Only a non-zero count lays out a badge.
    if let (Some(text), Some(size)) = (badge_text(count), sizes.pill) {
        let at = egui::pos2(
            x + sizes.label.x + BADGE_GAP,
            rect.center().y - size.y / 2.0,
        );
        let pill_rect = egui::Rect::from_min_size(at, size);
        painter.rect_filled(pill_rect, size.y / 2.0, marker);
        let ink = badge_text_color(colors, marker);
        let galley = painter.layout_no_wrap(text, badge_font(), ink);
        painter.galley(pill_rect.min + PILL_PAD, galley, ink);
    }
    response.clicked()
}

/// The entries of the level `path` opens (see
/// [`MenuBarMode::Open`](crate::menu_keys::MenuBarMode::Open)): the top
/// menu at `path[0]`, then each submenu along the rest. Empty for a path
/// that leads nowhere.
#[must_use]
pub fn path_entries(path: &[usize], cx: &MenuContext<'_>) -> Vec<Entry> {
    let Some((top, rest)) = path
        .split_first()
        .and_then(|(&i, rest)| Some((TOP_MENUS.get(i)?, rest)))
    else {
        return Vec::new();
    };
    let mut level = menu_entries(top, cx);
    for &i in rest {
        level = match level.into_iter().nth(i).map(|e| e.kind) {
            Some(EntryKind::Submenu(children)) => children,
            _ => return Vec::new(),
        };
    }
    level
}

/// The id of menu mode's drop-down at `depth` of the open path (0: the top
/// menu), so a click can be told inside or outside.
#[must_use]
pub fn menu_popup_id(depth: usize) -> egui::Id {
    egui::Id::unique(("jetty-menu-mode", depth))
}

/// The entries of one top menu, with letters assigned.
///
/// Every built-in entry is always present, so its letter never depends on
/// the window's state: one that cannot act now (no selection, no focused
/// terminal, no active tab) is disabled. Only the dynamic lists (profiles,
/// Recently Closed) vary in length, and single window mode leaves out New
/// Window and Move Tab to New Window (the setting, not the window's state).
#[must_use]
pub fn menu_entries(menu: &TopMenu, cx: &MenuContext<'_>) -> Vec<Entry> {
    let mut entries = match menu.id {
        MenuId::File => entries::file_entries(cx),
        MenuId::Edit => entries::edit_entries(cx),
        MenuId::Pane => entries::pane_entries(cx),
        MenuId::Tab => entries::tab_entries(cx),
        MenuId::Workspace => entries::workspace_entries(cx),
        MenuId::Window => entries::window_entries(cx),
        MenuId::Help => entries::help_entries(),
    };
    assign_letters(&mut entries);
    entries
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
            EntryKind::Check {
                command,
                checked,
                enabled,
            } => {
                let mut checked = *checked;
                let shortcut = e.shortcut.as_deref().unwrap_or_default();
                let atoms = (
                    entry_text(ui, e),
                    Atom::grow(),
                    RichText::new(shortcut).weak(),
                );
                if ui
                    .add_enabled(*enabled, Checkbox::new(&mut checked, atoms))
                    .clicked()
                {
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

/// A submenu of a context menu, styled like the menu it opens from: egui
/// gives a context menu's submenus its own menu style otherwise.
fn submenu(ui: &mut Ui, label: &str, styles: &MenuStyles, add_contents: impl FnOnce(&mut Ui)) {
    egui::containers::menu::SubMenuButton::new(label)
        .config(styles.config())
        .ui(ui, add_contents);
}

/// The destinations of a move: every workspace but this window's, then New
/// Workspace. Returns the one picked, if any.
fn workspace_choices(ui: &mut Ui, workspaces: &[SwitcherEntry]) -> Option<WorkspaceChoice> {
    let mut picked = None;
    let mut others = workspaces.iter().filter(|e| !e.here).peekable();
    let any = others.peek().is_some();
    for e in others {
        if ui.button(entry_label(e)).clicked() {
            picked = Some(WorkspaceChoice::Existing(e.id));
        }
    }
    if any {
        ui.separator();
    }
    if ui.button("New Workspace").clicked() {
        picked = Some(WorkspaceChoice::New);
    }
    picked
}

fn append(job: &mut LayoutJob, text: &str, format: &TextFormat) {
    if !text.is_empty() {
        job.append(text, 0.0, format.clone());
    }
}

/// The "Activity panel" checkbox of the tab and pane menus.
fn activity_panel_item(ui: &mut Ui, term: TerminalId, panel: PanelItem) -> Option<Command> {
    let mut checked = panel.open;
    if ui.checkbox(&mut checked, panel_item_label(panel)).clicked() {
        ui.close();
        return Some(Command::ToggleActivityPanel(term));
    }
    None
}

/// The label of an activity panel's menu item: it says so when the panel
/// is open but its terminal is too narrow to show it.
fn panel_item_label(panel: PanelItem) -> &'static str {
    if panel.open && panel.too_narrow {
        "Activity panel (terminal too narrow)"
    } else {
        "Activity panel"
    }
}

/// The right-click menu of a tab; `workspaces` are the destinations of Move
/// to Workspace; `focused` is the tab's focused terminal, whose activity
/// panel is `panel`. `styles` style its submenu. Move to New Window is left
/// out in single window mode (`window_mode`).
#[expect(
    clippy::too_many_arguments,
    reason = "each is a fact about the tab the menu reads; none belongs with another"
)]
pub fn tab_menu(
    ui: &mut Ui,
    index: usize,
    tab_count: usize,
    workspaces: &[SwitcherEntry],
    focused: TerminalId,
    panel: PanelItem,
    window_mode: WindowMode,
    styles: &MenuStyles,
) -> Option<Command> {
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
    if crate::workspaces::opens_windows(window_mode)
        && ui
            .add_enabled(tab_count > 1, Button::new("Move to New Window"))
            .clicked()
    {
        picked = Some(Command::MoveTabToNewWindow(index));
    }
    ui.add_enabled_ui(tab_count > 1, |ui| {
        submenu(ui, "Move to Workspace", styles, |ui| {
            if let Some(c) = workspace_choices(ui, workspaces) {
                picked = Some(Command::MoveTabToWorkspace(index, c));
            }
        });
    });
    ui.separator();
    if let Some(c) = activity_panel_item(ui, focused, panel) {
        picked = Some(c);
    }
    picked
}

/// The right-click menu of a pane; `profiles` are the rows of Split with
/// Profile; `workspaces` are the destinations of
/// Move Pane to Workspace, offered unless the pane is `alone` (its
/// workspace's only terminal); Promote Pane to Tab is offered unless it is
/// `alone_in_tab` (its tab's only terminal); its activity panel is `panel`.
/// `styles` style its submenus.
#[expect(
    clippy::too_many_arguments,
    reason = "each is a fact about the pane the menu reads; none belongs with another"
)]
pub fn pane_menu(
    ui: &mut Ui,
    term: TerminalId,
    has_selection: bool,
    profiles: &[crate::profiles::ProfileLabel],
    workspaces: &[SwitcherEntry],
    alone: bool,
    alone_in_tab: bool,
    panel: PanelItem,
    styles: &MenuStyles,
) -> Option<Command> {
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
    submenu(ui, "Split with Profile", styles, |ui| {
        for (i, p) in profiles.iter().enumerate() {
            if ui.button(&p.text).clicked() {
                picked = Some(Command::SplitWith(term, SplitDir::Right, i));
            }
        }
    });
    if ui
        .add_enabled(!alone_in_tab, Button::new("Promote Pane to Tab"))
        .clicked()
    {
        picked = Some(Command::PromotePane(term));
    }
    ui.add_enabled_ui(!alone, |ui| {
        submenu(ui, "Move Pane to Workspace", styles, |ui| {
            if let Some(c) = workspace_choices(ui, workspaces) {
                picked = Some(Command::MovePaneToWorkspace(term, c));
            }
        });
    });
    if let Some(c) = activity_panel_item(ui, term, panel) {
        picked = Some(c);
    }
    ui.separator();
    if ui.button("Close").clicked() {
        picked = Some(Command::CloseTerminal(term));
    }
    picked
}

/// The right-click menu of the scratch terminal (no activity panel).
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

/// A name typed for a tab or a workspace: trimmed and cut to what the server
/// accepts ([`MAX_TITLE`] chars). Empty means "no name".
#[must_use]
pub fn cut_name(text: &str) -> String {
    text.trim().chars().take(MAX_TITLE).collect()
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
    chord_keys(chord).join("+")
}

/// The display names of a chord's keys, in order: `Ctrl`, `Alt`, `Shift`,
/// then the key.
#[must_use]
pub fn chord_keys(chord: &Chord) -> Vec<String> {
    let mut keys: Vec<String> = [
        (chord.ctrl, "Ctrl"),
        (chord.alt, "Alt"),
        (chord.shift, "Shift"),
    ]
    .into_iter()
    .filter(|(on, _)| *on)
    .map(|(_, name)| name.to_owned())
    .collect();
    keys.push(match chord.key.as_str() {
        "plus" => "Plus".to_owned(),
        "minus" => "Minus".to_owned(),
        "pageup" => "PgUp".to_owned(),
        "pagedown" => "PgDn".to_owned(),
        k => {
            let mut c = k.chars();
            c.next()
                .map_or_default(|f| f.to_uppercase().chain(c).collect())
        }
    });
    keys
}

#[cfg(test)]
mod tests;
