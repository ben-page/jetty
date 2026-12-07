//! Keyboard routing and shortcut actions: resize mode, typed bytes, paste,
//! pane focus, tab cycling and scrolling.

use egui::Key;
use jetty_config::Action;
use jetty_core::FocusDir;
use jetty_protocol::{ClientMsg, SplitDir, TerminalId};

use super::ClientApp;
use crate::input::{PasteError, paste_bytes};
use crate::input_router::{ResizeKey, Routed, resize_key};
use crate::menus::Command;

impl ClientApp {
    /// Routes this frame's keyboard events to menu mode, shortcuts or the
    /// terminal the keyboard drives (the scratch terminal when it has focus).
    /// Nothing goes to the terminal while a dialog is open or menu mode is on.
    pub(super) fn handle_keys(&mut self) {
        self.events.clear();
        let events = &mut self.events;
        self.ctx.input(|i| events.extend(i.events.iter().cloned()));
        self.end_stale_resize_mode();
        self.end_stale_menu_mode();
        if self.dialog.is_some() {
            self.forward_clipboard_keys_to_dialog();
            return;
        }
        let modes = self
            .key_target()
            .and_then(|t| self.terms.get(&t))
            .map_or_default(|v| v.modes);
        let events = std::mem::take(&mut self.events);
        for ev in &events {
            // Menu mode sees every event first; its keys reach nothing else.
            if self.menu_mode_event(ev) {
                continue;
            }
            // In resize mode the arrows, Enter and Escape are the mode's.
            let mut leaves = false;
            if self.resize_mode.is_some()
                && let egui::Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } = ev
            {
                match resize_key(*key, *modifiers) {
                    ResizeKey::Nudge(dir, cells) => {
                        self.nudge_pane(dir, cells);
                        continue;
                    }
                    ResizeKey::Finish => {
                        self.resize_mode = None;
                        continue;
                    }
                    ResizeKey::Other => leaves = true,
                }
            }
            let routed = self
                .keys
                .route(ev, &self.bindings, &self.profiles.bindings, &modes);
            // The mode's own chord toggles it off (in `run`) instead.
            if leaves && !matches!(routed, Some(Routed::Action(Action::ResizeMode))) {
                self.resize_mode = None;
            }
            match routed {
                // Holding the chord that just closed the palette must not
                // reopen it.
                Some(Routed::Action(Action::CommandPalette))
                    if matches!(ev, egui::Event::Key { repeat: true, .. }) => {}
                Some(Routed::Action(a)) => self.run_action(a),
                Some(Routed::Profile(i)) => self.run(Command::NewTabWith(i)),
                Some(Routed::Bytes(bytes)) => self.type_bytes(bytes),
                Some(Routed::Paste(text)) => self.paste_text(&text),
                None => {}
            }
        }
        self.events = events;
    }

    /// Ends resize mode when a dialog (the palette included) opens, the
    /// scratch terminal takes the keyboard, the window loses focus, or the
    /// active tab is not the one the mode began in.
    fn end_stale_resize_mode(&mut self) {
        let Some(tab) = self.resize_mode else { return };
        let focused = self.ctx.input(|i| i.focused);
        if self.dialog.is_some()
            || self.scratch_has_keys()
            || !focused
            || self.active_tab_id() != Some(tab)
        {
            self.resize_mode = None;
        }
    }

    /// Moves the focused pane's edge `cells` cells towards `dir` (the
    /// innermost split across that axis), sending the new ratio.
    pub(super) fn nudge_pane(&mut self, dir: FocusDir, cells: u16) {
        if self.scratch_has_keys() {
            return;
        }
        let (Some(from), Some(ws)) = (self.focused, &self.ws) else {
            return;
        };
        let Some(tab) = usize::try_from(ws.active_tab)
            .ok()
            .and_then(|i| ws.tabs.get(i))
        else {
            return;
        };
        let a = self.geom.area;
        let area = jetty_core::Rect {
            x: a.left(),
            y: a.top(),
            w: a.width().max(1.0),
            h: a.height().max(1.0),
        };
        let cell_px = match dir {
            FocusDir::Left | FocusDir::Right => self.cell_px.0,
            FocusDir::Up | FocusDir::Down => self.cell_px.1,
        };
        let step = f32::from(cells) * cell_px / self.ppp;
        if let Some((sep, ratio)) = crate::panes::nudge(&tab.layout, area, from, dir, step) {
            self.commit_ratio(&sep, ratio);
        }
    }

    /// The app turns egui's clipboard shortcuts off (so Ctrl+C/V/X reach the
    /// shell); a dialog's text field still gets them through these requests.
    fn forward_clipboard_keys_to_dialog(&self) {
        for ev in &self.events {
            if let egui::Event::Key {
                key,
                pressed: true,
                modifiers,
                ..
            } = ev
                && modifiers.command_only()
            {
                let cmd = match key {
                    Key::C => egui::ViewportCommand::RequestCopy,
                    Key::X => egui::ViewportCommand::RequestCut,
                    Key::V => egui::ViewportCommand::RequestPaste,
                    _ => continue,
                };
                self.ctx.send_viewport_cmd(cmd);
            }
        }
    }

    /// Sends typed bytes to the keyboard's terminal, returning it to the live
    /// screen first if it was scrolled back.
    fn type_bytes(&mut self, bytes: Vec<u8>) {
        let Some(term) = self.key_target() else {
            return;
        };
        if self.terms.get(&term).is_some_and(|v| v.display_offset > 0) {
            self.scroll(term, None);
        }
        self.selection = None;
        self.send(ClientMsg::Input { term, bytes });
    }

    /// Clipboard text arrived; it is pasted only if the paste action asked
    /// for it.
    fn paste_text(&mut self, text: &str) {
        let Some(term) = self.pending_paste.take() else {
            return;
        };
        self.paste_to(term, text);
    }

    /// Pastes `text` into `term` with its paste modes.
    pub(super) fn paste_to(&mut self, term: TerminalId, text: &str) {
        let modes = self.terms.get(&term).map_or_default(|v| v.modes);
        match paste_bytes(text, &modes) {
            Ok(bytes) => {
                let text = String::from_utf8(bytes)
                    .unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned());
                if self.terms.get(&term).is_some_and(|v| v.display_offset > 0) {
                    self.scroll(term, None);
                }
                self.send(ClientMsg::Paste { term, text });
            }
            Err(e @ PasteError::TooLarge { .. }) => self.show_notice(format!("Not pasted: {e}")),
        }
    }

    /// Carries out a shortcut. Splits act on the focused pane; closing,
    /// pasting, selecting and scrolling act on the keyboard's terminal (the
    /// scratch terminal when it has focus).
    pub(super) fn run_action(&mut self, action: Action) {
        let focused = self.focused;
        let keys = self.key_target();
        let cmd = match action {
            Action::NewTab => Some(Command::NewTab),
            Action::NewWindow => Some(Command::NewWindow),
            Action::ClosePane => keys.map(Command::CloseTerminal),
            Action::SplitRight => focused.map(|t| Command::Split(t, SplitDir::Right)),
            Action::SplitDown => focused.map(|t| Command::Split(t, SplitDir::Down)),
            Action::FocusLeft => return self.move_focus(FocusDir::Left),
            Action::FocusRight => return self.move_focus(FocusDir::Right),
            Action::FocusUp => return self.move_focus(FocusDir::Up),
            Action::FocusDown => return self.move_focus(FocusDir::Down),
            Action::NextTab => return self.cycle_tab(true),
            Action::PrevTab => return self.cycle_tab(false),
            Action::Copy => Some(Command::Copy),
            Action::Paste => keys.map(Command::Paste),
            Action::SelectAll => keys.map(Command::SelectAll),
            Action::ScrollPageUp => return self.scroll_page(true),
            Action::ScrollPageDown => return self.scroll_page(false),
            Action::FontBigger => Some(Command::FontBigger),
            Action::FontSmaller => Some(Command::FontSmaller),
            Action::FontReset => Some(Command::FontReset),
            Action::CommandPalette => Some(Command::OpenPalette),
            Action::ToggleScratch => Some(Command::ToggleScratch),
            Action::PromoteScratch => Some(Command::PromoteScratch),
            Action::CloseWindow => Some(Command::CloseWindow),
            Action::QuitAll => Some(Command::QuitAll),
            Action::MoveTabToNewWindow => self
                .ws
                .as_ref()
                .and_then(|w| usize::try_from(w.active_tab).ok())
                .map(Command::MoveTabToNewWindow),
            Action::ResizeMode => Some(Command::ResizeMode),
            Action::ResizeLeft => Some(Command::Resize(FocusDir::Left)),
            Action::ResizeRight => Some(Command::Resize(FocusDir::Right)),
            Action::ResizeUp => Some(Command::Resize(FocusDir::Up)),
            Action::ResizeDown => Some(Command::Resize(FocusDir::Down)),
            Action::MenuMode => return self.toggle_menu_mode(),
            _ => None,
        };
        if let Some(c) = cmd {
            self.run(c);
        }
    }

    /// Moves pane focus; does nothing while the scratch terminal has the
    /// keyboard.
    fn move_focus(&mut self, dir: FocusDir) {
        if self.scratch_has_keys() {
            return;
        }
        let (Some(layout), Some(from)) = (&self.active_layout, self.focused) else {
            return;
        };
        let a = self.geom.area;
        let area = jetty_core::Rect {
            x: a.left(),
            y: a.top(),
            w: a.width().max(1.0),
            h: a.height().max(1.0),
        };
        if let Some(to) = layout.neighbor(from.into(), dir, area) {
            self.focus(to.into());
        }
    }

    /// Focuses `term` now and tells the server.
    pub(super) fn focus(&mut self, term: TerminalId) {
        if self.focused != Some(term) {
            self.focused = Some(term);
            self.send(ClientMsg::Focus { term });
        }
    }

    fn cycle_tab(&mut self, forward: bool) {
        let Some(ws) = &self.ws else { return };
        let n = ws.tabs.len();
        if n < 2 {
            return;
        }
        let cur = usize::try_from(ws.active_tab).unwrap_or(0) % n;
        let next = if forward {
            (cur + 1) % n
        } else {
            (cur + n - 1) % n
        };
        self.run(Command::SelectTab(next));
    }

    fn scroll_page(&mut self, up: bool) {
        let Some(term) = self.key_target() else {
            return;
        };
        let rows = self
            .terms
            .get(&term)
            .map_or(1, |v| i32::from(v.grid.rows.max(1)));
        self.scroll(term, Some(if up { rows } else { -rows }));
    }

    /// Scrolls `term`'s viewport by `delta` lines (positive is back into
    /// history), or back to the live screen for `None`.
    pub(super) fn scroll(&mut self, term: TerminalId, delta: Option<i32>) {
        self.send(match delta {
            Some(delta) => ClientMsg::Scroll { term, delta },
            None => ClientMsg::ScrollToBottom { term },
        });
    }
}
