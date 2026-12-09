//! Menu mode in the window (D2): every input event passes through
//! [`menu_event`] before the shortcuts and the terminal see it, and the mode
//! ends when the window loses focus or a dialog opens.

use egui::Event;

use super::ClientApp;
use super::workspaces::{alone_in_tab, only_terminal};
use crate::menu_keys::{MenuBarMode, MenuInput, MenuKey, MenuNav, menu_event};
use crate::menu_tree::TOP_MENUS;
use crate::menus::{Command, MenuContext, PanelItem, menu_popup_id, path_entries};

impl ClientApp {
    /// Gives `ev` to menu mode first: `true` when it belongs to menu mode
    /// (every key and `Text` event while the mode is on), and the caller
    /// skips it. Runs the command an entry's letter picked.
    pub(super) fn menu_mode_event(&mut self, ev: &Event) -> bool {
        let was_on = self.menu.is_on();
        let mut nav = std::mem::take(&mut self.menu);
        let (commands, consumed) = {
            let cx = self.menu_context();
            let open = |path: &[usize]| path_entries(path, &cx);
            let depth = match &nav.mode {
                MenuBarMode::Open(path) => path.len(),
                _ => 0,
            };
            let ctx = &self.ctx;
            let inside = |pos| {
                ctx.layer_id_at(pos)
                    .is_some_and(|l| (0..depth).any(|d| l.id == menu_popup_id(d)))
            };
            let input = MenuInput {
                tops: TOP_MENUS,
                open_entries: &open,
                bindings: &self.bindings,
                alt_tap: self.settings.menus.alt_tap,
                alt_letters: self.settings.menus.alt_letters,
                inside_menu: &inside,
            };
            route_in_menu_mode(&mut nav, &input, std::slice::from_ref(ev))
        };
        self.menu = nav;
        if !was_on && self.menu.is_on() {
            // A menu opened with the mouse would sit under the keyboard's.
            egui::Popup::close_all(&self.ctx);
            // One mode at a time (R-B4). The search bar and select mode take
            // every event before menu mode, so only resize mode can be on.
            self.resize_mode = None;
        }
        for c in commands {
            self.run(c);
        }
        consumed > 0
    }

    /// Ends menu mode when a dialog (the palette included) is open or the
    /// window has lost focus; forgets an Alt press either way.
    pub(super) fn end_stale_menu_mode(&mut self) {
        let focused = self.ctx.input(|i| i.focused);
        end_if_stale(&mut self.menu, self.dialog.is_some(), focused);
    }

    /// Runs the `menu_mode` action: enters menu mode when it is off, leaves
    /// it when it is on. In practice it only enters: while the mode is on,
    /// [`menu_event`] takes the chord first, and an open dialog (the
    /// palette) has already ended it. Entering ends the other modes (R-B4).
    pub(super) fn toggle_menu_mode(&mut self) {
        if self.menu.is_on() {
            self.menu.leave();
        } else {
            egui::Popup::close_all(&self.ctx);
            self.end_modes();
            self.menu.enter();
        }
    }

    /// What the menus need to know about the window.
    pub(super) fn menu_context(&self) -> MenuContext<'_> {
        let ws = self.ws.as_ref();
        MenuContext {
            focused: self.focused,
            key_target: self.key_target(),
            closed: &self.closed,
            tab_style: self.tab_style,
            tab_position: self.tab_position,
            has_selection: self.selection.is_some(),
            active_tab: ws.and_then(|w| usize::try_from(w.active_tab).ok()),
            tabs: ws.map_or(&[], |w| w.tabs.as_slice()),
            has_scratch: ws.is_some_and(|w| w.scratch.is_some()),
            bindings: &self.bindings,
            profiles: &self.settings.profiles,
            profile_bindings: &self.profiles.bindings,
            workspaces: &self.workspaces.switcher,
            focused_alone: ws
                .zip(self.focused)
                .is_some_and(|(w, t)| only_terminal(w, t)),
            focused_alone_in_tab: ws
                .zip(self.focused)
                .is_some_and(|(w, t)| alone_in_tab(w, t)),
            activity_panel: self
                .focused
                .map_or_else(PanelItem::default, |t| self.activity_panel_item(t)),
            has_workspace: self.has_workspace(),
            window_mode: self.settings.workspaces.window_mode,
        }
    }
}

/// Ends menu mode and forgets an Alt press when a dialog is open or the
/// window is not focused.
pub(super) fn end_if_stale(nav: &mut MenuNav, dialog_open: bool, focused: bool) {
    if dialog_open || !focused {
        nav.leave();
        nav.reset_tap();
    }
}

/// Routes `events` through menu mode: the commands picked, and how many
/// events menu mode consumed (none of those reach a terminal).
pub(super) fn route_in_menu_mode(
    nav: &mut MenuNav,
    input: &MenuInput<'_>,
    events: &[Event],
) -> (Vec<Command>, usize) {
    let mut commands = Vec::new();
    let mut consumed = 0;
    for ev in events {
        match menu_event(nav, input, ev) {
            None => {}
            Some(MenuKey::Run(c)) => {
                commands.push(c);
                consumed += 1;
            }
            Some(MenuKey::Consumed | MenuKey::Left) => consumed += 1,
        }
    }
    (commands, consumed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::menu_tree::Entry;
    use egui::{Key, Modifiers, Pos2};
    use jetty_config::default_bindings;

    fn key(key: Key) -> Event {
        Event::Key {
            key,
            physical_key: Some(key),
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }
    }

    fn text(t: &str) -> Event {
        Event::Text(t.to_owned())
    }

    fn window_menu(path: &[usize]) -> Vec<Entry> {
        let mut v = match path {
            [5] => vec![Entry::command("New Window", Command::NewWindow)],
            _ => Vec::new(),
        };
        crate::menu_tree::assign_letters(&mut v);
        v
    }

    fn route(nav: &mut MenuNav, events: &[Event]) -> (Vec<Command>, usize) {
        let bindings = default_bindings();
        let outside = |_: Pos2| false;
        let input = MenuInput {
            tops: TOP_MENUS,
            open_entries: &window_menu,
            bindings: &bindings,
            alt_tap: true,
            alt_letters: false,
            inside_menu: &outside,
        };
        route_in_menu_mode(nav, &input, events)
    }

    fn bar() -> MenuNav {
        let mut nav = MenuNav::default();
        nav.enter();
        nav
    }

    #[test]
    fn menu_mode_swallows_every_key_and_text() {
        let mut nav = bar();
        let events = [key(Key::X), text("x"), key(Key::Escape), text("\u{1b}")];
        assert_eq!(route(&mut nav, &events), (Vec::new(), events.len()));
        assert_eq!(nav.mode, MenuBarMode::Off);
    }

    #[test]
    fn the_text_of_the_key_that_runs_an_entry_is_swallowed() {
        let mut nav = bar();
        let events = [key(Key::N), text("n"), key(Key::N), text("n")];
        assert_eq!(
            route(&mut nav, &events),
            (vec![Command::NewWindow], events.len())
        );
        assert_eq!(nav.mode, MenuBarMode::Off);
        // The next fresh key is the terminal's again.
        assert_eq!(route(&mut nav, &[key(Key::N), text("n")]), (Vec::new(), 0));
    }

    #[test]
    fn keys_pass_through_while_off() {
        let mut nav = MenuNav::default();
        let events = [key(Key::X), text("x"), key(Key::Escape)];
        assert_eq!(route(&mut nav, &events), (Vec::new(), 0));
    }

    #[test]
    fn a_dialog_or_lost_focus_ends_menu_mode_and_forgets_alt() {
        let alt = |pressed, modifiers| Event::Key {
            key: Key::AltLeft,
            physical_key: Some(Key::AltLeft),
            pressed,
            repeat: false,
            modifiers,
        };
        for (dialog_open, focused, stale) in [
            (false, true, false),
            (true, true, true),
            (false, false, true),
            (true, false, true),
        ] {
            let mut nav = bar();
            end_if_stale(&mut nav, dialog_open, focused);
            assert_eq!(nav.is_on(), !stale, "{dialog_open} {focused}");

            // An Alt press before the dialog or the focus loss is forgotten:
            // its release is not a tap.
            let mut nav = MenuNav::default();
            route(&mut nav, &[alt(true, Modifiers::NONE)]);
            end_if_stale(&mut nav, dialog_open, focused);
            route(&mut nav, &[alt(false, Modifiers::ALT)]);
            assert_eq!(nav.is_on(), !stale, "{dialog_open} {focused}");
        }
    }

    #[test]
    fn focus_loss_leaves_menu_mode() {
        for mut nav in [bar(), {
            let mut n = MenuNav::default();
            n.open(3);
            n
        }] {
            route(&mut nav, &[Event::WindowFocused(false)]);
            assert_eq!(nav.mode, MenuBarMode::Off);
            // Keys go to the terminal again.
            assert_eq!(route(&mut nav, &[key(Key::X), text("x")]), (Vec::new(), 0));
        }
    }
}
