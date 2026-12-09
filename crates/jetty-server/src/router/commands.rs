//! Client commands and terminal events, applied by the router.

use std::panic::{self, AssertUnwindSafe};

use jetty_core::{DEFAULT_TITLE, StatusInput, TerminalId, WindowId, WorkspaceId};
use jetty_protocol::{ClientMsg, ServerMsg};
use jetty_pty::TerminalIo;
use jetty_term::{TermEvent, TermState};

use super::launch::launch_of;
use super::overview_actions::is_row_action;
use super::{Router, now_unix};

/// Which terminals a command from a connection may reach.
#[derive(Clone, Copy)]
pub(super) enum Reach {
    /// Those of its window's workspace: resizing, scrolling, clicking and
    /// selecting.
    Workspace,
    /// Those it shows: its workspace's and its preview. Typing (keys, text
    /// and raw input), pasting, focus reports and marking seen.
    Shown,
}

impl Router {
    /// The terminal `t` if client `w`'s workspace contains it.
    pub(super) fn owned(&self, w: WindowId, t: TerminalId) -> Option<&dyn TerminalIo> {
        let c = self.clients.get(&w)?;
        if !c.terms.contains(&t) {
            return None;
        }
        self.terms.get(&t).map(AsRef::as_ref)
    }

    /// The terminal `t` if connection `w` shows it: its window's workspace
    /// holds it, or its Overview previews it (a window or an empty window).
    fn shown_to(&self, w: WindowId, t: TerminalId) -> Option<&dyn TerminalIo> {
        let shows = match (self.clients.get(&w), self.observers.get(&w)) {
            (Some(c), _) => c.terms.contains(&t) || c.preview == Some(t),
            (None, Some(o)) => o.preview == Some(t),
            (None, None) => false,
        };
        if !shows {
            return None;
        }
        self.terms.get(&t).map(AsRef::as_ref)
    }

    /// [`guarded_in`](Self::guarded_in) for client `w`'s workspace.
    pub(super) fn guarded<R>(
        &mut self,
        window: WindowId,
        term: TerminalId,
        what: &'static str,
        call: impl FnOnce(&dyn TerminalIo) -> R,
    ) -> Option<R> {
        self.guarded_in(Reach::Workspace, window, term, what, call)
    }

    /// Runs `f` on terminal `t` if connection `w` can `reach` it, with
    /// a panic in `f` contained: the terminal is killed (its reader then
    /// reports it exited as usual) and every client gets a notice, so one
    /// terminal's bug does not end the router thread and every session.
    /// `None` when `w` cannot reach `t` or `f` panicked. Takes `&mut self`
    /// because the notice goes through `broadcast`.
    pub(super) fn guarded_in<R>(
        &mut self,
        reach: Reach,
        window: WindowId,
        term: TerminalId,
        what: &'static str,
        call: impl FnOnce(&dyn TerminalIo) -> R,
    ) -> Option<R> {
        let handle = match reach {
            Reach::Workspace => self.owned(window, term),
            Reach::Shown => self.shown_to(window, term),
        }?;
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
            self.observer_command(w, msg);
            return;
        }
        let Some(ws) = self.clients.get(&w).map(|c| c.workspace) else {
            return;
        };
        // Overview rows name their tab or terminal by id, in any workspace.
        if is_row_action(&msg) {
            self.row_action(w, msg);
            return;
        }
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
            ClientMsg::PromotePane { term } => self.model.promote_pane(ws, term.into()),
            ClientMsg::Focus { term } => self.model.focus(ws, term.into()),
            ClientMsg::SelectTab { index } => self.model.select_tab(ws, index_of(index)),
            ClientMsg::MoveTab { from, to } => {
                self.model.move_tab(ws, index_of(from), index_of(to))
            }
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
            ClientMsg::SubscribeOverview { on } => {
                self.subscribe_overview(w, on);
                return;
            }
            ClientMsg::WindowFocused { focused } => {
                self.window_focused(w, focused);
                return;
            }
            ClientMsg::Preview { term } => {
                self.set_preview(w, term.map(Into::into));
                return;
            }
            ClientMsg::Reveal {
                term,
                activation_token,
            } => {
                self.reveal(w, term.into(), activation_token);
                return;
            }
            ClientMsg::SetAttention { term, attention } => {
                self.set_attention(term.into(), attention);
                return;
            }
            ClientMsg::ShowOverview {
                activation_token,
                request,
            } => {
                self.show_overview(w, activation_token, request);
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
    /// the answer to a consent request, and Clear all. Typing, pasting and
    /// marking seen reach the terminals connection `w` shows (its
    /// workspace's and its preview); Clear all reaches every terminal;
    /// everything else only its workspace's, so a preview never resizes,
    /// scrolls or clicks the real terminal.
    pub(super) fn terminal_command(&mut self, w: WindowId, msg: ClientMsg) {
        match msg {
            ClientMsg::ActivityOutput { term, entry } => {
                self.activity_output(w, term.into(), entry);
            }
            ClientMsg::Consent { adapter, choice } => self.consent(&adapter, choice),
            ClientMsg::Input { term, bytes } => {
                let t = term.into();
                if self
                    .guarded_in(Reach::Shown, w, t, "input", |h| h.write(bytes))
                    .is_some()
                {
                    self.status_input(t, StatusInput::UserInput);
                }
            }
            ClientMsg::Paste { term, text } => self.paste(w, term, &text),
            ClientMsg::Key { term, event } => self.key(w, term, &event),
            ClientMsg::Text { term, text } => self.text(w, term, &text),
            ClientMsg::FocusReport { term, focused } => self.focus_report(w, term, focused),
            ClientMsg::MarkSeen { term } => {
                let t = term.into();
                if self.shown_to(w, t).is_some() {
                    self.status_input(t, StatusInput::Seen);
                }
            }
            ClientMsg::MarkAllSeen => self.mark_all_seen(),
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
            ClientMsg::Mouse { term, event } => self.mouse(w, term, event),
            // Every query is answered once, even for a terminal that is not
            // the client's or whose call panicked: the client queues its
            // copies.
            ClientMsg::SelectText {
                term,
                start,
                end,
                block,
            } => self.select_text(w, term, start, end, block),
            ClientMsg::SelectRange { term, range, block } => {
                self.select_range(w, term, range, block);
            }
            // Absolute lines and epochs are retired by `SelectRange`.
            ClientMsg::SelectTextAbs { .. } => self.send_selection(w, String::new()),
            ClientMsg::Span {
                term,
                request,
                at,
                kind,
                word_chars,
            } => self.span(w, term, request, at, kind, &word_chars),
            ClientMsg::Search {
                term,
                request,
                query,
            } => self.search(w, term, request, &query),
            ClientMsg::SearchVisible {
                term,
                request,
                query,
                within,
            } => self.search_visible(w, term, request, &query, within),
            ClientMsg::ScrollTo { term, at } => {
                self.move_viewport(w, term.into(), "scroll to", |s| s.scroll_to(at));
            }
            ClientMsg::ScrollToOffset { term, offset } => {
                self.move_viewport(w, term.into(), "scroll to offset", |s| {
                    s.scroll_to_offset(offset);
                    true
                });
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

    /// Runs `op` on terminal `t`'s state for client `w` and marks `t` damaged when `op` acted (returned `true`)
    /// and the viewport moved.
    fn move_viewport(
        &mut self,
        w: WindowId,
        t: TerminalId,
        what: &'static str,
        op: impl FnOnce(&mut TermState) -> bool,
    ) {
        let moved = self.guarded(w, t, what, |h| {
            let mut state = h.state().lock();
            let before = state.display_offset();
            op(&mut state) && state.display_offset() != before
        });
        if moved == Some(true) {
            self.damage.mark(t);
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
