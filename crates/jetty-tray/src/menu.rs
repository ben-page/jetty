//! The tray menu: the terminals by workspace, then commands.
//!
//! Menu ids are stable across rebuilds. A dbusmenu click carries only the id, not the layout revision the host
//! showed, so a host may report an id from the menu before the last rebuild: the same id must still mean the same
//! thing, or nothing. Each fixed entry has a reserved id ([`ids`]); a terminal's entry has
//! [`ids::FIRST_TERMINAL`] plus its terminal id, so it never collides with a reserved one, and a terminal that has
//! gone leaves an id that does nothing.

use std::collections::BTreeMap;

use crate::badge::badge_argb;
use crate::policy::{clean, label};
use jetty_dbus::{MAX_ACTION_ID, MenuItem, TrayModel};
use jetty_protocol::{AttentionView, OverviewTerminal, OverviewView, StatusView, TerminalId};

/// The reserved menu ids.
pub mod ids {
    /// The disabled "N need you" header: not an action.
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
    /// A terminal's entry is this plus its terminal id (when that stays within `jetty_dbus::MAX_ACTION_ID`).
    pub const FIRST_TERMINAL: u32 = 1000;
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
    fn item(&mut self, id: u32, label: impl Into<String>, action: TrayAction) -> MenuItem {
        self.0.insert(id, action);
        MenuItem::Action {
            id,
            label: label.into(),
            enabled: true,
        }
    }
}

/// The stable id of `term`'s entry, if its terminal id fits the dbusmenu id range.
fn terminal_id(term: TerminalId) -> Option<u32> {
    u64::from(ids::FIRST_TERMINAL)
        .checked_add(term.0)
        .and_then(|id| u32::try_from(id).ok())
        .filter(|&id| id <= MAX_ACTION_ID)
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
fn terminal_entries(view: &OverviewView, a: &mut MenuActions, menu: &mut Vec<MenuItem>) -> bool {
    let (mut listed, mut more) = (0, false);
    let mut workspaces = 0;
    for w in &view.workspaces {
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
        menu.push(MenuItem::Submenu { label: name, items });
    }
    more
}

/// Appends the fixed commands to `menu`.
fn commands(state: &MenuState, a: &mut MenuActions, menu: &mut Vec<MenuItem>) {
    menu.push(MenuItem::Separator);
    menu.push(a.item(
        ids::OPEN_OVERVIEW,
        "Open Overview",
        TrayAction::OpenOverview,
    ));
    menu.push(a.item(ids::NEW_WINDOW, "New Window", TrayAction::NewWindow));
    menu.push(MenuItem::Separator);
    menu.push(a.item(
        ids::CLEAR,
        "Clear All Notifications",
        TrayAction::ClearNotifications,
    ));
    if state.paused {
        menu.push(a.item(ids::RESUME, "Resume Notifications", TrayAction::Resume));
    } else {
        menu.push(MenuItem::Submenu {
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
    menu.push(MenuItem::Submenu {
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
    menu.push(MenuItem::Separator);
    menu.push(a.item(ids::CLOSE_ALL, "Close All…", TrayAction::CloseAll));
}

/// The tray item for `view` and what its menu ids do (stable across rebuilds; see the module docs).
pub fn tray_model(view: &OverviewView, state: &MenuState) -> (TrayModel, MenuActions) {
    let count = needs_you_count(view);
    let mut a = MenuActions::default();
    let mut menu = Vec::new();
    let header = if count == 0 {
        "Nothing needs you".to_owned()
    } else {
        format!("{count} need you")
    };
    menu.push(MenuItem::Action {
        id: ids::HEADER,
        label: header,
        enabled: false,
    });

    let more = terminal_entries(view, &mut a, &mut menu);
    if more {
        menu.push(a.item(ids::MORE, "More in the Overview…", TrayAction::OpenOverview));
    }
    commands(state, &mut a, &mut menu);

    let badge = badge_argb(count, BADGE_SIZE);
    let model = TrayModel {
        tooltip: if count == 0 {
            "Jetty".into()
        } else {
            format!("Jetty — {count} need you")
        },
        attention: count > 0,
        badge_size: if badge.is_empty() { 0 } else { BADGE_SIZE },
        badge,
        // The helper adds the icon pixmaps: they are artwork, not a decision.
        icon_pixmaps: Vec::new(),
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
    use jetty_dbus::MenuItem;
    use jetty_protocol::StatusView;

    fn action(label: &str) -> MenuItem {
        MenuItem::Action {
            id: 0,
            label: label.into(),
            enabled: true,
        }
    }

    fn labels(items: &[MenuItem]) -> Vec<String> {
        items
            .iter()
            .map(|i| match i {
                MenuItem::Action { label, .. } | MenuItem::Submenu { label, .. } => label.clone(),
                _ => "---".into(),
            })
            .collect()
    }

    fn id_of(items: &[MenuItem], label: &str) -> u32 {
        items
            .iter()
            .find_map(|i| match i {
                MenuItem::Action {
                    id,
                    label: l,
                    enabled: true,
                } if l == label => Some(*id),
                _ => None,
            })
            .unwrap_or_else(|| panic!("no action {label} in {items:?}"))
    }

    /// The id of the entry labelled `label`, enabled or not.
    fn id_of_any(items: &[MenuItem], label: &str) -> u32 {
        items
            .iter()
            .find_map(|i| match i {
                MenuItem::Action { id, label: l, .. } if l == label => Some(*id),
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
            MenuItem::Action { enabled: false, .. }
        ));
        let MenuItem::Submenu { items, .. } = &m.menu[1] else {
            panic!()
        };
        assert_eq!(labels(items), ["t1 — Needs you", "t2 — Working"]);
        let MenuItem::Submenu { items: pause, .. } = &m.menu[8] else {
            panic!()
        };
        assert_eq!(labels(pause), ["For 1 Hour", "Until Tomorrow"]);
        let MenuItem::Submenu { items: hide, .. } = &m.menu[9] else {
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
        fn walk(items: &[MenuItem], ids: &mut Vec<u32>) {
            for i in items {
                match i {
                    MenuItem::Action { id, .. } => ids.push(*id),
                    MenuItem::Submenu { items, .. } => walk(items, ids),
                    _ => {}
                }
            }
        }
        walk(&m.menu, &mut all);
        let n = all.len();
        all.sort_unstable();
        all.dedup();
        assert_eq!(all.len(), n, "every id once");
        assert!(
            all.iter()
                .all(|&id| (1..=jetty_dbus::MAX_ACTION_ID).contains(&id))
        );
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

    #[test]
    fn terminals_beyond_the_id_range_are_left_to_the_overview() {
        let huge = u64::from(jetty_dbus::MAX_ACTION_ID);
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
            .filter(|i| matches!(i, MenuItem::Submenu { label, .. } if label.starts_with('w')))
            .count();
        assert_eq!(subs, 20);
        assert_eq!(id_of(&m.menu, "More in the Overview…"), ids::MORE);
        assert_eq!(actions.get(ids::MORE), Some(&TrayAction::OpenOverview));
        let many_t = one((1..=40).map(|i| term(i, StatusView::Idle)).collect());
        let (m, _) = tray_model(&many_t, &MenuState::default());
        let MenuItem::Submenu { items, .. } = &m.menu[1] else {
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
        let MenuItem::Submenu { label, items } = &m.menu[1] else {
            panic!()
        };
        assert!(label.starts_with("a[31m_b x"), "{label}");
        assert_eq!(label.chars().count(), 61 + " — detached".chars().count());
        let MenuItem::Action { label, .. } = &items[0] else {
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
        let MenuItem::Submenu { items, .. } = &m.menu[1] else {
            panic!()
        };
        assert_eq!(labels(items), ["Terminal"]);
    }

    #[test]
    fn idle_terminals_have_no_state_suffix() {
        let (m, _) = tray_model(&one(vec![term(1, StatusView::Idle)]), &MenuState::default());
        let MenuItem::Submenu { items, .. } = &m.menu[1] else {
            panic!()
        };
        assert_eq!(labels(items), ["t1"]);
    }

    #[test]
    fn scratch_is_labelled_scratch() {
        let mut w = ws(1, "w", Some(1), vec![]);
        w.scratch_terminal = Some(term(7, StatusView::Idle));
        let (m, _) = tray_model(&view(vec![w]), &MenuState::default());
        let MenuItem::Submenu { items, .. } = &m.menu[1] else {
            panic!()
        };
        assert_eq!(labels(items), ["Scratch"]);
        let _ = action("");
    }
}
