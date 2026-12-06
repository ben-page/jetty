//! Client commands and terminal events, applied by the router.

use jetty_core::{TerminalId, WindowId, WorkspaceId};
use jetty_protocol::{ClientMsg, ServerMsg};
use jetty_pty::TerminalIo;
use jetty_term::TermEvent;

use super::{RESET_TITLE, Router, now_unix};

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
                let cwd = cwd_from
                    .and_then(|t| self.model.terminal(t.into()))
                    .and_then(|i| i.cwd.clone());
                self.model.new_tab(ws, cwd)
            }
            ClientMsg::Split { term, dir } => self.model.split(ws, term.into(), dir.into()),
            ClientMsg::CloseTerminal { term } => {
                let t = term.into();
                if self.owned(w, t).is_some() {
                    self.model.close_terminal(t, now)
                } else {
                    Vec::new()
                }
            }
            ClientMsg::CloseTab { tab } => self.model.close_tab(ws, tab.into(), now),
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
                self.model.quit_all(now)
            }
            ClientMsg::Detach => {
                self.detach(w);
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
        let mut retitled = false;
        for ev in events {
            match ev {
                TermEvent::Title(title) => {
                    self.model.set_title(t, title);
                    retitled = true;
                }
                TermEvent::ResetTitle => {
                    self.model.set_title(t, RESET_TITLE.to_owned());
                    retitled = true;
                }
                TermEvent::Cwd(cwd) => self.model.set_cwd(t, cwd),
                // Bell has no protocol message yet; PtyWrite never reaches the
                // sink (jetty-pty routes replies to the PTY itself).
                _ => {}
            }
        }
        // A tab shows its focused terminal's title, so only that terminal's
        // title changes the view (a background pane retitling itself in a
        // loop must not flood the client with views).
        if retitled
            && let Some(ws) = self
                .clients
                .values()
                .find(|c| c.terms.contains(&t))
                .map(|c| c.workspace)
            && self.is_focused(ws, t)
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
fn index_of(i: u32) -> usize {
    usize::try_from(i).unwrap_or(usize::MAX)
}
