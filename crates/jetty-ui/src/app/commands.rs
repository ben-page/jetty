//! Keyboard routing, shortcut actions, menu commands and the modal dialogs.

use egui::{Id, Key, Modal};
use jetty_config::Action;
use jetty_core::FocusDir;
use jetty_protocol::{ClientMsg, LayoutNode, MAX_TITLE, SplitDir, TabView, TerminalId};

use super::{ClientApp, Confirmed, Dialog};
use crate::input::{PasteError, paste_bytes};
use crate::input_router::Routed;
use crate::menus::Command;
use crate::palette::{
    self, ActionSource, Palette, PaletteContext, PaletteOutcome, PaletteSource, PaletteTarget,
};
use crate::selection::{SelKind, Selection};

/// Font size limits (as validated in the settings).
const FONT_MIN: f32 = 4.0;
const FONT_MAX: f32 = 200.0;

impl ClientApp {
    /// Routes this frame's keyboard events to shortcuts or the terminal the
    /// keyboard drives (the scratch terminal when it has focus). Nothing goes
    /// to the terminal while a dialog is open.
    pub(super) fn handle_keys(&mut self) {
        self.events.clear();
        let events = &mut self.events;
        self.ctx.input(|i| events.extend(i.events.iter().cloned()));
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
            match self.keys.route(ev, &self.bindings, &modes) {
                // Holding the chord that just closed the palette must not
                // reopen it.
                Some(Routed::Action(Action::CommandPalette))
                    if matches!(ev, egui::Event::Key { repeat: true, .. }) => {}
                Some(Routed::Action(a)) => self.run_action(a),
                Some(Routed::Bytes(bytes)) => self.type_bytes(bytes),
                Some(Routed::Paste(text)) => self.paste_text(&text),
                None => {}
            }
        }
        self.events = events;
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
    /// history), or back to the live screen for `None`. The view records the
    /// request so the resulting update keeps the selection (the user's own
    /// scroll moves no text).
    pub(super) fn scroll(&mut self, term: TerminalId, delta: Option<i32>) {
        if let Some(v) = self.terms.get_mut(&term) {
            v.user_scroll(delta);
        }
        self.send(match delta {
            Some(delta) => ClientMsg::Scroll { term, delta },
            None => ClientMsg::ScrollToBottom { term },
        });
    }

    /// Carries out a command from a menu, the tab bar or a shortcut.
    pub(super) fn run(&mut self, cmd: Command) {
        match cmd {
            Command::NewTab => self.send(ClientMsg::NewTab {
                cwd_from: self.focused,
            }),
            Command::Split(term, dir) => self.send(ClientMsg::Split { term, dir }),
            Command::CloseTerminal(term) => {
                let msg = ClientMsg::CloseTerminal { term };
                if self.busy.get(&term).copied().unwrap_or(false) {
                    self.confirm(
                        "A program is still running in this pane. Close it?",
                        vec![msg],
                    );
                } else {
                    self.send(msg);
                }
            }
            Command::CloseWindow => {
                self.detached = true;
                self.send(ClientMsg::Detach);
                self.ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            // Always asks: it sits next to Close Window in the File menu and
            // ends detached workspaces too.
            Command::QuitAll => self.dialog = Some(quit_all_dialog()),
            Command::OpenPalette => self.open_palette(),
            Command::ToggleScratch => self.send(ClientMsg::ToggleScratch),
            Command::PromoteScratch => {
                if self.ws.as_ref().is_some_and(|w| w.scratch.is_some()) {
                    self.send(ClientMsg::PromoteScratch);
                }
            }
            Command::MoveTabToNewWindow(i) => {
                if let Some(ws) = &self.ws
                    && ws.tabs.len() > 1
                    && let Some(tab) = ws.tabs.get(i)
                {
                    self.send(ClientMsg::MoveTabToNewWindow { tab: tab.id });
                }
            }
            Command::Copy => self.copy(),
            Command::Paste(term) => {
                self.pending_paste = Some(term);
                self.ctx
                    .send_viewport_cmd(egui::ViewportCommand::RequestPaste);
            }
            Command::SelectAll(term) => self.select_all(term),
            Command::FontBigger => self.set_font_px(self.font_px + 1.0),
            Command::FontSmaller => self.set_font_px(self.font_px - 1.0),
            Command::FontReset => self.set_font_px(self.settings.font.size_px),
            Command::SetTabStyle(style) => self.tab_style = style,
            Command::ReopenClosed(session) => self.send(ClientMsg::ReopenClosed { session }),
            Command::SelectTab(i) => self.send(ClientMsg::SelectTab {
                index: wire_index(i),
            }),
            Command::MoveTab { from, to } => self.send(ClientMsg::MoveTab {
                from: wire_index(from),
                to: wire_index(to),
            }),
            Command::CloseTab(i) => self.close_tabs(
                |j| j == i,
                "A program is still running in this tab. Close it?",
            ),
            Command::CloseOtherTabs(i) => self.close_tabs(
                |j| j != i,
                "A program is still running in another tab. Close the other tabs?",
            ),
            Command::RenameTab(i) => {
                if let Some(tab) = self.ws.as_ref().and_then(|w| w.tabs.get(i)) {
                    self.dialog = Some(Dialog::Rename {
                        tab: tab.id,
                        text: tab.title.clone(),
                    });
                }
            }
        }
    }

    fn set_font_px(&mut self, px: f32) {
        let px = px.clamp(FONT_MIN, FONT_MAX);
        if (px - self.font_px).abs() > f32::EPSILON {
            self.font_px = px;
            self.render_changes.font = true;
        }
    }

    /// Closes the tabs whose index passes `which`, asking first if a terminal
    /// in them is busy (the server reports every terminal of the workspace).
    fn close_tabs(&mut self, which: impl Fn(usize) -> bool, question: &str) {
        let Some(ws) = &self.ws else { return };
        let mut msgs = Vec::new();
        let mut busy = false;
        for (_, tab) in ws.tabs.iter().enumerate().filter(|(i, _)| which(*i)) {
            busy |= tab_terms(tab).any(|t| self.busy.get(&t).copied().unwrap_or(false));
            msgs.push(ClientMsg::CloseTab { tab: tab.id });
        }
        if busy {
            self.confirm(question, msgs);
        } else {
            for m in msgs {
                self.send(m);
            }
        }
    }

    fn confirm(&mut self, text: &str, then: Vec<ClientMsg>) {
        self.dialog = Some(Dialog::Confirm {
            text: text.to_owned(),
            ok: "Close",
            then: Confirmed::Send(then),
        });
    }

    /// Quit and End Everything, once confirmed.
    fn quit_all(&mut self) {
        if matches!(self.conn_state(), Some(crate::ConnState::Ready)) {
            self.quitting = true;
            self.send(ClientMsg::QuitAll);
        } else {
            self.ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    /// Asks the server for the selected text; it is copied when it arrives.
    /// Selection lines are live-relative, as `SelectText` expects: the server
    /// resolves them against its own scroll position.
    fn copy(&mut self) {
        let Some(sel) = &self.selection else { return };
        let Some(v) = self.terms.get(&sel.term) else {
            return;
        };
        let last_col = v.grid.cols.saturating_sub(1);
        let ((l0, c0), (l1, c1)) = sel.range();
        self.pending_copy = true;
        self.send(ClientMsg::SelectText {
            term: sel.term,
            start: (l0, c0.min(last_col)),
            end: (l1, c1.min(last_col)),
            block: false,
        });
    }

    fn select_all(&mut self, term: TerminalId) {
        let Some(v) = self.terms.get(&term) else {
            return;
        };
        let oldest = -i32::try_from(v.history).unwrap_or(i32::MAX);
        let last = i32::from(v.grid.rows.saturating_sub(1));
        self.selection = Some(Selection {
            term,
            anchor: (oldest, 0),
            head: (last, u16::MAX),
            kind: SelKind::Line,
        });
    }

    /// Opens the command palette, listing the built-in actions then each
    /// registered source's entries. Built once per opening.
    fn open_palette(&mut self) {
        if self.dialog.is_some() {
            return;
        }
        let cx = PaletteContext {
            settings: &self.settings,
            bindings: &self.bindings,
        };
        let mut entries = Vec::new();
        ActionSource.entries(&cx, &mut entries);
        for source in &self.palette_sources {
            source.entries(&cx, &mut entries);
        }
        self.dialog = Some(Dialog::Palette(Palette::new(entries)));
    }

    /// Carries out the palette entry the user chose.
    fn run_palette_target(&mut self, target: &PaletteTarget) {
        match *target {
            PaletteTarget::Action(a) => self.run_action(a),
            PaletteTarget::Command(c) => self.run(c),
        }
    }

    /// Shows the open dialog, if any.
    pub(super) fn dialogs(&mut self) {
        if let Some(Dialog::Palette(p)) = &mut self.dialog {
            let chord = self
                .bindings
                .iter()
                .find(|(_, a)| *a == Action::CommandPalette)
                .map(|(c, _)| c);
            match palette::show(&self.ctx, p, chord) {
                PaletteOutcome::Open => {}
                PaletteOutcome::Close => self.dialog = None,
                PaletteOutcome::Run(target) => {
                    // Closed first, so a target that opens a dialog shows it.
                    self.dialog = None;
                    self.run_palette_target(&target);
                }
            }
            return;
        }
        let Some(dialog) = &mut self.dialog else {
            return;
        };
        let mut close = false;
        let mut send = Vec::new();
        let mut quit_all = false;
        let ctx = self.ctx.clone();
        Modal::new(Id::unique("jetty-dialog")).show(&ctx, |ui| match dialog {
            Dialog::Confirm { text, ok, then } => {
                ui.label(text.as_str());
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.button(*ok).clicked() {
                        match then {
                            Confirmed::Send(msgs) => send.append(msgs),
                            Confirmed::QuitAll => quit_all = true,
                        }
                        close = true;
                    }
                    if ui.button("Cancel").clicked() || ui.input(|i| i.key_pressed(Key::Escape)) {
                        close = true;
                    }
                });
            }
            Dialog::Palette(_) => {}
            Dialog::Rename { tab, text } => {
                ui.label("Rename tab (leave empty to use the program's title)");
                let edit = ui.text_edit_singleline(text);
                if !edit.has_focus() && !edit.lost_focus() {
                    edit.request_focus();
                }
                let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                ui.horizontal(|ui| {
                    if ui.button("Rename").clicked() || enter {
                        let title: String = text.trim().chars().take(MAX_TITLE).collect();
                        send.push(ClientMsg::RenameTab {
                            tab: *tab,
                            title: (!title.is_empty()).then_some(title),
                        });
                        close = true;
                    }
                    if ui.button("Cancel").clicked() || ui.input(|i| i.key_pressed(Key::Escape)) {
                        close = true;
                    }
                });
            }
        });
        for m in send {
            self.send(m);
        }
        if close {
            self.dialog = None;
        }
        if quit_all {
            self.quit_all();
        }
    }
}

/// The confirmation Quit and End Everything always shows.
fn quit_all_dialog() -> Dialog {
    Dialog::Confirm {
        text: "This ends every terminal in every workspace, including detached ones.".to_owned(),
        ok: "Quit and End Everything",
        then: Confirmed::QuitAll,
    }
}

/// A tab index as the protocol carries it.
pub(super) fn wire_index(i: usize) -> u32 {
    u32::try_from(i).unwrap_or(u32::MAX)
}

/// The terminal ids of a tab.
pub(super) fn tab_terms(tab: &TabView) -> impl Iterator<Item = TerminalId> + '_ {
    tab.layout.nodes.iter().filter_map(|n| match n {
        LayoutNode::Leaf(t) => Some(*t),
        _ => None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quit_all_always_asks_first() {
        let Dialog::Confirm { text, ok, then } = quit_all_dialog() else {
            panic!("Quit and End Everything must open a confirmation");
        };
        assert_eq!(
            text,
            "This ends every terminal in every workspace, including detached ones."
        );
        assert_eq!(ok, "Quit and End Everything");
        assert!(matches!(then, Confirmed::QuitAll));
    }
}
