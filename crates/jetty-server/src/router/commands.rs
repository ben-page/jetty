//! Client commands and terminal events, applied by the router.

use jetty_core::{DEFAULT_TITLE, TerminalId, WindowId, WorkspaceId};
use jetty_protocol::{ClientMsg, ServerMsg};
use jetty_pty::TerminalIo;
use jetty_term::TermEvent;

use super::{Router, now_unix};

impl Router {
    /// The terminal `t` if client `w`'s workspace contains it.
    fn owned(&self, w: WindowId, t: TerminalId) -> Option<&dyn TerminalIo> {
        let c = self.clients.get(&w)?;
        if !c.terms.contains(&t) {
            return None;
        }
        self.terms.get(&t).map(AsRef::as_ref)
    }

    pub(super) fn command(&mut self, w: WindowId, msg: ClientMsg) {
        let Some(ws) = self.clients.get(&w).map(|c| c.workspace) else {
            return;
        };
        let now = now_unix();
        let fx = match msg {
            ClientMsg::NewTab { cwd_from } => {
                let cwd = cwd_from.and_then(|t| self.known_cwd(t.into()));
                self.model.new_tab(ws, cwd)
            }
            ClientMsg::Split { term, dir } => {
                let t = term.into();
                // Only asked of the OS when the model knows no folder.
                let fallback = self
                    .model
                    .terminal(t)
                    .is_some_and(|i| i.cwd.is_none())
                    .then(|| self.io_cwd(t))
                    .flatten();
                self.model.split(ws, t, dir.into(), fallback)
            }
            ClientMsg::ToggleScratch => {
                // Only asked of the OS when the model knows no folder.
                let fallback = self
                    .model
                    .workspace(ws)
                    .and_then(|wk| wk.tabs.get(wk.active_tab))
                    .map(|tab| tab.focused)
                    .filter(|t| self.model.terminal(*t).is_some_and(|i| i.cwd.is_none()))
                    .and_then(|t| self.io_cwd(t));
                self.model.toggle_scratch(ws, fallback)
            }
            ClientMsg::PromoteScratch => self.model.promote_scratch(ws),
            ClientMsg::CloseTerminal { term } => {
                let t = term.into();
                if self.owned(w, t).is_some() {
                    self.record_cwds(&[t]);
                    self.record_scratch_cwd_if_emptied(ws, |tab| tab.layout.terminals() == [t]);
                    self.model.close_terminal(t, now)
                } else {
                    Vec::new()
                }
            }
            ClientMsg::CloseTab { tab } => {
                let tab = tab.into();
                let ts = self
                    .model
                    .workspace(ws)
                    .and_then(|wk| wk.tabs.iter().find(|t| t.id == tab))
                    .map_or_default(|t| t.layout.terminals());
                self.record_cwds(&ts);
                self.record_scratch_cwd_if_emptied(ws, |t| t.id == tab);
                self.model.close_tab(ws, tab, now)
            }
            ClientMsg::Focus { term } => self.model.focus(ws, term.into()),
            ClientMsg::SelectTab { index } => self.model.select_tab(ws, index_of(index)),
            ClientMsg::MoveTab { from, to } => {
                self.model.move_tab(ws, index_of(from), index_of(to))
            }
            ClientMsg::RenameTab { tab, title } => self.model.rename_tab(ws, tab.into(), title),
            // Only within the client's own workspace (`ws`): the model looks
            // the tab up there.
            ClientMsg::SetRatio { tab, a, b, ratio } => {
                self.model
                    .set_ratio(ws, tab.into(), a.into(), b.into(), ratio)
            }
            ClientMsg::ReopenClosed { session } => self.model.reopen_closed(ws, session.into()),
            ClientMsg::QuitAll => {
                tracing::info!(window = w.get(), "quit all requested");
                let ts: Vec<TerminalId> = self.terms.keys().copied().collect();
                self.record_cwds(&ts);
                self.model.quit_all(now)
            }
            ClientMsg::Detach => {
                self.detach(w);
                return;
            }
            ClientMsg::MoveTabToNewWindow { tab } => {
                self.move_tab_to_new_window(w, tab.into());
                return;
            }
            ClientMsg::DropTabOutside { tab } => {
                self.drop_tab_outside(w, tab.into());
                return;
            }
            ClientMsg::ClaimDroppedTab { tab, index } => {
                self.claim_dropped_tab(w, tab.into(), index);
                return;
            }
            other => {
                self.terminal_command(w, other);
                return;
            }
        };
        self.apply(fx);
    }

    /// Commands aimed at one terminal's PTY or emulator state.
    fn terminal_command(&mut self, w: WindowId, msg: ClientMsg) {
        match msg {
            ClientMsg::Input { term, bytes } => {
                if let Some(h) = self.owned(w, term.into()) {
                    h.write(bytes);
                }
            }
            // The client applies bracketed-paste framing; the bytes go as given.
            ClientMsg::Paste { term, text } => {
                if let Some(h) = self.owned(w, term.into()) {
                    h.write(text.into_bytes());
                }
            }
            ClientMsg::Resize { term, cols, rows } => {
                let t = term.into();
                if let Some(h) = self.owned(w, t) {
                    if let Err(e) = h.resize(cols, rows) {
                        tracing::warn!(terminal = t.get(), error = %e, "resize failed");
                    }
                    self.damage.mark(t);
                }
            }
            ClientMsg::Scroll { term, delta } => {
                let t = term.into();
                if let Some(h) = self.owned(w, t) {
                    h.state().lock().scroll(delta);
                    self.damage.mark(t);
                }
            }
            ClientMsg::ScrollToBottom { term } => {
                let t = term.into();
                if let Some(h) = self.owned(w, t) {
                    h.state().lock().scroll_to_bottom();
                    self.damage.mark(t);
                }
            }
            ClientMsg::Mouse { term, event } => {
                if let Some(h) = self.owned(w, term.into()) {
                    let report = h.state().lock().mouse_report(&event);
                    if let Some(bytes) = report {
                        h.write(bytes);
                    }
                }
            }
            ClientMsg::SelectText {
                term,
                start,
                end,
                block,
            } => {
                let text = self
                    .owned(w, term.into())
                    .map(|h| h.state().lock().text_between(start, end, block));
                if let Some(text) = text {
                    self.send(w, ServerMsg::SelectedText { text });
                }
            }
            // Hello, Pace and FrameDone are handled by the client's threads;
            // variants from a newer protocol are ignored.
            _ => {}
        }
    }

    pub(super) fn term_events(&mut self, t: TerminalId, events: Vec<TermEvent>) {
        let _span = tracing::debug_span!("terminal", id = t.get()).entered();
        // Whether the terminal's tab title may have changed.
        let mut retitled = false;
        for ev in events {
            match ev {
                TermEvent::Title(title) => {
                    self.model.set_title(t, title);
                    retitled = true;
                }
                TermEvent::ResetTitle => {
                    self.model.set_title(t, DEFAULT_TITLE.to_owned());
                    retitled = true;
                }
                // The folder names the tab when the program sets no title.
                TermEvent::Cwd(cwd) => {
                    self.model.set_cwd(t, cwd);
                    retitled = true;
                }
                // Bell has no protocol message yet; PtyWrite never reaches the
                // sink (jetty-pty routes replies to the PTY itself).
                _ => {}
            }
        }
        // A tab shows its focused terminal's title, so only that terminal
        // can change the view, and only a changed title is sent (a pane
        // retitling itself in a loop must not flood the client with views).
        if retitled
            && let Some((w, ws)) = self
                .clients
                .iter()
                .find(|(_, c)| c.terms.contains(&t))
                .map(|(w, c)| (*w, c.workspace))
            && self.is_focused(ws, t)
            && self.titles_changed(w)
        {
            self.refresh(ws);
        }
    }

    /// Whether `t` is the focused terminal of one of `ws`'s tabs.
    fn is_focused(&self, ws: WorkspaceId, t: TerminalId) -> bool {
        self.model
            .workspace(ws)
            .is_some_and(|wk| wk.tabs.iter().any(|tab| tab.focused == t))
    }
}

/// A wire index as a `usize`; out-of-range values stay out of range.
pub(super) fn index_of(i: u32) -> usize {
    usize::try_from(i).unwrap_or(usize::MAX)
}
