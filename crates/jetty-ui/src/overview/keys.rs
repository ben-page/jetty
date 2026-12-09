//! The overlay's keys: Ctrl+Tab cycles the focus; in the list the arrows,
//! page keys, Home and End select, Enter opens (Shift: in a new window),
//! Delete ends, Ctrl+Enter or the Menu key opens the row menu and Escape
//! closes; in the filter Left and Right pick a chip; in the preview every
//! key is typed into the previewed terminal except the configured chords of
//! the Overview and Paste (R15). No F-keys.

use egui::{Event, Key, Modifiers};
use jetty_config::Action;
use jetty_protocol::{ClientMsg, KeyKind};

use super::actions::RowAction;
use super::model::{Place, Row, select_next};
use super::overlay::{CHIPS, Effect, Focus, OverviewState};
use crate::input::{check_paste, is_modifier};
use crate::input_router::Routed;
use crate::shortcuts::match_action;

impl OverviewState {
    /// Handles one input event. Call [`finish_keys`](Self::finish_keys)
    /// after the frame's last event.
    pub(crate) fn key(&mut self, ev: &Event, has_workspace: bool) {
        // The key router's order: a press waiting for its text, then a
        // release owed to the preview, whatever the focus is now.
        let mut routed = Vec::new();
        self.keys.flush_pending(ev, &mut routed);
        self.keys.owed_release(ev, &mut routed);
        self.preview_routed(routed);
        if let Event::Key {
            key: Key::Tab,
            pressed: true,
            modifiers,
            ..
        } = ev
            && modifiers.ctrl
            && !modifiers.alt
        {
            self.focus = if modifiers.shift {
                self.focus.prev()
            } else {
                self.focus.next()
            };
            self.menu = None;
            return;
        }
        if self.focus == Focus::Preview {
            let mut routed = Vec::new();
            self.keys.route(ev, &self.exempt, &[], &mut routed);
            self.preview_routed(routed);
            return;
        }
        if matches!(ev, Event::Paste(_)) {
            // Asked for in the preview, arrived after the keyboard left it.
            self.paste_for = None;
            return;
        }
        let Event::Key {
            key,
            pressed: true,
            modifiers,
            ..
        } = ev
        else {
            return;
        };
        if match_action(&self.exempt, *key, *modifiers) == Some(Action::OpenOverview) {
            self.effects.push(Effect::RunAction(Action::OpenOverview));
        } else if self.menu.is_some() {
            self.menu_key(*key, has_workspace);
        } else if self.focus == Focus::Filter {
            self.filter_key(*key);
        } else {
            self.list_key(*key, *modifiers, has_workspace);
        }
    }

    /// Sends the preview's key press still waiting for its text, at the end
    /// of the frame.
    pub(crate) fn finish_keys(&mut self) {
        let mut routed = Vec::new();
        self.keys.finish_frame(&mut routed);
        self.preview_routed(routed);
    }

    /// In the preview every key is the terminal's, but the Overview's and
    /// Paste's configured chords (R15) and Ctrl+Tab. The server's engine
    /// encodes the keys, text and paste for the terminal's modes.
    fn preview_routed(&mut self, routed: Vec<Routed>) {
        let term = self.preview;
        for item in routed {
            match item {
                Routed::Action(Action::OpenOverview) => {
                    self.effects.push(Effect::RunAction(Action::OpenOverview));
                }
                Routed::Action(Action::Paste) if term.is_some() => {
                    // Pinned now: the text may arrive after the selection moved.
                    self.paste_for = term;
                    self.effects.push(Effect::RequestPaste);
                }
                Routed::Key(event) => {
                    if let Some(term) = term {
                        if event.kind != KeyKind::Release && !is_modifier(&event) {
                            self.typed = Some(term);
                        }
                        self.effects
                            .push(Effect::Send(ClientMsg::Key { term, event }));
                    }
                }
                Routed::Text(text) => {
                    if let Some(term) = term {
                        self.typed = Some(term);
                        self.effects
                            .push(Effect::Send(ClientMsg::Text { term, text }));
                    }
                }
                Routed::Paste(text) => {
                    // Only into the terminal it was asked for, still
                    // previewed; otherwise dropped.
                    if let Some(term) = self.paste_for.take().filter(|t| term == Some(*t)) {
                        self.typed = Some(term);
                        self.effects.push(match check_paste(&text) {
                            Ok(()) => Effect::Send(ClientMsg::Paste { term, text }),
                            Err(e) => Effect::Notice(format!("Not pasted: {e}")),
                        });
                    }
                }
                _ => {}
            }
        }
    }

    fn list_key(&mut self, key: Key, mods: Modifiers, has_workspace: bool) {
        let page = isize::try_from(self.page.max(1)).unwrap_or(isize::MAX);
        match key {
            Key::ArrowUp => self.move_selection(-1),
            Key::ArrowDown => self.move_selection(1),
            Key::PageUp => self.move_selection(-page),
            Key::PageDown => self.move_selection(page),
            Key::Home => {
                if let Some(i) = select_next(self.rows(), None, 1) {
                    self.select(i);
                }
            }
            Key::End => {
                if let Some(i) = select_next(self.rows(), None, -1) {
                    self.select(i);
                }
            }
            Key::ArrowLeft | Key::ArrowRight => self.fold_selected(key == Key::ArrowLeft),
            Key::Escape => self.effects.push(Effect::Close),
            Key::Enter if mods.ctrl => self.open_menu(None),
            Key::Menu => self.open_menu(None),
            Key::Enter if mods.shift => self.choose(RowAction::OpenInNewWindow, has_workspace),
            Key::Enter if self.closed_header_selected() => self.toggle_closed(),
            Key::Enter if self.quiet_header_selected() => self.toggle_quiet(),
            Key::Enter => {
                if let Some(a) = self.primary_action() {
                    self.choose(a, has_workspace);
                }
            }
            Key::Delete => self.choose(RowAction::End, has_workspace),
            _ => {}
        }
    }

    /// Left folds the selected workspace section (or Recently closed),
    /// Right opens it.
    fn fold_selected(&mut self, fold: bool) {
        match self.selected.and_then(|i| self.rows().get(i)) {
            Some(&Row::Workspace { id, collapsed, .. }) if collapsed != fold => {
                self.toggle_workspace(id);
            }
            Some(&Row::ClosedHeader { collapsed, .. }) if collapsed != fold => {
                self.toggle_closed();
            }
            Some(&Row::QuietHeader { collapsed, .. }) if collapsed != fold => {
                self.toggle_quiet();
            }
            _ => {}
        }
    }

    fn closed_header_selected(&self) -> bool {
        matches!(
            self.selected.and_then(|i| self.rows().get(i)),
            Some(Row::ClosedHeader { .. })
        )
    }

    fn quiet_header_selected(&self) -> bool {
        matches!(
            self.selected.and_then(|i| self.rows().get(i)),
            Some(Row::QuietHeader { .. })
        )
    }

    /// What Enter (or a double click) does on the selected row.
    pub(super) fn primary_action(&self) -> Option<RowAction> {
        match self.selected.and_then(|i| self.rows().get(i))? {
            Row::Terminal { .. }
            | Row::Workspace {
                place: Place::Window(_),
                ..
            } => Some(RowAction::Open),
            Row::Workspace {
                place: Place::Detached,
                ..
            } => Some(RowAction::OpenWorkspace),
            Row::Closed { .. } => Some(RowAction::Restore),
            _ => None,
        }
    }

    fn filter_key(&mut self, key: Key) {
        let at = CHIPS
            .iter()
            .position(|f| *f == self.list.filter)
            .unwrap_or(0);
        let n = CHIPS.len();
        let to = match key {
            Key::ArrowLeft => (at + n - 1) % n,
            Key::ArrowRight => (at + 1) % n,
            Key::Home => 0,
            Key::End => n - 1,
            Key::Escape => return self.effects.push(Effect::Close),
            Key::ArrowDown | Key::Enter => {
                self.focus = Focus::List;
                return;
            }
            _ => return,
        };
        self.set_filter(CHIPS[to]);
    }

    fn menu_key(&mut self, key: Key, has_workspace: bool) {
        let Some(m) = &mut self.menu else { return };
        match key {
            Key::ArrowUp => m.highlight = m.highlight.saturating_sub(1),
            Key::ArrowDown => m.highlight = (m.highlight + 1).min(m.actions.len() - 1),
            Key::Enter => {
                let i = m.highlight;
                self.run_menu_entry(i, has_workspace);
            }
            Key::Escape | Key::Menu => self.menu = None,
            _ => {}
        }
    }
}
