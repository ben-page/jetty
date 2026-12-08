//! Client commands and terminal events, applied by the router.

use std::panic::{self, AssertUnwindSafe};

use jetty_core::{DEFAULT_TITLE, StatusInput, TerminalId, WindowId, WorkspaceId};
use jetty_protocol::{ClientMsg, ServerMsg};
use jetty_pty::TerminalIo;
use jetty_term::TermEvent;

use super::launch::launch_of;
use super::{Router, now_unix};

impl Router {
    /// The terminal `t` if client `w`'s workspace contains it.
    pub(super) fn owned(&self, w: WindowId, t: TerminalId) -> Option<&dyn TerminalIo> {
        let c = self.clients.get(&w)?;
        if !c.terms.contains(&t) {
            return None;
        }
        self.terms.get(&t).map(AsRef::as_ref)
    }

    /// Runs `f` on terminal `t` if client `w`'s workspace contains it, with
    /// a panic in `f` contained: the terminal is killed (its reader then
    /// reports it exited as usual) and every client gets a notice, so one
    /// terminal's bug does not end the router thread and every session.
    /// `None` when `t` is not `w`'s or `f` panicked. Takes `&mut self`
    /// because the notice goes through `broadcast`.
    fn guarded<R>(
        &mut self,
        window: WindowId,
        term: TerminalId,
        what: &'static str,
        call: impl FnOnce(&dyn TerminalIo) -> R,
    ) -> Option<R> {
        let handle = self.owned(window, term)?;
        // The emulator lock is a `parking_lot` mutex: it unlocks on unwind
        // and does not poison, so the state stays usable for the kill.
        if let Ok(r) = panic::catch_unwind(AssertUnwindSafe(|| call(handle))) {
            return Some(r);
        }
        tracing::error!(
            terminal = term.get(),
            what,
            "terminal call panicked; stopping it"
        );
        handle.kill();
        self.broadcast(&ServerMsg::Notice {
            text: "A terminal stopped after an internal error.".to_owned(),
        });
        None
    }

    #[expect(
        clippy::too_many_lines,
        reason = "the client command dispatcher: one short arm per command, the behaviour lives in the modules it calls"
    )]
    pub(super) fn command(&mut self, w: WindowId, msg: ClientMsg) {
        if self.observers.contains_key(&w) {
            self.observer_command(w, &msg);
            return;
        }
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
                // Only asked of the OS when the shell reported no folder.
                let live = self
                    .model
                    .terminal(t)
                    .is_some_and(|i| !i.cwd.is_reported())
                    .then(|| self.io_cwd(t))
                    .flatten();
                self.model.split(ws, t, dir.into(), live)
            }
            ClientMsg::ToggleScratch => {
                // Only asked of the OS when the shell reported no folder.
                let live = self
                    .model
                    .workspace(ws)
                    .and_then(|wk| wk.tabs.get(wk.active_tab))
                    .map(|tab| tab.focused)
                    .filter(|t| {
                        self.model
                            .terminal(*t)
                            .is_some_and(|i| !i.cwd.is_reported())
                    })
                    .and_then(|t| self.io_cwd(t));
                self.model.toggle_scratch(ws, live)
            }
            ClientMsg::PromoteScratch => self.model.promote_scratch(ws),
            ClientMsg::CloseTerminal { term } => {
                let t = term.into();
                if self.owned(w, t).is_some() {
                    self.observe_cwds(&[t]);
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
                self.observe_cwds(&ts);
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
            ClientMsg::Launch { spec, place } => self.launch(w, ws, &spec, &place),
            // The spec's folder is ignored: the record's folder is used.
            ClientMsg::ReopenClosed {
                session,
                rerun,
                launch,
            } => self.reopen_in(w, ws, session.into(), rerun, launch.as_ref().map(launch_of)),
            ClientMsg::QuitAll => {
                tracing::info!(window = w.get(), "quit all requested");
                self.end_everything(now)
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
            ClientMsg::SetPrefs(p) => {
                self.set_prefs(w, p);
                return;
            }
            ClientMsg::SwitchWorkspace { to, launch } => {
                self.switch_workspace(w, &to, launch.as_ref());
                return;
            }
            ClientMsg::RenameWorkspace { workspace, name } => {
                self.rename_workspace(workspace.into(), name);
                return;
            }
            ClientMsg::MoveTabToWorkspace { tab, to } => {
                self.move_tab(w, tab.into(), &to);
                return;
            }
            ClientMsg::MoveTerminalToWorkspace { term, to } => {
                self.move_terminal(w, term.into(), &to);
                return;
            }
            ClientMsg::SubscribeOverview { on } => {
                self.subscribe_overview(w, on);
                return;
            }
            ClientMsg::WindowFocused { focused } => {
                self.window_focused(w, focused);
                return;
            }
            other => {
                self.terminal_command(w, other);
                return;
            }
        };
        self.apply(fx);
    }

    /// Commands aimed at one terminal's PTY, emulator state or activity log,
    /// and the answer to a consent request.
    fn terminal_command(&mut self, w: WindowId, msg: ClientMsg) {
        match msg {
            ClientMsg::ActivityOutput { term, entry } => {
                self.activity_output(w, term.into(), entry);
            }
            ClientMsg::Consent { adapter, choice } => self.consent(&adapter, choice),
            ClientMsg::Input { term, bytes } => {
                let t = term.into();
                let Some(h) = self.owned(w, t) else {
                    return;
                };
                h.write(bytes);
                self.status_input(t, StatusInput::UserInput);
            }
            // The client applies bracketed-paste framing; the bytes go as given.
            ClientMsg::Paste { term, text } => {
                let t = term.into();
                let Some(h) = self.owned(w, t) else {
                    return;
                };
                h.write(text.into_bytes());
                self.status_input(t, StatusInput::UserInput);
            }
            // Only for a terminal the client's workspace holds.
            ClientMsg::MarkSeen { term } => {
                let t = term.into();
                if self.owned(w, t).is_some() {
                    self.status_input(t, StatusInput::Seen);
                }
            }
            ClientMsg::Resize { term, cols, rows } => {
                let t = term.into();
                let done = self.guarded(w, t, "resize", |h| {
                    if let Err(e) = h.resize(cols, rows) {
                        tracing::warn!(terminal = t.get(), error = %e, "resize failed");
                    }
                });
                if done.is_some() {
                    self.damage.mark(t);
                }
            }
            ClientMsg::Scroll { term, delta } => {
                let t = term.into();
                let done = self.guarded(w, t, "scroll", |h| h.state().lock().scroll(delta));
                if done.is_some() {
                    self.damage.mark(t);
                }
            }
            ClientMsg::ScrollToBottom { term } => {
                let t = term.into();
                let done = self.guarded(w, t, "scroll to bottom", |h| {
                    h.state().lock().scroll_to_bottom();
                });
                if done.is_some() {
                    self.damage.mark(t);
                }
            }
            ClientMsg::Mouse { term, event } => {
                self.guarded(w, term.into(), "mouse", |h| {
                    let report = h.state().lock().mouse_report(&event);
                    if let Some(bytes) = report {
                        h.write(bytes);
                    }
                });
            }
            // Always answers once, even for a terminal that is not the
            // client's or whose call panicked: the client queues its copies.
            ClientMsg::SelectText {
                term,
                start,
                end,
                block,
            } => {
                let text = self
                    .guarded(w, term.into(), "select text", |h| {
                        h.state().lock().text_between(start, end, block)
                    })
                    .unwrap_or_default();
                self.send_selection(w, text);
            }
            ClientMsg::SelectTextAbs {
                term,
                epoch,
                start,
                end,
                block,
            } => {
                let text = self
                    .guarded(w, term.into(), "select text", |h| {
                        h.state().lock().text_between_abs(epoch, start, end, block)
                    })
                    .flatten()
                    .unwrap_or_default();
                self.send_selection(w, text);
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
        // Whether its status or status message changed.
        let mut restatused = false;
        // Whether a program status report arrived (its app or title may
        // have changed).
        let mut reported = false;
        let now = self.since_start();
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
                    if self.model.set_cwd(t, cwd) {
                        self.locate_terminal(t);
                    }
                    retitled = true;
                }
                TermEvent::Shell(mark) => self.shell_mark(t, mark),
                TermEvent::ProgramStatus(r) => {
                    restatused |= self.status.apply(t, StatusInput::Report(r), now);
                    reported = true;
                }
                TermEvent::Bell => restatused |= self.status.apply(t, StatusInput::Bell, now),
                TermEvent::Notification(n) => {
                    restatused |= self.program_notification(t, &n, now);
                }
                // PtyWrite never reaches the sink (jetty-pty routes replies
                // to the PTY itself).
                _ => {}
            }
        }
        if restatused {
            self.status_changed(&[t]);
        }
        if reported {
            self.sync_status_app(t);
            // A status record's title names the tab.
            retitled = true;
        }
        // The Overview shows every terminal's title and folder, attached or not.
        self.overview_dirty |= retitled;
        // A tab shows its focused terminal's title, so only that terminal
        // can change the view, and only a changed title is sent (a pane
        // retitling itself in a loop must not flood the client with views).
        if retitled
            && let Some(w) = self.holder_of(t)
            && let Some(ws) = self.clients.get(&w).map(|c| c.workspace)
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
