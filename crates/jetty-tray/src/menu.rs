//! The tray menu: the terminals by workspace, then commands.
//!
//! Every menu item has a stable id, submenus and separators included, and one id never changes kind. A dbusmenu
//! click carries only the id, not the layout revision the host showed, so a host may report an id from the menu
//! before the last rebuild: the same id must still mean the same thing, or nothing. A host also keeps the
//! properties of an item it already holds, so an id that was a separator and is now a submenu would be drawn as a
//! separator. The id space ([`ids`]) is `1..=`[`ids::MAX`] (2^30 − 1, the tray item's menu cap), in three ranges
//! that cannot meet:
//!
//! - `1..`[`ids::FIRST_TERMINAL`]: the fixed entries, actions, the two submenus and the three separators;
//! - [`ids::FIRST_TERMINAL`]`..=`[`ids::LAST_TERMINAL`]: a terminal's entry, `FIRST_TERMINAL` plus its terminal id;
//! - [`ids::FIRST_WORKSPACE`]`..=`[`ids::MAX`]: a workspace's submenu, `FIRST_WORKSPACE` plus its workspace id.
//!
//! A terminal or workspace whose id does not fit its range is left to the Overview. One that has gone leaves an id
//! that does nothing.

use std::collections::BTreeMap;

use crate::badge::badge_rgba;
use crate::model::{MenuEntry, TrayModel};
use crate::policy::{clean, label};
use jetty_protocol::{
    AttentionView, OverviewTerminal, OverviewView, StatusView, TerminalId, WorkspaceId,
};

/// The reserved menu ids.
pub mod ids {
    /// The disabled "N need you" header ("1 needs you"): not an action.
    pub const HEADER: u32 = 1;
    /// Open Overview.
    pub const OPEN_OVERVIEW: u32 = 2;
    /// New Window.
    pub const NEW_WINDOW: u32 = 3;
    /// Clear All Notifications.
    pub const CLEAR: u32 = 4;
    /// Pause Notifications → For 1 Hour.
    pub const PAUSE_HOUR: u32 = 5;
    /// Pause Notifications → Until Tomorrow.
    pub const PAUSE_UNTIL_TOMORROW: u32 = 6;
    /// Resume Notifications.
    pub const RESUME: u32 = 7;
    /// Hide Icon → Until Next Launch.
    pub const HIDE_UNTIL_RESTART: u32 = 8;
    /// Hide Icon → Permanently.
    pub const HIDE_PERMANENTLY: u32 = 9;
    /// Close All….
    pub const CLOSE_ALL: u32 = 10;
    /// More in the Overview….
    pub const MORE: u32 = 11;
    /// The Pause Notifications submenu (shown instead of [`RESUME`] while not paused).
    pub const PAUSE_MENU: u32 = 12;
    /// The Hide Icon submenu.
    pub const HIDE_MENU: u32 = 13;
    /// The separator before Open Overview.
    pub const SEPARATOR_OPEN: u32 = 14;
    /// The separator before Clear All Notifications.
    pub const SEPARATOR_CLEAR: u32 = 15;
    /// The separator before Close All….
    pub const SEPARATOR_CLOSE: u32 = 16;
    /// A terminal's entry is this plus its terminal id: the first id of the terminal range (the fixed ids are
    /// below it).
    pub const FIRST_TERMINAL: u32 = 1000;
    /// The last id of the terminal range, so the largest terminal id listed is `LAST_TERMINAL - FIRST_TERMINAL`.
    pub const LAST_TERMINAL: u32 = FIRST_WORKSPACE - 1;
    /// A workspace's submenu is this plus its workspace id: the first id of the workspace range, which runs to
    /// [`MAX`]. It is 2^29, half the id space, so each range holds 2^29 − 1000 or more ids.
    pub const FIRST_WORKSPACE: u32 = 1 << 29;
    /// The largest id: the tray item's cap on a menu entry's id (a test in `dbus.rs` keeps them equal).
    pub const MAX: u32 = (1 << 30) - 1;
}

/// The most workspaces the menu lists.
const MAX_WORKSPACES: usize = 20;
/// The most terminals the menu lists, over all workspaces.
const MAX_TERMINALS: usize = 30;
/// The longest terminal title or workspace name in a label, in characters (the title is terminal output).
const MAX_LABEL: usize = 60;
/// The badge's side in pixels.
const BADGE_SIZE: u32 = 32;

/// What choosing a menu entry does.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum TrayAction {
    /// Raise the window showing the terminal and focus it.
    Reveal(TerminalId),
    /// Open the Overview.
    OpenOverview,
    /// Open a new window.
    NewWindow,
    /// Close every notification on screen.
    ClearNotifications,
    /// Pause notifications for an hour.
    PauseHour,
    /// Pause notifications until tomorrow morning.
    PauseUntilTomorrow,
    /// Resume notifications.
    Resume,
    /// Hide the tray icon until the helper next starts.
    HideUntilRestart,
    /// Hide the tray icon for good (`tray.enabled = false`).
    HidePermanently,
    /// Ask to close every window and quit the server.
    CloseAll,
}

/// What the menu needs besides the view.
#[derive(Debug, Clone, Default)]
pub struct MenuState {
    /// Notifications are paused.
    pub paused: bool,
}

fn terminals(view: &OverviewView) -> impl Iterator<Item = &OverviewTerminal> {
    view.workspaces.iter().flat_map(|w| {
        w.tabs
            .iter()
            .flat_map(|t| t.terminals.iter())
            .chain(w.scratch_terminal.iter())
    })
}

/// How many terminals need the user: `NeedsYou` and not muted.
pub fn needs_you_count(view: &OverviewView) -> usize {
    terminals(view)
        .filter(|t| t.view.status == StatusView::NeedsYou && t.attention != AttentionView::Muted)
        .count()
}

/// What each menu id does.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MenuActions(pub(crate) BTreeMap<u32, TrayAction>);

impl MenuActions {
    /// The action of the entry `id`; `None` for the header and for an id this menu does not have (such as a
    /// terminal that has gone).
    pub fn get(&self, id: u32) -> Option<&TrayAction> {
        self.0.get(&id)
    }

    /// The lowest id doing `action`.
    pub fn id_of(&self, action: &TrayAction) -> Option<u32> {
        self.0.iter().find(|(_, a)| *a == action).map(|(id, _)| *id)
    }

    /// An enabled entry `label` with the stable `id`, doing `action`.
    fn item(&mut self, id: u32, label: impl Into<String>, action: TrayAction) -> MenuEntry {
        self.0.insert(id, action);
        MenuEntry::Action {
            id,
            label: label.into(),
            enabled: true,
        }
    }
}

/// The stable id of `term`'s entry, if its terminal id fits the terminal range.
fn terminal_id(term: TerminalId) -> Option<u32> {
    u64::from(ids::FIRST_TERMINAL)
        .checked_add(term.0)
        .and_then(|id| u32::try_from(id).ok())
        .filter(|&id| id <= ids::LAST_TERMINAL)
}

/// The stable id of `workspace`'s submenu, if its workspace id fits the workspace range.
fn workspace_id(workspace: WorkspaceId) -> Option<u32> {
    u64::from(ids::FIRST_WORKSPACE)
        .checked_add(workspace.0)
        .and_then(|id| u32::try_from(id).ok())
        .filter(|&id| id <= ids::MAX)
}

fn terminal_label(t: &OverviewTerminal, scratch: bool) -> String {
    let title = clean(&t.title, MAX_LABEL);
    let name = if scratch {
        "Scratch"
    } else if title.is_empty() {
        "Terminal"
    } else {
        &title
    };
    match label(t.view.status) {
        "" => name.to_owned(),
        l => format!("{name} — {l}"),
    }
}

/// Appends a submenu per workspace with its terminals (within the caps) to `menu`; whether some were left out.
fn terminal_entries(view: &OverviewView, a: &mut MenuActions, menu: &mut Vec<MenuEntry>) -> bool {
    let (mut listed, mut more) = (0, false);
    let mut workspaces = 0;
    for w in &view.workspaces {
        // A workspace without an id in range cannot be listed; the Overview has it.
        let Some(submenu_id) = workspace_id(w.id) else {
            more = true;
            continue;
        };
        let mut entries: Vec<(&OverviewTerminal, bool)> = w
            .tabs
            .iter()
            .flat_map(|t| t.terminals.iter())
            .map(|t| (t, false))
            .collect();
        entries.extend(w.scratch_terminal.iter().map(|t| (t, true)));
        // A terminal without an id in range cannot be listed; the Overview has it.
        let before = entries.len();
        entries.retain(|(t, _)| terminal_id(t.view.id).is_some());
        more |= entries.len() < before;
        if entries.is_empty() {
            continue;
        }
        if workspaces == MAX_WORKSPACES || listed == MAX_TERMINALS {
            more = true;
            break;
        }
        workspaces += 1;
        let name = match w.window {
            Some(id) => format!("{} — window {}", clean(&w.name, MAX_LABEL), id.0),
            None => format!("{} — detached", clean(&w.name, MAX_LABEL)),
        };
        let room = MAX_TERMINALS - listed;
        more |= entries.len() > room;
        let items = entries
            .into_iter()
            .take(room)
            .filter_map(|(t, scratch)| {
                let id = terminal_id(t.view.id)?;
                Some(a.item(
                    id,
                    terminal_label(t, scratch),
                    TrayAction::Reveal(t.view.id),
                ))
            })
            .collect::<Vec<_>>();
        listed += items.len();
        menu.push(MenuEntry::Submenu {
            id: submenu_id,
            label: name,
            items,
        });
    }
    more
}

/// Appends the fixed commands to `menu`.
fn commands(state: &MenuState, a: &mut MenuActions, menu: &mut Vec<MenuEntry>) {
    menu.push(MenuEntry::Separator {
        id: ids::SEPARATOR_OPEN,
    });
    menu.push(a.item(
        ids::OPEN_OVERVIEW,
        "Open Overview",
        TrayAction::OpenOverview,
    ));
    menu.push(a.item(ids::NEW_WINDOW, "New Window", TrayAction::NewWindow));
    menu.push(MenuEntry::Separator {
        id: ids::SEPARATOR_CLEAR,
    });
    menu.push(a.item(
        ids::CLEAR,
        "Clear All Notifications",
        TrayAction::ClearNotifications,
    ));
    if state.paused {
        menu.push(a.item(ids::RESUME, "Resume Notifications", TrayAction::Resume));
    } else {
        menu.push(MenuEntry::Submenu {
            id: ids::PAUSE_MENU,
            label: "Pause Notifications".into(),
            items: vec![
                a.item(ids::PAUSE_HOUR, "For 1 Hour", TrayAction::PauseHour),
                a.item(
                    ids::PAUSE_UNTIL_TOMORROW,
                    "Until Tomorrow",
                    TrayAction::PauseUntilTomorrow,
                ),
            ],
        });
    }
    menu.push(MenuEntry::Submenu {
        id: ids::HIDE_MENU,
        label: "Hide Icon".into(),
        items: vec![
            a.item(
                ids::HIDE_UNTIL_RESTART,
                "Until Next Launch",
                TrayAction::HideUntilRestart,
            ),
            a.item(
                ids::HIDE_PERMANENTLY,
                "Permanently",
                TrayAction::HidePermanently,
            ),
        ],
    });
    menu.push(MenuEntry::Separator {
        id: ids::SEPARATOR_CLOSE,
    });
    menu.push(a.item(ids::CLOSE_ALL, "Close All…", TrayAction::CloseAll));
}

/// The tray item for `view` and what its menu ids do (stable across rebuilds; see the module docs).
pub fn tray_model(view: &OverviewView, state: &MenuState) -> (TrayModel, MenuActions) {
    let count = needs_you_count(view);
    let mut a = MenuActions::default();
    let mut menu = Vec::new();
    let header = match count {
        0 => "Nothing needs you".to_owned(),
        1 => "1 needs you".to_owned(),
        n => format!("{n} need you"),
    };
    let tooltip = if count == 0 {
        "Jetty".to_owned()
    } else {
        format!("Jetty — {header}")
    };
    menu.push(MenuEntry::Action {
        id: ids::HEADER,
        label: header,
        enabled: false,
    });

    let more = terminal_entries(view, &mut a, &mut menu);
    if more {
        menu.push(a.item(ids::MORE, "More in the Overview…", TrayAction::OpenOverview));
    }
    commands(state, &mut a, &mut menu);

    let badge = badge_rgba(count, BADGE_SIZE);
    let model = TrayModel {
        tooltip,
        attention: count > 0,
        badge_size: if badge.is_empty() { 0 } else { BADGE_SIZE },
        badge,
        menu,
    };
    (model, a)
}

#[cfg(test)]
mod tests {
    #![allow(
        clippy::assert_is_empty,
        clippy::many_single_char_names,
        clippy::similar_names,
        clippy::items_after_statements
    )]
    use super::*;
    use crate::fixtures::{muted, one, term, tid, view, with, ws};
    use jetty_protocol::StatusView;

    fn action(label: &str) -> MenuEntry {
        MenuEntry::Action {
            id: 0,
            label: label.into(),
            enabled: true,
        }
    }

    fn labels(items: &[MenuEntry]) -> Vec<String> {
        items
            .iter()
            .map(|i| match i {
                MenuEntry::Action { label, .. } | MenuEntry::Submenu { label, .. } => label.clone(),
                _ => "---".into(),
            })
            .collect()
    }

    fn id_of(items: &[MenuEntry], label: &str) -> u32 {
        items
            .iter()
            .find_map(|i| match i {
                MenuEntry::Action {
                    id,
                    label: l,
                    enabled: true,
                } if l == label => Some(*id),
                _ => None,
            })
            .unwrap_or_else(|| panic!("no action {label} in {items:?}"))
    }

    /// The id of the entry labelled `label`, enabled or not.
    fn id_of_any(items: &[MenuEntry], label: &str) -> u32 {
        items
            .iter()
            .find_map(|i| match i {
                MenuEntry::Action { id, label: l, .. } if l == label => Some(*id),
                _ => None,
            })
            .unwrap_or_else(|| panic!("no entry {label} in {items:?}"))
    }

    fn two_workspaces() -> OverviewView {
        view(vec![
            ws(
                1,
                "api",
                Some(3),
                vec![term(1, StatusView::NeedsYou), term(2, StatusView::Working)],
            ),
            ws(2, "docs", None, vec![term(3, StatusView::NeedsYou)]),
        ])
    }

    #[test]
    fn count_excludes_muted_and_other_states() {
        let v = one(vec![
            term(1, StatusView::NeedsYou),
            with(term(2, StatusView::NeedsYou), muted()),
            term(3, StatusView::Failed),
            term(4, StatusView::NeedsYou),
        ]);
        assert_eq!(needs_you_count(&v), 2);
        assert_eq!(needs_you_count(&OverviewView::default()), 0);
    }

    #[test]
    fn one_terminal_is_counted_in_the_singular() {
        let (m, _) = tray_model(
            &one(vec![term(1, StatusView::NeedsYou)]),
            &MenuState::default(),
        );
        assert_eq!(m.tooltip, "Jetty — 1 needs you");
        assert_eq!(labels(&m.menu)[0], "1 needs you");
    }

    #[test]
    #[allow(clippy::too_many_lines)] // one menu, checked entry by entry
    fn menu_lists_workspaces_terminals_then_commands() {
        let (m, actions) = tray_model(&two_workspaces(), &MenuState::default());
        assert_eq!(m.tooltip, "Jetty — 2 need you");
        assert!(m.attention);
        assert!(!m.badge.is_empty());
        let top = labels(&m.menu);
        assert_eq!(
            top,
            [
                "2 need you",
                "api — window 3",
                "docs — detached",
                "---",
                "Open Overview",
                "New Window",
                "---",
                "Clear All Notifications",
                "Pause Notifications",
                "Hide Icon",
                "---",
                "Close All…"
            ]
        );
        assert!(matches!(
            &m.menu[0],
            MenuEntry::Action { enabled: false, .. }
        ));
        let MenuEntry::Submenu { items, .. } = &m.menu[1] else {
            panic!()
        };
        assert_eq!(labels(items), ["t1 — Needs you", "t2 — Working"]);
        let MenuEntry::Submenu { items: pause, .. } = &m.menu[8] else {
            panic!()
        };
        assert_eq!(labels(pause), ["For 1 Hour", "Until Tomorrow"]);
        let MenuEntry::Submenu { items: hide, .. } = &m.menu[9] else {
            panic!()
        };
        assert_eq!(labels(hide), ["Until Next Launch", "Permanently"]);
        // Stable ids: each fixed entry has its reserved id, each terminal an id from its terminal id.
        for (items, label, id, action) in [
            (
                &m.menu,
                "Open Overview",
                ids::OPEN_OVERVIEW,
                TrayAction::OpenOverview,
            ),
            (
                &m.menu,
                "New Window",
                ids::NEW_WINDOW,
                TrayAction::NewWindow,
            ),
            (&m.menu, "Close All…", ids::CLOSE_ALL, TrayAction::CloseAll),
            (
                &m.menu,
                "Clear All Notifications",
                ids::CLEAR,
                TrayAction::ClearNotifications,
            ),
            (
                hide,
                "Permanently",
                ids::HIDE_PERMANENTLY,
                TrayAction::HidePermanently,
            ),
            (
                hide,
                "Until Next Launch",
                ids::HIDE_UNTIL_RESTART,
                TrayAction::HideUntilRestart,
            ),
            (pause, "For 1 Hour", ids::PAUSE_HOUR, TrayAction::PauseHour),
            (
                pause,
                "Until Tomorrow",
                ids::PAUSE_UNTIL_TOMORROW,
                TrayAction::PauseUntilTomorrow,
            ),
        ] {
            assert_eq!(id_of(items, label), id, "{label}");
            assert_eq!(actions.get(id), Some(&action), "{label}");
        }
        let t1 = id_of(items, "t1 — Needs you");
        assert_eq!(actions.get(t1), Some(&TrayAction::Reveal(tid(1))));
        assert_eq!(actions.id_of(&TrayAction::Reveal(tid(1))), Some(t1));
        // The header is not an action: a click on it does nothing.
        assert_eq!(id_of_any(&m.menu, "2 need you"), ids::HEADER);
        assert_eq!(actions.get(ids::HEADER), None);
        let mut all = Vec::new();
        fn walk(items: &[MenuEntry], ids: &mut Vec<u32>) {
            for i in items {
                match i {
                    MenuEntry::Action { id, .. } => ids.push(*id),
                    MenuEntry::Submenu { items, .. } => walk(items, ids),
                    _ => {}
                }
            }
        }
        walk(&m.menu, &mut all);
        let n = all.len();
        all.sort_unstable();
        all.dedup();
        assert_eq!(all.len(), n, "every id once");
        assert!(all.iter().all(|&id| (1..=ids::MAX).contains(&id)));
    }

    #[test]
    fn ids_are_stable_across_rebuilds() {
        let before = one(vec![
            term(1, StatusView::Idle),
            term(2, StatusView::Idle),
            term(3, StatusView::Idle),
        ]);
        let (_, old) = tray_model(&before, &MenuState::default());
        // The first terminal closes: nothing after it moves.
        let after = one(vec![
            term(2, StatusView::NeedsYou),
            term(3, StatusView::Idle),
        ]);
        let (_, new) = tray_model(&after, &MenuState::default());
        for (id, action) in &old.0 {
            if *action == TrayAction::Reveal(tid(1)) {
                assert_eq!(new.get(*id), None, "a vanished terminal's id does nothing");
            } else {
                assert_eq!(new.get(*id), Some(action), "{action:?} keeps id {id}");
            }
        }
        // Pausing swaps the Pause entries for Resume; the rest keep their ids.
        let (_, paused) = tray_model(&after, &MenuState { paused: true });
        assert_eq!(paused.get(ids::RESUME), Some(&TrayAction::Resume));
        assert_eq!(paused.get(ids::PAUSE_HOUR), None);
        assert_eq!(
            paused.get(ids::HIDE_PERMANENTLY),
            Some(&TrayAction::HidePermanently)
        );
    }

    /// Every item of `items` as `(id, kind)`, with `kind` one of `action`, `submenu`, `separator`.
    fn kinds(items: &[MenuEntry], out: &mut Vec<(u32, &'static str)>) {
        for i in items {
            match i {
                MenuEntry::Action { id, .. } => out.push((*id, "action")),
                MenuEntry::Submenu { id, items, .. } => {
                    out.push((*id, "submenu"));
                    kinds(items, out);
                }
                MenuEntry::Separator { id } => out.push((*id, "separator")),
            }
        }
    }

    fn menu_kinds(v: &OverviewView, paused: bool) -> Vec<(u32, &'static str)> {
        let (m, _) = tray_model(v, &MenuState { paused });
        let mut out = Vec::new();
        kinds(&m.menu, &mut out);
        out
    }

    #[test]
    #[allow(clippy::too_many_lines)] // one scenario per menu, each checked the same way
    fn no_id_changes_kind_when_the_menu_changes() {
        let more = view(
            (1..=25)
                .map(|i| {
                    ws(
                        i,
                        &format!("w{i}"),
                        Some(i),
                        vec![term(i, StatusView::Idle)],
                    )
                })
                .collect(),
        );
        let mut three = two_workspaces();
        three
            .workspaces
            .push(ws(3, "web", Some(4), vec![term(4, StatusView::Idle)]));
        let mut without_first = two_workspaces();
        without_first.workspaces.remove(0);
        // A workspace and a terminal with one number; a workspace id beyond the range; the largest ids in range.
        let same_number = view(vec![ws(
            5,
            "five",
            Some(1),
            vec![term(5, StatusView::Idle)],
        )]);
        let beyond = view(vec![
            ws(
                u64::from(ids::FIRST_WORKSPACE),
                "beyond",
                Some(1),
                vec![term(9, StatusView::Idle)],
            ),
            ws(2, "docs", None, vec![term(3, StatusView::Idle)]),
        ]);
        let edge = view(vec![
            ws(
                u64::from(ids::MAX - ids::FIRST_WORKSPACE),
                "last workspace",
                Some(1),
                vec![term(
                    u64::from(ids::LAST_TERMINAL - ids::FIRST_TERMINAL),
                    StatusView::Idle,
                )],
            ),
            ws(
                0,
                "first workspace",
                Some(2),
                vec![term(0, StatusView::Idle)],
            ),
        ]);
        let views = [
            OverviewView::default(),
            two_workspaces(),
            three,
            without_first,
            more,
            same_number,
            beyond,
            edge,
        ];
        let mut seen: BTreeMap<u32, &str> = BTreeMap::new();
        for v in &views {
            for paused in [false, true] {
                let menu = menu_kinds(v, paused);
                let mut ids: Vec<u32> = menu.iter().map(|(id, _)| *id).collect();
                let n = ids.len();
                ids.sort_unstable();
                ids.dedup();
                assert_eq!(ids.len(), n, "an id twice in one menu: {menu:?}");
                for (id, kind) in menu {
                    assert!((1..=ids::MAX).contains(&id), "id {id} out of range");
                    assert_eq!(
                        *seen.entry(id).or_insert(kind),
                        kind,
                        "id {id} changed kind"
                    );
                }
            }
        }
        // The kinds came from several menus: the check saw a submenu, a separator and an action of each sort.
        for kind in ["action", "submenu", "separator"] {
            assert!(seen.values().any(|k| *k == kind), "no {kind} seen");
        }
        // Each pair that moves an id: a workspace's submenu id is its own, and a terminal's is not a workspace's.
        let id_of_submenu = |v: &OverviewView, name: &str| {
            let (m, _) = tray_model(v, &MenuState::default());
            m.menu
                .iter()
                .find_map(|i| match i {
                    MenuEntry::Submenu { id, label, .. } if label.starts_with(name) => Some(*id),
                    _ => None,
                })
                .unwrap_or_else(|| panic!("no submenu {name}"))
        };
        assert_eq!(
            id_of_submenu(&views[1], "docs"),
            id_of_submenu(&views[3], "docs"),
            "removing the first workspace moves no other"
        );
        assert_eq!(
            id_of_submenu(&views[1], "docs"),
            id_of_submenu(&views[2], "docs"),
            "adding a workspace moves no other"
        );
        assert_eq!(
            id_of_submenu(&views[1], "docs"),
            ids::FIRST_WORKSPACE + 2,
            "a workspace's submenu id derives from its id"
        );
        // The workspace beyond the range is left to the Overview, with its terminals.
        let (m, actions) = tray_model(&views[6], &MenuState::default());
        assert!(!labels(&m.menu).iter().any(|l| l.starts_with("beyond")));
        assert_eq!(actions.get(ids::MORE), Some(&TrayAction::OpenOverview));
        assert_eq!(actions.id_of(&TrayAction::Reveal(tid(9))), None);
    }

    #[test]
    fn terminals_beyond_the_id_range_are_left_to_the_overview() {
        let huge = u64::from(ids::LAST_TERMINAL - ids::FIRST_TERMINAL + 1);
        let (m, actions) = tray_model(
            &one(vec![term(huge, StatusView::Idle)]),
            &MenuState::default(),
        );
        assert!(
            !actions
                .0
                .values()
                .any(|a| matches!(a, TrayAction::Reveal(_)))
        );
        assert!(labels(&m.menu).contains(&"More in the Overview…".to_owned()));
        assert_eq!(actions.get(ids::MORE), Some(&TrayAction::OpenOverview));
    }

    #[test]
    fn quiet_menu_has_no_attention() {
        let (m, _) = tray_model(&one(vec![term(1, StatusView::Done)]), &MenuState::default());
        assert_eq!(m.tooltip, "Jetty");
        assert!(!m.attention);
        assert!(m.badge.is_empty());
        assert_eq!(labels(&m.menu)[0], "Nothing needs you");
    }

    #[test]
    fn paused_menu_offers_resume() {
        let (m, actions) = tray_model(&two_workspaces(), &MenuState { paused: true });
        let l = labels(&m.menu);
        assert!(l.contains(&"Resume Notifications".to_owned()), "{l:?}");
        assert!(!l.contains(&"Pause Notifications".to_owned()));
        assert_eq!(id_of(&m.menu, "Resume Notifications"), ids::RESUME);
        assert_eq!(actions.get(ids::RESUME), Some(&TrayAction::Resume));
    }

    #[test]
    fn menu_caps_long_lists() {
        let many_ws = view(
            (1..=25)
                .map(|i| {
                    ws(
                        i,
                        &format!("w{i}"),
                        Some(i),
                        vec![term(i, StatusView::Idle)],
                    )
                })
                .collect(),
        );
        let (m, actions) = tray_model(&many_ws, &MenuState::default());
        let subs = m
            .menu
            .iter()
            .filter(|i| matches!(i, MenuEntry::Submenu { label, .. } if label.starts_with('w')))
            .count();
        assert_eq!(subs, 20);
        assert_eq!(id_of(&m.menu, "More in the Overview…"), ids::MORE);
        assert_eq!(actions.get(ids::MORE), Some(&TrayAction::OpenOverview));
        let many_t = one((1..=40).map(|i| term(i, StatusView::Idle)).collect());
        let (m, _) = tray_model(&many_t, &MenuState::default());
        let MenuEntry::Submenu { items, .. } = &m.menu[1] else {
            panic!()
        };
        assert_eq!(items.len(), 30);
        assert!(labels(&m.menu).contains(&"More in the Overview…".to_owned()));
        // No cap hit, no entry.
        let (m, _) = tray_model(&two_workspaces(), &MenuState::default());
        assert!(!labels(&m.menu).contains(&"More in the Overview…".to_owned()));
    }

    #[test]
    fn labels_are_cleaned_and_capped() {
        // The `_` is left alone: jetty-dbus doubles it for dbusmenu.
        let nasty = format!("a\x1b[31m_b\n{}", "x".repeat(5000));
        let mut w = ws(
            1,
            &nasty,
            Some(1),
            vec![with(term(1, StatusView::Idle), |t| t.title = nasty.clone())],
        );
        w.window = None;
        let (m, _) = tray_model(&view(vec![w]), &MenuState::default());
        let MenuEntry::Submenu { label, items, .. } = &m.menu[1] else {
            panic!()
        };
        assert!(label.starts_with("a[31m_b x"), "{label}");
        assert_eq!(label.chars().count(), 61 + " — detached".chars().count());
        let MenuEntry::Action { label, .. } = &items[0] else {
            panic!()
        };
        assert_eq!(label.chars().count(), 61);
        assert!(!label.contains('\x1b') && !label.contains('\n'));
        let (m, _) = tray_model(
            &one(vec![with(term(1, StatusView::Idle), |t| {
                t.title = "\x07".into();
            })]),
            &MenuState::default(),
        );
        let MenuEntry::Submenu { items, .. } = &m.menu[1] else {
            panic!()
        };
        assert_eq!(labels(items), ["Terminal"]);
    }

    #[test]
    fn spoofing_characters_never_reach_a_menu_label() {
        let only = "\u{202e}\u{200b}\u{2066}\u{feff}";
        let spaced: String = "y"
            .chars()
            .cycle()
            .take(60)
            .flat_map(|c| [c, '\u{202e}'])
            .collect();
        let w = ws(
            1,
            &format!("n{only}m"),
            Some(1),
            vec![
                with(term(1, StatusView::Idle), |t| t.title = only.into()),
                with(term(2, StatusView::Idle), |t| t.title = spaced.clone()),
            ],
        );
        let (m, _) = tray_model(&view(vec![w]), &MenuState::default());
        let MenuEntry::Submenu { label, items, .. } = &m.menu[1] else {
            panic!()
        };
        assert!(label.starts_with("nm"), "{label}");
        assert_eq!(labels(items)[0], "Terminal");
        assert_eq!(labels(items)[1], "y".repeat(60));
        assert!(labels(&m.menu).iter().all(|l| !l.contains('\u{202e}')));
    }

    #[test]
    fn idle_terminals_have_no_state_suffix() {
        let (m, _) = tray_model(&one(vec![term(1, StatusView::Idle)]), &MenuState::default());
        let MenuEntry::Submenu { items, .. } = &m.menu[1] else {
            panic!()
        };
        assert_eq!(labels(items), ["t1"]);
    }

    #[test]
    fn scratch_is_labelled_scratch() {
        let mut w = ws(1, "w", Some(1), vec![]);
        w.scratch_terminal = Some(term(7, StatusView::Idle));
        let (m, _) = tray_model(&view(vec![w]), &MenuState::default());
        let MenuEntry::Submenu { items, .. } = &m.menu[1] else {
            panic!()
        };
        assert_eq!(labels(items), ["Scratch"]);
        let _ = action("");
    }
}
