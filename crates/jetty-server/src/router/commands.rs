//! Client commands and terminal events, applied by the router.

use std::panic::{self, AssertUnwindSafe};

use jetty_core::{DEFAULT_TITLE, StatusInput, TerminalId, WindowId, WorkspaceId};
use jetty_protocol::ClientMsg;
use jetty_pty::TerminalIo;
use jetty_term::{TermEvent, TermState};

use super::launch::launch_of;
use super::overview_actions::is_row_action;
use super::{Router, panics};
use crate::query::Ask;

/// Which terminals a command from a connection may reach.
#[derive(Clone, Copy)]
pub(super) enum Reach {
    /// Those of its window's workspace: scrolling, clicking and selecting.
    Workspace,
    /// Those it shows: its workspace's and its preview. Typing (keys, text
    /// and raw input), pasting, focus reports, marking seen and resizing (a
    /// preview's resize holds the size, see `observers`).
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
    pub(super) fn shown_to(&self, w: WindowId, t: TerminalId) -> Option<&dyn TerminalIo> {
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
    /// a panic in `f` contained: the terminal is stopped
    /// ([`stop_after_panic`](Self::stop_after_panic): killed, every client
    /// told once, its later events dropped), so one terminal's bug does not
    /// end the router thread and every session. `None` when `w` cannot reach
    /// `t` or `f` panicked. Takes `&mut self` because the notice goes
    /// through `broadcast`.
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
        let called = panic::catch_unwind(AssertUnwindSafe(|| call(handle)));
        self.contained_call(term, what, called)
    }

    /// Runs `f` on terminal `t`, whether or not any window reaches it, with a panic
    /// in `f` contained as in [`guarded_in`](Self::guarded_in). For input
    /// the router sends on its own (see `held_presses`). `None` when `t` is
    /// gone or `f` panicked.
    pub(super) fn guarded_term<R>(
        &mut self,
        term: TerminalId,
        what: &'static str,
        call: impl FnOnce(&dyn TerminalIo) -> R,
    ) -> Option<R> {
        let handle = self.terms.get(&term)?.as_ref();
        let called = panic::catch_unwind(AssertUnwindSafe(|| call(handle)));
        self.contained_call(term, what, called)
    }

    /// The result of a guarded call on terminal `term` (`what`), the
    /// terminal stopped if the call panicked.
    fn contained_call<R>(
        &mut self,
        term: TerminalId,
        what: &'static str,
        called: std::thread::Result<R>,
    ) -> Option<R> {
        match called {
            Ok(r) => Some(r),
            Err(p) => {
                self.stop_after_panic(term, what, panics::panic_text(&*p));
                None
            }
        }
    }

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
        let fx = match msg {
            ClientMsg::NewTab { cwd_from } => self.new_tab(ws, cwd_from),
            ClientMsg::Split { term, dir } => self.split(ws, term.into(), dir.into()),
            ClientMsg::ToggleScratch => self.toggle_scratch(ws),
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
            ClientMsg::QuitAll => self.quit_all(w),
            ClientMsg::Detach => return self.detach(w),
            ClientMsg::DropTabOutside { tab } => return self.drop_tab_outside(w, tab.into()),
            ClientMsg::ClaimDroppedTab { tab, index } => {
                return self.claim_dropped_tab(w, tab.into(), index);
            }
            ClientMsg::SetPrefs(p) => return self.set_prefs(w, p),
            ClientMsg::SwitchWorkspace { to, launch } => {
                return self.switch_workspace(w, &to, launch.as_ref());
            }
            ClientMsg::RenameWorkspace { workspace, name } => {
                return self.rename_workspace(workspace.into(), name);
            }
            ClientMsg::EndWorkspace { workspace } => {
                return self.end_workspace(w, workspace.into());
            }
            ClientMsg::SubscribeOverview { on } => return self.subscribe_overview(w, on),
            ClientMsg::WindowFocused { focused } => return self.window_focused(w, focused),
            ClientMsg::Preview { term } => return self.set_preview(w, term.map(Into::into)),
            ClientMsg::Reveal {
                term,
                activation_token,
            } => return self.reveal(w, term.into(), activation_token),
            ClientMsg::RaiseWorkspace {
                workspace,
                activation_token,
            } => return self.raise_workspace(w, workspace.into(), activation_token),
            ClientMsg::SetAttention { term, attention } => {
                return self.set_attention(term.into(), attention);
            }
            ClientMsg::ShowOverview {
                activation_token,
                request,
            } => return self.show_overview(w, activation_token, request),
            ClientMsg::AnswerHeld { term, run } => return self.answer_held(w, term.into(), run),
            other => return self.terminal_command(w, other),
        };
        self.apply(fx);
    }

    /// Commands aimed at one terminal's PTY, emulator state or activity log,
    /// the answer to a consent request, and Clear all. Typing, pasting,
    /// marking seen and resizing reach the terminals connection `w` shows (its
    /// workspace's and its preview); Clear all reaches every terminal;
    /// everything else only its workspace's, so a preview never scrolls or
    /// clicks the real terminal.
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
            ClientMsg::Resize { term, cols, rows } => self.resize(w, term.into(), cols, rows),
            ClientMsg::ReleasePreviewSize { term } => self.end_preview_hold(w, term.into()),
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
            // Every query is answered once, in its turn, even for a
            // terminal that is not the client's or whose call panicked: the
            // client queues its copies (see `queries`).
            ClientMsg::SelectText {
                term,
                start,
                end,
                block,
            } => self.query(w, term, "select text", Ask::TextAt { start, end, block }),
            ClientMsg::SelectRange { term, range, block } => {
                self.query(w, term, "select range", Ask::Text { range, block });
            }
            // Absolute lines and epochs are retired by `SelectRange`.
            ClientMsg::SelectTextAbs { term, .. } => self.retired_selection(w, term),
            ClientMsg::Span {
                term,
                request,
                at,
                kind,
                word_chars,
            } => {
                let ask = Ask::Span {
                    request,
                    at,
                    kind,
                    word_chars,
                };
                self.query(w, term, "span", ask);
            }
            ClientMsg::Search {
                term,
                request,
                query,
            } => self.query(w, term, "search", Ask::Search { request, query }),
            ClientMsg::SearchVisible {
                term,
                request,
                query,
                within,
            } => {
                let ask = Ask::Visible {
                    request,
                    query,
                    within,
                };
                self.query(w, term, "search visible", ask);
            }
            ClientMsg::LinkAt { term, request, at } => self.link_at(w, term, request, at),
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

    /// Applies what terminal `t`'s pending slot holds, in arrival order.
    pub(super) fn term_events(&mut self, t: TerminalId) {
        let _span = tracing::debug_span!("terminal", id = t.get()).entered();
        // The slot's lock is held only for the take: the reader merges into
        // a fresh slot while these are applied, and wakes the router again.
        // A panic below leaves `taken` empty, which only costs its capacity.
        let mut events = std::mem::take(&mut self.taken);
        self.pending.take(t, &mut events);
        // Whether the terminal's tab title may have changed.
        let mut retitled = false;
        // Whether its status or status message changed.
        let mut restatused = false;
        // Whether a program status report arrived (its app or title may
        // have changed).
        let mut reported = false;
        let now = self.since_start();
        for ev in events.drain(..) {
            match ev {
                TermEvent::Title(title) => {
                    self.model.set_title(t, title);
                    retitled = true;
                }
                TermEvent::ResetTitle => {
                    self.model.set_title(t, DEFAULT_TITLE.to_owned());
                    retitled = true;
                }
                // The folder names the tab when the program sets no title. Its host decides whether paths link.
                TermEvent::Cwd { host, path } => {
                    self.note_cwd_host(t, &host);
                    retitled |= self.reported_cwd(t, &host, path);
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
                // Events added to jetty-term later are ignored until the
                // router has a use for them. Query replies are not events:
                // jetty-pty writes them to the PTY itself.
                _ => {}
            }
        }
        self.taken = events;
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

    /// Resizes terminal `t` for connection `w`: one of its window's workspace,
    /// or its preview. A preview's resize makes `w` the holder of `t`'s size
    /// ([`hold_preview_size`](Self::hold_preview_size)); a workspace's holds
    /// nothing and leaves any hold in place.
    fn resize(&mut self, w: WindowId, t: TerminalId, cols: u16, rows: u16) {
        let previewed = self.owned(w, t).is_none();
        let done = self.guarded_in(Reach::Shown, w, t, "resize", |h| {
            if let Err(e) = h.resize(cols, rows) {
                tracing::warn!(terminal = t.get(), error = %e, "resize failed");
            }
        });
        if done.is_some() {
            self.damage.mark(t);
            if previewed {
                self.hold_preview_size(w, t);
            }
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
