//! The overlay's keys: Ctrl+Tab cycles the focus; in the list the arrows,
//! page keys, Home and End select, Enter opens (Shift: in a new window),
//! Delete ends, Ctrl+Enter or the Menu key opens the row menu and Escape
//! closes; in the filter Left and Right pick a chip; in the preview every
//! key is typed into the previewed terminal except the configured chords of
//! the Overview and Paste (R15). No F-keys.

use egui::{Event, Key, Modifiers};
use jetty_config::{Action, Chord};
use jetty_protocol::{ClientMsg, Modes};

use super::actions::RowAction;
use super::model::{Place, Row, select_next};
use super::overlay::{CHIPS, Effect, Focus, OverviewState};
use crate::input::paste_bytes;
use crate::input_router::Routed;
use crate::shortcuts::match_action;

impl OverviewState {
    /// Handles one input event. `bindings` are the configured shortcuts,
    /// `modes` the previewed terminal's modes.
    pub(crate) fn key(
        &mut self,
        ev: &Event,
        bindings: &[(Chord, Action)],
        modes: Modes,
        has_workspace: bool,
    ) {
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
            self.preview_event(ev, bindings, modes);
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
        if match_action(bindings, *key, *modifiers) == Some(Action::OpenOverview) {
            self.effects.push(Effect::RunAction(Action::OpenOverview));
        } else if self.menu.is_some() {
            self.menu_key(*key, has_workspace);
        } else if self.focus == Focus::Filter {
            self.filter_key(*key);
        } else {
            self.list_key(*key, *modifiers, has_workspace);
        }
    }

    /// In the preview every key is the terminal's, but the Overview's and
    /// Paste's configured chords (R15) and Ctrl+Tab.
    fn preview_event(&mut self, ev: &Event, bindings: &[(Chord, Action)], modes: Modes) {
        let exempt: Vec<(Chord, Action)> = bindings
            .iter()
            .filter(|(_, a)| matches!(a, Action::OpenOverview | Action::Paste))
            .cloned()
            .collect();
        let term = self.preview;
        match self.keys.route(ev, &exempt, &[], &modes) {
            Some(Routed::Action(Action::OpenOverview)) => {
                self.effects.push(Effect::RunAction(Action::OpenOverview));
            }
            Some(Routed::Action(Action::Paste)) if term.is_some() => {
                self.paste_pending = true;
                self.effects.push(Effect::RequestPaste);
            }
            Some(Routed::Bytes(bytes)) => {
                if let Some(term) = term {
                    self.effects
                        .push(Effect::Send(ClientMsg::Input { term, bytes }));
                }
            }
            Some(Routed::Paste(text)) => {
                if let Some(term) = term.filter(|_| std::mem::take(&mut self.paste_pending)) {
                    self.effects.push(match paste_bytes(&text, &modes) {
                        Ok(bytes) => Effect::Send(ClientMsg::Paste {
                            term,
                            text: String::from_utf8(bytes).unwrap_or_else(|e| {
                                String::from_utf8_lossy(e.as_bytes()).into_owned()
                            }),
                        }),
                        Err(e) => Effect::Notice(format!("Not pasted: {e}")),
                    });
                }
            }
            _ => {}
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
            Key::Enter => {
                if let Some(a) = self.primary_action() {
                    self.choose(a, has_workspace);
                }
            }
            Key::Delete => self.choose(RowAction::End, has_workspace),
            _ => {}
        }
    }

    /// Left folds the selected workspace section, Right opens it.
    fn fold_selected(&mut self, fold: bool) {
        if let Some(&Row::Workspace { id, collapsed, .. }) =
            self.selected.and_then(|i| self.rows().get(i))
            && collapsed != fold
        {
            self.toggle_workspace(id);
        }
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
        let at = CHIPS.iter().position(|f| *f == self.filter).unwrap_or(0);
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
