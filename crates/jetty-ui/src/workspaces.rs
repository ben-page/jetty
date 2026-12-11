//! Workspaces as a window sees them: the switcher's entries (which workspace
//! is here, which another window shows), what opening, starting and renaming
//! a workspace does in each window mode, the window's preferences for the
//! server, the switcher dropdown, and the palette's workspace entries.
//!
//! The rules are pure and tested without a window; [`workspace_switcher`] is
//! egui glue. The app carries out a [`WorkspaceOutcome`].

use std::borrow::Cow;

use egui::Ui;
use jetty_config::{Settings, WindowMode};
use jetty_protocol::{
    AttachTo, ClientMsg, ClientPrefs, LaunchSpec, TerminalId, WindowModeView, WorkspaceId,
    WorkspaceSummary,
};

use crate::chrome::ChromeColors;
use crate::menus::{Command, WorkspaceChoice, cut_name};
use crate::palette::{PaletteContext, PaletteEntry, PaletteSource, PaletteTarget};

/// Shown when window mode is "one workspace per window" and the chosen
/// workspace is already shown by another window.
pub const IN_ANOTHER_WINDOW: &str = "That workspace is open in another window.";

/// Whether a window in `mode` offers the entries that open another window
/// (New Window, Move to New Window, Move Tab to New Window): every mode but
/// single window mode, which hides them (ADR-0031).
#[must_use]
pub fn opens_windows(mode: WindowMode) -> bool {
    mode != WindowMode::Single
}

/// One workspace in the switcher, the Workspace menu and the palette.
#[derive(Clone, Debug, PartialEq)]
pub struct SwitcherEntry {
    /// The workspace.
    pub id: WorkspaceId,
    /// Its name.
    pub name: String,
    /// This window shows it.
    pub here: bool,
    /// Another window shows it.
    pub elsewhere: bool,
}

/// The entries for the server's workspace list, in the server's order;
/// `current` is the workspace this window shows (`None` before it is known).
#[must_use]
pub fn switcher_entries(
    list: &[WorkspaceSummary],
    current: Option<WorkspaceId>,
) -> Vec<SwitcherEntry> {
    list.iter()
        .map(|w| {
            let here = current == Some(w.id);
            SwitcherEntry {
                id: w.id,
                name: w.name.clone(),
                here,
                elsewhere: w.shown && !here,
            }
        })
        .collect()
}

/// An entry's text: its name, marked when another window shows it.
#[must_use]
pub fn entry_label(e: &SwitcherEntry) -> Cow<'_, str> {
    if e.elsewhere {
        Cow::Owned(format!("{} (in another window)", e.name))
    } else {
        Cow::Borrowed(&e.name)
    }
}

/// The preferences the server needs from this window's settings.
#[must_use]
pub fn prefs_of(s: &Settings) -> ClientPrefs {
    let mut p = ClientPrefs::default();
    p.window_mode = match s.workspaces.window_mode {
        WindowMode::Switcher => WindowModeView::Switcher,
        WindowMode::Single => WindowModeView::Single,
        // `WindowMode` is non-exhaustive: a value this build does not know is
        // sent as the default.
        WindowMode::Window | _ => WindowModeView::Window,
    };
    p.auto_workspace_per_repo = s.workspaces.auto_per_repo;
    p
}

/// What the app does for a workspace command.
#[derive(Debug, PartialEq)]
pub enum WorkspaceOutcome {
    /// Send this to the server.
    Send(ClientMsg),
    /// Open a window on this workspace.
    OpenWindow(WorkspaceId),
    /// Open a window on a new workspace (as New Window does), named this
    /// (`None`: a generated name).
    NewWindow(Option<String>),
    /// Show this notice.
    Notice(&'static str),
    /// Nothing to do.
    Nothing,
}

/// What choosing workspace `id` does. This window's workspace, or one no
/// longer in `entries`: nothing. Switcher and single window mode: this window
/// shows it (one shown elsewhere is swapped by the server). Window mode: a
/// window opens for a detached one; one shown elsewhere gets
/// [`IN_ANOTHER_WINDOW`].
#[must_use]
pub fn open_workspace(
    mode: WindowMode,
    id: WorkspaceId,
    entries: &[SwitcherEntry],
) -> WorkspaceOutcome {
    let Some(entry) = entries.iter().find(|e| e.id == id) else {
        return WorkspaceOutcome::Nothing;
    };
    if entry.here {
        return WorkspaceOutcome::Nothing;
    }
    if mode.switches() {
        WorkspaceOutcome::Send(ClientMsg::SwitchWorkspace {
            to: AttachTo::Workspace(id),
            launch: None,
        })
    } else if entry.elsewhere {
        WorkspaceOutcome::Notice(IN_ANOTHER_WINDOW)
    } else {
        WorkspaceOutcome::OpenWindow(id)
    }
}

/// What New Workspace does: switcher and single window mode show a new
/// workspace named `name` here (`None`: a generated name), its tab running
/// `launch` in `cwd_from`'s folder; window mode opens a new window on it (as
/// New Window does).
#[must_use]
pub fn new_workspace(
    mode: WindowMode,
    cwd_from: Option<TerminalId>,
    launch: Option<LaunchSpec>,
    name: Option<String>,
) -> WorkspaceOutcome {
    if mode.switches() {
        WorkspaceOutcome::Send(ClientMsg::SwitchWorkspace {
            to: AttachTo::NewWorkspace { cwd_from, name },
            launch,
        })
    } else {
        WorkspaceOutcome::NewWindow(name)
    }
}

/// The name the New Workspace dialog's `text` gives (see [`cut_name`]);
/// `None` when it is blank: the server then generates one.
#[must_use]
pub fn new_workspace_name(text: &str) -> Option<String> {
    let name = cut_name(text);
    (!name.is_empty()).then_some(name)
}

/// The rename for the dialog's `text` (see [`cut_name`]). Empty text, or
/// the workspace's `current` name, renames nothing: an unchanged name must
/// not mark the workspace renamed (it would then never be named after its
/// repo).
#[must_use]
pub fn rename_message(workspace: WorkspaceId, current: &str, text: &str) -> Option<ClientMsg> {
    let name = cut_name(text);
    (!name.is_empty() && name != current).then_some(ClientMsg::RenameWorkspace { workspace, name })
}

/// The switcher dropdown (switcher mode, left of the tab rows): this
/// window's workspace, listing every workspace and New Workspace. `name` is
/// shown while this window's workspace is not in `entries` (the list has not
/// arrived yet). Returns the command picked this frame, if any.
/// The switcher is frameless at rest, like the tab bar's other buttons: it
/// gets the hover fill only under the pointer or while its list is open
/// ([`crate::chrome::switcher_style_to`]).
pub fn workspace_switcher(
    ui: &mut Ui,
    entries: &[SwitcherEntry],
    name: &str,
    colors: &ChromeColors,
) -> Option<Command> {
    let current = entries
        .iter()
        .find(|e| e.here)
        .map_or(name, |e| e.name.as_str());
    let popup = crate::chrome::menu_styles(ui.ctx(), colors).popup;
    ui.scope(|ui| {
        crate::chrome::switcher_style_to(ui.style_mut(), colors);
        let mut picked = None;
        egui::ComboBox::from_id_salt("jetty-workspace-switcher")
            .selected_text(current)
            .popup_style(popup)
            .show_ui(ui, |ui| {
                for e in entries {
                    if ui.selectable_label(e.here, entry_label(e)).clicked() {
                        picked = Some(Command::OpenWorkspace(e.id));
                    }
                }
                ui.separator();
                if ui.selectable_label(false, "New Workspace…").clicked() {
                    picked = Some(Command::NewWorkspace);
                }
                if let Some(here) = entries.iter().find(|e| e.here)
                    && ui
                        .selectable_label(false, "End Workspace\u{2026}")
                        .clicked()
                {
                    picked = Some(Command::EndWorkspace(here.id));
                }
            });
        picked
    })
    .inner
}

/// Palette entries: "Switch to Workspace: *name*" for every workspace but
/// this window's, then "Move Tab to Workspace: *name*" for each of them when
/// there is an active tab, and "Move Pane to Workspace: *name*" when the
/// focused pane can move. (New Workspace and Rename Workspace are actions.)
pub struct WorkspaceSource;

impl PaletteSource for WorkspaceSource {
    fn entries(&self, cx: &PaletteContext<'_>, out: &mut Vec<PaletteEntry>) {
        let others = || cx.workspaces.iter().filter(|e| !e.here);
        out.extend(others().map(|e| PaletteEntry {
            label: format!("Switch to Workspace: {}", e.name),
            keywords: "workspace".to_owned(),
            shortcut: None,
            target: PaletteTarget::Command(Command::OpenWorkspace(e.id)),
        }));
        if let Some(active) = cx.active_tab {
            out.extend(others().map(|e| PaletteEntry {
                label: format!("Move Tab to Workspace: {}", e.name),
                keywords: "workspace".to_owned(),
                shortcut: None,
                target: PaletteTarget::Command(Command::MoveTabToWorkspace(
                    active,
                    WorkspaceChoice::Existing(e.id),
                )),
            }));
        }
        if let Some(pane) = cx.movable_pane {
            out.extend(others().map(|e| PaletteEntry {
                label: format!("Move Pane to Workspace: {}", e.name),
                keywords: "workspace terminal".to_owned(),
                shortcut: None,
                target: PaletteTarget::Command(Command::MovePaneToWorkspace(
                    pane,
                    WorkspaceChoice::Existing(e.id),
                )),
            }));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jetty_config::default_bindings;
    use jetty_protocol::{LaunchCwd, MAX_TITLE};

    fn id(n: u64) -> WorkspaceId {
        WorkspaceId::from(n)
    }

    fn summary(n: u64, name: &str, shown: bool) -> WorkspaceSummary {
        let mut s = WorkspaceSummary::default();
        s.id = id(n);
        s.name = name.to_owned();
        s.shown = shown;
        s
    }

    fn entry(n: u64, name: &str, here: bool, elsewhere: bool) -> SwitcherEntry {
        SwitcherEntry {
            id: id(n),
            name: name.to_owned(),
            here,
            elsewhere,
        }
    }

    /// Workspace 1 is here, 2 is in another window, 3 is detached.
    fn three() -> Vec<SwitcherEntry> {
        vec![
            entry(1, "jetty", true, false),
            entry(2, "notes", false, true),
            entry(3, "scratch", false, false),
        ]
    }

    #[test]
    fn switcher_marks_here_and_elsewhere() {
        let list = vec![
            summary(3, "scratch", false),
            summary(1, "jetty", true),
            summary(2, "notes", true),
        ];
        assert_eq!(
            switcher_entries(&list, Some(id(1))),
            vec![
                entry(3, "scratch", false, false),
                entry(1, "jetty", true, false),
                entry(2, "notes", false, true),
            ]
        );
        // Before this window's workspace is known, nothing is here.
        let none = switcher_entries(&list, None);
        assert!(none.iter().all(|e| !e.here));
        assert_eq!(none.iter().filter(|e| e.elsewhere).count(), 2);
        assert_eq!(entry_label(&three()[1]), "notes (in another window)");
        assert_eq!(entry_label(&three()[2]), "scratch");
    }

    #[test]
    fn open_in_switcher_mode_sends_switch() {
        for n in [2, 3] {
            assert_eq!(
                open_workspace(WindowMode::Switcher, id(n), &three()),
                WorkspaceOutcome::Send(ClientMsg::SwitchWorkspace {
                    to: AttachTo::Workspace(id(n)),
                    launch: None,
                })
            );
        }
    }

    #[test]
    fn open_current_does_nothing() {
        for mode in [WindowMode::Switcher, WindowMode::Window] {
            assert_eq!(
                open_workspace(mode, id(1), &three()),
                WorkspaceOutcome::Nothing
            );
            // Gone from the list since the menu was drawn.
            assert_eq!(
                open_workspace(mode, id(9), &three()),
                WorkspaceOutcome::Nothing
            );
        }
    }

    #[test]
    fn open_in_window_mode_opens_a_window_for_detached() {
        assert_eq!(
            open_workspace(WindowMode::Window, id(3), &three()),
            WorkspaceOutcome::OpenWindow(id(3))
        );
    }

    #[test]
    fn open_in_window_mode_names_another_window() {
        assert_eq!(
            open_workspace(WindowMode::Window, id(2), &three()),
            WorkspaceOutcome::Notice(IN_ANOTHER_WINDOW)
        );
        assert_eq!(
            IN_ANOTHER_WINDOW,
            "That workspace is open in another window."
        );
    }

    #[test]
    fn new_workspace_by_mode() {
        let t = TerminalId::from(4);
        let mut launch = LaunchSpec::default();
        launch.cwd = LaunchCwd::FromTerminal(t);
        assert_eq!(
            new_workspace(WindowMode::Switcher, Some(t), Some(launch.clone()), None),
            WorkspaceOutcome::Send(ClientMsg::SwitchWorkspace {
                to: AttachTo::NewWorkspace {
                    cwd_from: Some(t),
                    name: None
                },
                launch: Some(launch.clone()),
            })
        );
        assert_eq!(
            new_workspace(
                WindowMode::Switcher,
                None,
                None,
                Some("release prep".into())
            ),
            WorkspaceOutcome::Send(ClientMsg::SwitchWorkspace {
                to: AttachTo::NewWorkspace {
                    cwd_from: None,
                    name: Some("release prep".into())
                },
                launch: None,
            })
        );
        assert_eq!(
            new_workspace(
                WindowMode::Window,
                Some(t),
                Some(launch),
                Some("docs".into())
            ),
            WorkspaceOutcome::NewWindow(Some("docs".into()))
        );
    }

    #[test]
    fn a_blank_new_workspace_name_is_none() {
        assert_eq!(new_workspace_name("  docs  "), Some("docs".to_owned()));
        assert_eq!(new_workspace_name("   "), None);
        assert_eq!(new_workspace_name(""), None);
        assert_eq!(
            new_workspace_name(&"é".repeat(300)).map(|n| n.chars().count()),
            Some(MAX_TITLE)
        );
    }

    #[test]
    fn single_mode_opens_and_creates_here_as_switcher_mode_does() {
        for n in [2, 3] {
            assert_eq!(
                open_workspace(WindowMode::Single, id(n), &three()),
                open_workspace(WindowMode::Switcher, id(n), &three())
            );
        }
        assert_eq!(
            new_workspace(WindowMode::Single, None, None, None),
            new_workspace(WindowMode::Switcher, None, None, None)
        );
    }

    #[test]
    fn rename_message_trims_and_skips_empty() {
        assert_eq!(
            rename_message(id(2), "jetty", "  notes \n"),
            Some(ClientMsg::RenameWorkspace {
                workspace: id(2),
                name: "notes".to_owned(),
            })
        );
        assert_eq!(rename_message(id(2), "jetty", ""), None);
        assert_eq!(rename_message(id(2), "jetty", " \t "), None);
        // Cut to what the server accepts.
        let long = "é".repeat(MAX_TITLE + 10);
        let Some(ClientMsg::RenameWorkspace { name, .. }) = rename_message(id(2), "jetty", &long)
        else {
            panic!("a long name is still a rename");
        };
        assert_eq!(name.chars().count(), MAX_TITLE);
    }

    #[test]
    fn rename_message_skips_an_unchanged_name() {
        // Confirming the dialog as opened must not mark the workspace
        // renamed (the server would then never name it after its repo).
        assert_eq!(rename_message(id(2), "jetty", "jetty"), None);
        assert_eq!(rename_message(id(2), "jetty", "  jetty "), None);
        assert!(rename_message(id(2), "jetty", "Jetty").is_some());
    }

    #[test]
    fn prefs_follow_settings() {
        let mut s = Settings::default();
        assert_eq!(prefs_of(&s), ClientPrefs::default());
        s.workspaces.window_mode = WindowMode::Switcher;
        s.workspaces.auto_per_repo = true;
        let p = prefs_of(&s);
        assert_eq!(p.window_mode, WindowModeView::Switcher);
        assert!(p.auto_workspace_per_repo);
        s.workspaces.window_mode = WindowMode::Single;
        assert_eq!(prefs_of(&s).window_mode, WindowModeView::Single);
        s.workspaces.window_mode = WindowMode::Window;
        s.workspaces.auto_per_repo = false;
        assert_eq!(prefs_of(&s).window_mode, WindowModeView::Window);
        assert!(!prefs_of(&s).auto_workspace_per_repo);
    }

    fn palette_rows(active_tab: Option<usize>) -> Vec<(String, PaletteTarget)> {
        palette_rows_with(active_tab, None)
    }

    fn palette_rows_with(
        active_tab: Option<usize>,
        movable_pane: Option<TerminalId>,
    ) -> Vec<(String, PaletteTarget)> {
        let s = Settings::default();
        let b = default_bindings();
        let entries = three();
        let cx = PaletteContext {
            settings: &s,
            bindings: &b,
            workspaces: &entries,
            active_tab,
            focused: None,
            movable_pane,
        };
        let mut out = Vec::new();
        WorkspaceSource.entries(&cx, &mut out);
        out.into_iter().map(|e| (e.label, e.target)).collect()
    }

    #[test]
    fn the_palette_moves_the_focused_pane_to_a_workspace() {
        let pane = TerminalId::from(7);
        let rows = palette_rows_with(Some(0), Some(pane));
        let moves: Vec<&(String, PaletteTarget)> = rows
            .iter()
            .filter(|(l, _)| l.starts_with("Move Pane"))
            .collect();
        assert_eq!(
            moves,
            vec![
                &(
                    "Move Pane to Workspace: notes".to_owned(),
                    PaletteTarget::Command(Command::MovePaneToWorkspace(
                        pane,
                        WorkspaceChoice::Existing(id(2))
                    ))
                ),
                &(
                    "Move Pane to Workspace: scratch".to_owned(),
                    PaletteTarget::Command(Command::MovePaneToWorkspace(
                        pane,
                        WorkspaceChoice::Existing(id(3))
                    ))
                ),
            ]
        );
        // A workspace's only terminal (no movable pane) cannot move.
        assert!(
            palette_rows_with(Some(0), None)
                .iter()
                .all(|(l, _)| !l.starts_with("Move Pane"))
        );
    }

    #[test]
    fn workspace_palette_entries() {
        let cmd = PaletteTarget::Command;
        assert_eq!(
            palette_rows(Some(1)),
            vec![
                (
                    "Switch to Workspace: notes".to_owned(),
                    cmd(Command::OpenWorkspace(id(2)))
                ),
                (
                    "Switch to Workspace: scratch".to_owned(),
                    cmd(Command::OpenWorkspace(id(3)))
                ),
                (
                    "Move Tab to Workspace: notes".to_owned(),
                    cmd(Command::MoveTabToWorkspace(
                        1,
                        WorkspaceChoice::Existing(id(2))
                    ))
                ),
                (
                    "Move Tab to Workspace: scratch".to_owned(),
                    cmd(Command::MoveTabToWorkspace(
                        1,
                        WorkspaceChoice::Existing(id(3))
                    ))
                ),
            ]
        );
        // No tab, nothing to move.
        assert_eq!(palette_rows(None).len(), 2);
    }

    #[test]
    fn palette_has_end_workspace_action() {
        assert_eq!(
            crate::palette::action_label(jetty_config::Action::EndWorkspace),
            "End Workspace"
        );
    }

    /// The colours of every rect the switcher fills in a headless frame,
    /// with the pointer at `pointer` (`None`: away).
    fn switcher_fills(pointer: Option<egui::Pos2>, colors: &ChromeColors) -> Vec<egui::Color32> {
        let ctx = egui::Context::default();
        ctx.set_fonts(crate::chrome::fonts());
        let entries = three();
        let mut fills = Vec::new();
        for _ in 0..3 {
            let mut events = Vec::new();
            if let Some(p) = pointer {
                events.push(egui::Event::PointerMoved(p));
            }
            let mut out = ctx.run_ui(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    crate::chrome::apply_style_to(ui.style_mut(), colors);
                    let _ = workspace_switcher(ui, &entries, "main", colors);
                },
            );
            out.textures_delta.clear();
            fills.clear();
            for s in &out.shapes {
                if let egui::Shape::Rect(r) = &s.shape
                    && r.fill != egui::Color32::TRANSPARENT
                {
                    fills.push(r.fill);
                }
            }
        }
        fills
    }

    #[test]
    fn the_switcher_is_frameless_at_rest_and_filled_under_the_pointer() {
        let colors = crate::chrome::chrome_colors(&jetty_config::ColorScheme::default());
        assert_eq!(switcher_fills(None, &colors), vec![], "no fill at rest");
        let over = switcher_fills(Some(egui::pos2(10.0, 10.0)), &colors);
        assert_eq!(
            over,
            vec![colors.hover],
            "the hover fill, as the New button"
        );
    }
}
