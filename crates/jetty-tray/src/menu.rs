//! The tray menu: the terminals by workspace, then commands.

use crate::badge::badge_argb;
use crate::policy::{clean, label};
use jetty_dbus::{MenuItem, TrayModel};
use jetty_protocol::{AttentionView, OverviewTerminal, OverviewView, StatusView, TerminalId};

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

/// Collects the actions as items are made, so an item's id is its action's index plus one (id 0 is the dbusmenu
/// root).
#[derive(Default)]
struct Actions(Vec<TrayAction>);

impl Actions {
    fn item(&mut self, label: impl Into<String>, action: TrayAction, enabled: bool) -> MenuItem {
        self.0.push(action);
        let id = u32::try_from(self.0.len()).unwrap_or(u32::MAX);
        MenuItem::Action {
            id,
            label: label.into(),
            enabled,
        }
    }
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

/// The tray item for `view` and the actions its menu ids index (id = index + 1).
pub fn tray_model(view: &OverviewView, state: &MenuState) -> (TrayModel, Vec<TrayAction>) {
    let count = needs_you_count(view);
    let mut a = Actions::default();
    let mut menu = Vec::new();
    // The header is a disabled entry; its action is never reported, so any one fills the slot.
    let header = if count == 0 {
        "Nothing needs you".to_owned()
    } else {
        format!("{count} need you")
    };
    menu.push(a.item(header, TrayAction::OpenOverview, false));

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
            .map(|(t, scratch)| {
                a.item(
                    terminal_label(t, scratch),
                    TrayAction::Reveal(t.view.id),
                    true,
                )
            })
            .collect::<Vec<_>>();
        listed += items.len();
        menu.push(MenuItem::Submenu { label: name, items });
    }
    if more {
        menu.push(a.item("More in the Overview…", TrayAction::OpenOverview, true));
    }
    menu.push(MenuItem::Separator);
    menu.push(a.item("Open Overview", TrayAction::OpenOverview, true));
    menu.push(a.item("New Window", TrayAction::NewWindow, true));
    menu.push(MenuItem::Separator);
    menu.push(a.item(
        "Clear All Notifications",
        TrayAction::ClearNotifications,
        true,
    ));
    if state.paused {
        menu.push(a.item("Resume Notifications", TrayAction::Resume, true));
    } else {
        menu.push(MenuItem::Submenu {
            label: "Pause Notifications".into(),
            items: vec![
                a.item("For 1 Hour", TrayAction::PauseHour, true),
                a.item("Until Tomorrow", TrayAction::PauseUntilTomorrow, true),
            ],
        });
    }
    menu.push(MenuItem::Submenu {
        label: "Hide Icon".into(),
        items: vec![
            a.item("Until Next Launch", TrayAction::HideUntilRestart, true),
            a.item("Permanently", TrayAction::HidePermanently, true),
        ],
    });
    menu.push(MenuItem::Separator);
    menu.push(a.item("Close All…", TrayAction::CloseAll, true));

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
    (model, a.0)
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
                MenuItem::Action { id, label: l, .. } if l == label => Some(*id),
                _ => None,
            })
            .unwrap_or_else(|| panic!("no action {label} in {items:?}"))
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
        // R22: an item's id is its action's index plus one.
        assert_eq!(
            actions[(id_of(items, "t1 — Needs you") - 1) as usize],
            TrayAction::Reveal(tid(1))
        );
        assert_eq!(
            actions[(id_of(&m.menu, "Open Overview") - 1) as usize],
            TrayAction::OpenOverview
        );
        assert_eq!(
            actions[(id_of(&m.menu, "New Window") - 1) as usize],
            TrayAction::NewWindow
        );
        assert_eq!(
            actions[(id_of(&m.menu, "Close All…") - 1) as usize],
            TrayAction::CloseAll
        );
        assert_eq!(
            actions[(id_of(&m.menu, "Clear All Notifications") - 1) as usize],
            TrayAction::ClearNotifications
        );
        assert_eq!(
            actions[(id_of(hide, "Permanently") - 1) as usize],
            TrayAction::HidePermanently
        );
        assert_eq!(
            actions[(id_of(pause, "For 1 Hour") - 1) as usize],
            TrayAction::PauseHour
        );
        assert_eq!(
            actions[(id_of(pause, "Until Tomorrow") - 1) as usize],
            TrayAction::PauseUntilTomorrow
        );
        assert_eq!(
            actions[(id_of(hide, "Until Next Launch") - 1) as usize],
            TrayAction::HideUntilRestart
        );
        let mut ids = Vec::new();
        fn walk(items: &[MenuItem], ids: &mut Vec<u32>) {
            for i in items {
                match i {
                    MenuItem::Action { id, .. } => ids.push(*id),
                    MenuItem::Submenu { items, .. } => walk(items, ids),
                    _ => {}
                }
            }
        }
        walk(&m.menu, &mut ids);
        let n = u32::try_from(actions.len()).unwrap_or(0);
        ids.sort_unstable();
        assert_eq!(
            ids,
            (1..=n).collect::<Vec<_>>(),
            "ids are 1..=actions, each once"
        );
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
        assert_eq!(
            actions[(id_of(&m.menu, "Resume Notifications") - 1) as usize],
            TrayAction::Resume
        );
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
        assert_eq!(
            actions[(id_of(&m.menu, "More in the Overview…") - 1) as usize],
            TrayAction::OpenOverview
        );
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
