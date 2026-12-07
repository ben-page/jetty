//! Keyboard routing, shortcut actions, menu commands and the modal dialogs.

use std::time::Instant;

use egui::{Id, Key, Modal};
use jetty_config::{Action, FontSettings, SettingChange, TabStyle};
use jetty_core::FocusDir;
use jetty_protocol::{
    ClientMsg, LayoutNode, MAX_TITLE, SplitDir, TabId, TabView, TerminalId, WorkspaceView,
};

use super::{ClientApp, Confirmed, CopyTarget, Dialog};
use crate::input::{PasteError, paste_bytes};
use crate::input_router::{ResizeKey, Routed, resize_key};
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
        self.end_stale_resize_mode();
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
            let routed = self.keys.route(ev, &self.bindings, &modes);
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
    fn nudge_pane(&mut self, dir: FocusDir, cells: u16) {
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

    /// Carries out a command from a menu, the tab bar or a shortcut.
    pub(super) fn run(&mut self, cmd: Command) {
        match cmd {
            Command::NewTab => self.send(ClientMsg::NewTab {
                cwd_from: self.focused,
            }),
            // Like New Tab: the new window's tab starts in the focused
            // pane's folder. Commands run in `ui`, after this frame's
            // `logic`: the next frame asks for the activation token.
            Command::NewWindow => {
                self.windows.new_window(self.focused, Instant::now());
                self.ctx.request_repaint();
            }
            Command::Split(term, dir) => self.send(ClientMsg::Split { term, dir }),
            Command::CloseTerminal(term) => {
                let ended = self.ws.as_ref().map_or_else(
                    || Ended {
                        terms: vec![term],
                        scratch: None,
                    },
                    |ws| pane_close_ends(ws, term),
                );
                let msg = ClientMsg::CloseTerminal { term };
                match close_question(
                    &ended,
                    |t| self.is_busy(t),
                    "A program is still running in this pane. Close it?",
                ) {
                    Some(q) => self.confirm(q, vec![msg]),
                    None => self.send(msg),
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
                match self.ws.as_ref().map(|ws| move_tab_outcome(ws, i)) {
                    Some(MoveTabOutcome::Move(tab)) => {
                        self.send(ClientMsg::MoveTabToNewWindow { tab });
                    }
                    Some(MoveTabOutcome::OnlyTab) => self.show_notice(ONLY_ONE_TAB),
                    Some(MoveTabOutcome::Nothing) | None => {}
                }
            }
            Command::ResizeMode => {
                self.resize_mode = if self.resize_mode.is_none()
                    && self.focused.is_some()
                    && !self.scratch_has_keys()
                {
                    self.active_tab_id()
                } else {
                    None
                };
            }
            Command::Resize(dir) => self.nudge_pane(dir, 1),
            Command::Copy => self.copy(),
            Command::Paste(term) => {
                self.pending_paste = Some(term);
                self.ctx
                    .send_viewport_cmd(egui::ViewportCommand::RequestPaste);
            }
            Command::SelectAll(term) => self.select_all(term),
            Command::FontBigger => self.set_font_px(self.font_px + 1.0),
            Command::FontSmaller => self.set_font_px(self.font_px - 1.0),
            Command::FontReset => self.set_font_px(FontSettings::default().size_px),
            Command::SetTabStyle(style) => self.set_tab_style(style),
            Command::ReopenClosed(session) => self.send(ClientMsg::ReopenClosed {
                session,
                rerun: false,
            }),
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
            self.save_setting(SettingChange::FontSize(px));
        }
    }

    fn set_tab_style(&mut self, style: TabStyle) {
        if style != self.tab_style {
            self.tab_style = style;
            self.save_setting(SettingChange::TabStyle(style));
        }
    }

    /// Queues a View-menu choice for the config file.
    fn save_setting(&self, change: SettingChange) {
        if let Some(w) = &self.settings_writer {
            w.save(change);
        }
    }

    /// Closes the tabs whose index passes `which`, asking first if a terminal
    /// the close ends is busy (the server reports every terminal of the
    /// workspace, the scratch terminal included).
    fn close_tabs(&mut self, which: impl Fn(usize) -> bool, question: &str) {
        let Some(ws) = &self.ws else { return };
        let ended = tabs_close_ends(ws, &which);
        let msgs: Vec<_> = ws
            .tabs
            .iter()
            .enumerate()
            .filter(|(i, _)| which(*i))
            .map(|(_, tab)| ClientMsg::CloseTab { tab: tab.id })
            .collect();
        match close_question(&ended, |t| self.is_busy(t), question) {
            Some(q) => self.confirm(q, msgs),
            None => {
                for m in msgs {
                    self.send(m);
                }
            }
        }
    }

    /// Whether the server last reported a program running in `term`.
    fn is_busy(&self, term: TerminalId) -> bool {
        self.busy.get(&term).copied().unwrap_or(false)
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
    /// Selection lines are absolute, as `SelectTextAbs` expects, so output
    /// arriving meanwhile cannot shift them.
    fn copy(&mut self) {
        let Some(sel) = self.selection.clone() else {
            return;
        };
        self.request_text(&sel, CopyTarget::Clipboard);
    }

    /// Queues `target` for the answer and asks the server for the text of
    /// `sel`. Every `SelectTextAbs` goes through here: answers arrive once
    /// each, in order, and `SelectedText` pops the queue.
    pub(super) fn request_text(&mut self, sel: &Selection, target: CopyTarget) {
        let Some(v) = self.terms.get(&sel.term) else {
            return;
        };
        let last_col = v.grid.cols.saturating_sub(1);
        let ((l0, c0), (l1, c1)) = sel.range();
        self.copy_targets.push_back(target);
        self.send(ClientMsg::SelectTextAbs {
            term: sel.term,
            epoch: sel.epoch,
            start: (l0, c0.min(last_col)),
            end: (l1, c1.min(last_col)),
            block: false,
        });
    }

    fn select_all(&mut self, term: TerminalId) {
        let Some(v) = self.terms.get(&term) else {
            return;
        };
        let oldest = v.scrolled.saturating_sub(u64::from(v.history));
        let last = v.scrolled + u64::from(v.grid.rows.saturating_sub(1));
        self.selection = Some(Selection {
            term,
            epoch: v.epoch,
            anchor: (oldest, 0),
            head: (last, u16::MAX),
            kind: SelKind::Line,
        });
        if let Some(sel) = self.selection.clone() {
            self.request_text(&sel, CopyTarget::Primary);
        }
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
        let mut restart_server = false;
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
                            Confirmed::RestartServer => restart_server = true,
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
        if restart_server {
            self.restart_server();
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

/// What a close ends on the server: the closed tabs' (or the pane's)
/// terminals, and the scratch terminal when the close leaves the workspace
/// with no tab (the server then ends the window and its scratch terminal).
#[derive(Debug, PartialEq)]
pub(super) struct Ended {
    /// The closed tabs' terminals, or the closed pane.
    pub terms: Vec<TerminalId>,
    /// The scratch terminal, if the close ends it too.
    pub scratch: Option<TerminalId>,
}

/// What closing the tabs whose index passes `which` ends.
pub(super) fn tabs_close_ends(ws: &WorkspaceView, which: &dyn Fn(usize) -> bool) -> Ended {
    let mut terms = Vec::new();
    let mut closed = 0;
    for (_, tab) in ws.tabs.iter().enumerate().filter(|(i, _)| which(*i)) {
        terms.extend(tab_terms(tab));
        closed += 1;
    }
    Ended {
        terms,
        scratch: scratch_if(ws, closed > 0 && closed == ws.tabs.len()),
    }
}

/// What closing the pane (or scratch terminal) `term` ends.
pub(super) fn pane_close_ends(ws: &WorkspaceView, term: TerminalId) -> Ended {
    let last_pane = match ws.tabs.as_slice() {
        [only] => tab_terms(only).eq([term]),
        _ => false,
    };
    Ended {
        terms: vec![term],
        scratch: scratch_if(ws, last_pane),
    }
}

/// The workspace's scratch terminal when `empties` (the close leaves no tab).
fn scratch_if(ws: &WorkspaceView, empties: bool) -> Option<TerminalId> {
    ws.scratch.as_ref().filter(|_| empties).map(|s| s.term)
}

/// Asked when a close would end a busy scratch terminal.
const SCRATCH_BUSY: &str =
    "A program is still running in the Scratch Terminal. Close the window's last tab and end it?";
/// Asked when both the closed terminals and the scratch terminal are busy.
const BOTH_BUSY: &str = "Programs are still running in this tab and in the Scratch Terminal. \
     Close the window's last tab and end them?";

/// The question a close asks before it runs, or `None` to close at once.
/// `own` asks about a busy terminal among `ended.terms`.
pub(super) fn close_question<'q>(
    ended: &Ended,
    busy: impl Fn(TerminalId) -> bool,
    own: &'q str,
) -> Option<&'q str> {
    let own_busy = ended.terms.iter().any(|&t| busy(t));
    match (own_busy, ended.scratch.is_some_and(&busy)) {
        (_, false) => own_busy.then_some(own),
        (false, true) => Some(SCRATCH_BUSY),
        (true, true) => Some(BOTH_BUSY),
    }
}

/// Shown when Move Tab to New Window is asked of a window's only tab (the
/// menus disable it; the shortcut and the palette reach it).
pub(super) const ONLY_ONE_TAB: &str = "This window has only one tab.";

/// What Move Tab to New Window does with the tab at an index.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum MoveTabOutcome {
    /// Ask the server to move this tab.
    Move(TabId),
    /// The window has only this tab: say so.
    OnlyTab,
    /// No tab at that index.
    Nothing,
}

/// What Move Tab to New Window does with tab `i` of `ws`.
pub(super) fn move_tab_outcome(ws: &WorkspaceView, i: usize) -> MoveTabOutcome {
    match ws.tabs.get(i) {
        None => MoveTabOutcome::Nothing,
        Some(_) if ws.tabs.len() < 2 => MoveTabOutcome::OnlyTab,
        Some(tab) => MoveTabOutcome::Move(tab.id),
    }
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
    use jetty_protocol::ScratchView;

    fn t(n: u64) -> TerminalId {
        TerminalId::from(n)
    }

    /// A workspace whose tabs hold these terminals (two terminals split),
    /// with scratch terminal 99.
    fn ws(tabs: &[&[u64]]) -> WorkspaceView {
        let mut ws = WorkspaceView::default();
        for terms in tabs {
            let mut tab = TabView::default();
            if let [a, b] = terms {
                tab.layout.nodes.push(LayoutNode::Split {
                    dir: SplitDir::Right,
                    ratio: 0.5,
                });
                tab.layout.nodes.push(LayoutNode::Leaf(t(*a)));
                tab.layout.nodes.push(LayoutNode::Leaf(t(*b)));
            } else {
                tab.layout.nodes.push(LayoutNode::Leaf(t(terms[0])));
            }
            ws.tabs.push(tab);
        }
        let mut scratch = ScratchView::default();
        scratch.term = t(99);
        ws.scratch = Some(scratch);
        ws
    }

    #[test]
    fn closing_the_last_tab_ends_the_scratch_terminal() {
        let w = ws(&[&[1, 2]]);
        assert_eq!(
            tabs_close_ends(&w, &|i| i == 0),
            Ended {
                terms: vec![t(1), t(2)],
                scratch: Some(t(99)),
            }
        );
        let w = ws(&[&[1], &[2]]);
        assert_eq!(tabs_close_ends(&w, &|i| i == 0).scratch, None);
        assert_eq!(tabs_close_ends(&w, &|i| i != 1).scratch, None);
    }

    #[test]
    fn closing_the_last_pane_ends_the_scratch_terminal() {
        assert_eq!(
            pane_close_ends(&ws(&[&[1]]), t(1)),
            Ended {
                terms: vec![t(1)],
                scratch: Some(t(99)),
            }
        );
        assert_eq!(pane_close_ends(&ws(&[&[1, 2]]), t(1)).scratch, None);
        assert_eq!(pane_close_ends(&ws(&[&[1], &[2]]), t(1)).scratch, None);
        // Closing the scratch terminal itself ends only it.
        assert_eq!(
            pane_close_ends(&ws(&[&[1]]), t(99)),
            Ended {
                terms: vec![t(99)],
                scratch: None,
            }
        );
    }

    #[test]
    fn a_busy_scratch_terminal_the_close_ends_is_asked_about() {
        let own = "A program is still running in this tab. Close it?";
        let ended = tabs_close_ends(&ws(&[&[1]]), &|_| true);
        assert_eq!(close_question(&ended, |_| false, own), None);
        assert_eq!(close_question(&ended, |x| x == t(1), own), Some(own));
        assert_eq!(
            close_question(&ended, |x| x == t(99), own),
            Some(SCRATCH_BUSY)
        );
        assert_eq!(close_question(&ended, |_| true, own), Some(BOTH_BUSY));
        // A busy scratch terminal the close leaves running asks nothing.
        let ended = tabs_close_ends(&ws(&[&[1], &[2]]), &|i| i == 0);
        assert_eq!(close_question(&ended, |x| x == t(99), own), None);
    }

    #[test]
    fn moving_the_only_tab_to_a_new_window_shows_a_notice() {
        assert_eq!(move_tab_outcome(&ws(&[&[1]]), 0), MoveTabOutcome::OnlyTab);
        assert_eq!(ONLY_ONE_TAB, "This window has only one tab.");
        let mut two = ws(&[&[1], &[2]]);
        two.tabs[1].id = TabId::from(8);
        assert_eq!(
            move_tab_outcome(&two, 1),
            MoveTabOutcome::Move(TabId::from(8))
        );
        assert_eq!(move_tab_outcome(&two, 5), MoveTabOutcome::Nothing);
    }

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
