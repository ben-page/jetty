//! The connection's lifecycle (background connect, restart) and the
//! server's messages: workspace views, screen updates, copied text, Recently
//! closed, busy flags, notices, windows to open, tabs other windows dropped,
//! search answers (for the search bar), the link under the pointer (see
//! `links`) and activity; the Overview's views, requests and preview updates;
//! raises and Overview requests (see `raise`); plus `Pace` and `FrameDone`.

use std::collections::VecDeque;
use std::sync::Arc;
use std::thread;
use std::time::Instant;

use crossbeam_channel::Receiver;
use jetty_protocol::{
    AttachTo, ClientEnv, ClientMsg, LaunchSpec, LayoutNode, PosRange, ServerMsg, TerminalId,
    WorkspaceView,
};
use jetty_render::ViewKey;

use super::commands::shows_in_tab;
use super::scratch::selection_survives_scratch;
use super::{ActivityState, ClientApp, CopyTarget, DEFAULT_HZ, Link, StartServer, StatusState};
use crate::conn::{Connection, STOP_GRACE, SocketTransport, UiError, connect_or_start_server};
use crate::consent::OpenDialog;
use crate::focus_report::FocusState;
use crate::latency::FrameStamps;
use crate::links::update_drops_hover;
use crate::overview::overlay::{OverviewState, UpdateRoute};
use crate::scratch::scratch_focus_after;
use crate::status::seen_to_send;

impl ClientApp {
    /// Picks up a finished background connect.
    pub(super) fn poll_link(&mut self) {
        let Link::Connecting(rx) = &self.link else {
            return;
        };
        match rx.try_recv() {
            Ok(Ok(conn)) => {
                // The new connection has heard no focus report.
                self.focus = FocusState::default();
                self.empty.connected(conn.attach());
                self.link = Link::Live(conn);
                // An overlay opened while connecting: what it sent was
                // dropped.
                let again = self
                    .overview
                    .as_ref()
                    .map_or_else(Vec::new, OverviewState::resubscribe);
                for m in again {
                    self.send(m);
                }
                // `jetty --overview`: queued after the attach.
                if let Some(request) = self.pending_overview.take() {
                    self.open_overview(request);
                }
            }
            Ok(Err(e)) => {
                tracing::warn!(error = %e, "could not connect");
                self.link = Link::Failed(failure_text(&e));
            }
            Err(crossbeam_channel::TryRecvError::Empty) => {}
            Err(crossbeam_channel::TryRecvError::Disconnected) => {
                self.link = Link::Failed(
                    "Could not reach the Jetty server: the connect thread ended.".into(),
                );
            }
        }
    }

    /// Starts the server if needed and connects again, forgetting the old
    /// session's state.
    pub(super) fn restart(&mut self) {
        let rx = spawn_connect(
            &self.start_server,
            AttachTo::Default,
            self.profiles.default_launch(&self.settings),
            self.client_env.clone(),
            &self.ctx,
            &self.trace,
        );
        self.reset(rx);
    }

    /// Stops the older, incompatible server this window reached, then
    /// starts this version's and connects to it, forgetting the old
    /// session's state. The live connection moves to the background thread,
    /// so the server's pinned process handle outlives the closed socket.
    pub(super) fn restart_server(&mut self) {
        let link = std::mem::replace(&mut self.link, Link::Failed(String::new()));
        let Link::Live(conn) = link else {
            // Nothing to stop (the banner offers this only while live).
            self.link = link;
            return;
        };
        let launch = self.profiles.default_launch(&self.settings);
        let rx = spawn_restart(
            conn,
            &self.start_server,
            launch,
            self.client_env.clone(),
            &self.ctx,
            &self.trace,
        );
        self.reset(rx);
    }

    /// Waits on `rx` for the next connection, forgetting the old session's
    /// state.
    pub(super) fn reset(&mut self, rx: Receiver<Result<Connection<SocketTransport>, UiError>>) {
        self.link = Link::Connecting(rx);
        self.ws = None;
        self.active_layout = None;
        self.focused = None;
        self.removed
            .extend(self.terms.drain().map(|(t, _)| ViewKey::Terminal(t)));
        self.closed.clear();
        self.busy.clear();
        self.statuses = StatusState::default();
        self.activity = ActivityState::default();
        self.geom.valid = false;
        self.resizes.clear();
        // The server ended the hold with the old connection.
        self.preview_hold = None;
        self.seqs.clear();
        self.sent_hz = None;
        self.selection = None;
        self.sel_drag = None;
        // The new server has none of these presses to release.
        self.reported = [None; 3];
        self.sep_drag = None;
        self.scratch.edge_drag = None;
        self.scratch.focus = false;
        self.ratios.clear();
        // A settings dialog puts the window back; no consent answer.
        self.drop_dialog_on_reconnect();
        self.search.close();
        self.select = None;
        // Requests from the old connection: the new server never made them.
        self.consent_queue.clear();
        self.quitting = false;
        self.pending_paste = None;
        self.copy_targets.clear();
        self.pending_span = None;
        self.links = crate::links::LinkState::default();
        self.last_report_cell = None;
        self.reset_windows();
        self.workspaces.reset();
        self.raise.reset();
        // Every restart attaches by default: the window gets a workspace.
        self.empty = super::empty_window::EmptyWindow::new(&AttachTo::Default);
        // The new connection never subscribed.
        self.stopped_previews.clear();
        if let Some(ov) = self.overview.take() {
            // The window keeps the options for its life.
            self.overview_list = ov.list_options();
            self.removed.push(crate::overview::preview::preview_key());
        }
    }

    /// Takes the messages that arrived and applies them (from `logic`, so
    /// also while the window is hidden).
    pub(super) fn drain(&mut self) {
        if let Link::Live(c) = &self.link {
            self.inbox.extend(c.try_iter());
        }
        let mut inbox = std::mem::take(&mut self.inbox);
        for msg in inbox.drain(..) {
            self.handle(msg);
        }
        self.inbox = inbox;
    }

    pub(super) fn handle(&mut self, msg: ServerMsg) {
        match msg {
            ServerMsg::Workspace(ws) => self.set_workspace(ws),
            ServerMsg::TermUpdate(u) => {
                match self.update_route(u.term) {
                    UpdateRoute::Window => {}
                    UpdateRoute::Preview => {
                        self.apply_preview(&u);
                        self.seqs.push(u.seq);
                        return;
                    }
                    // Still acknowledged, so the server's pacing goes on.
                    UpdateRoute::Drop => {
                        self.seqs.push(u.seq);
                        return;
                    }
                }
                self.search_updated(&u);
                self.drop_redrawn_link(&u);
                let view = self.terms.entry(u.term).or_default();
                if self
                    .selection
                    .as_ref()
                    .is_some_and(|s| s.term == u.term && !view.selection_survives(s, &u))
                {
                    // The text under the selection's lines changed or was lost.
                    self.selection = None;
                }
                view.apply(&u);
                self.select_mode_updated(u.term);
                self.seqs.push(u.seq);
                if let Some(ov) = &mut self.overview {
                    ov.screen_changed(u.term);
                }
            }
            ServerMsg::SelectedText { text } => {
                match route_selected_text(&mut self.copy_targets, text) {
                    Some((CopyTarget::Clipboard, text)) => self.ctx.copy_text(text),
                    Some((CopyTarget::Primary, text)) => self
                        .ctx
                        .send_cmd(egui::OutputCommand::TextSelectionSettled(text)),
                    None => {}
                }
            }
            ServerMsg::Span {
                term,
                request,
                range,
            } => self.apply_span(term, request, range),
            ServerMsg::Link {
                term,
                request,
                link,
            } => self.apply_link(term, request, link),
            ServerMsg::SearchResult {
                term,
                request,
                outcome,
            } => self.search_result(term, request, outcome),
            ServerMsg::SearchMatches {
                term,
                request,
                matches,
            } => self.search_matches(term, request, &matches),
            ServerMsg::ClosedSessions(list) => {
                self.closed = list;
                if let Some(ov) = &mut self.overview {
                    ov.invalidate();
                }
            }
            ServerMsg::ForegroundBusy { term, busy } => {
                self.busy.insert(term, busy);
            }
            ServerMsg::Notice { text } => self.show_notice(text),
            ServerMsg::OpenWindow { workspace } => self.queue_window(workspace),
            ServerMsg::TabDropOffered { tab } => self.tab_drop_offered(tab),
            ServerMsg::Workspaces(list) => self.set_workspaces(list),
            ServerMsg::RepoOffer {
                term, repo_name, ..
            } => self.offer_repo_move(term, repo_name),
            msg @ (ServerMsg::Activity { term, .. } | ServerMsg::ActivityOutput { term, .. }) => {
                self.activity_message(term, &msg);
            }
            ServerMsg::ConsentRequest(v) => self.consent_request(v),
            ServerMsg::Overview(view) => self.overview_view(view),
            ServerMsg::NeedsYou { count } => {
                self.needs_you = count;
                self.ctx.request_repaint();
            }
            msg @ (ServerMsg::Raise { .. }
            | ServerMsg::OverviewRequest(_)
            | ServerMsg::OpenOverview { .. }) => self.summoned(msg),
            ServerMsg::SizeReleased { term } => self.size_released(term),
            _ => {}
        }
    }

    /// Drops the link under the pointer when update `u` (not applied yet) redraws a row it covers or
    /// scrolls its terminal: the underline never sits on text that is no longer the link.
    fn drop_redrawn_link(&mut self, u: &jetty_protocol::TermUpdate) {
        let Some(v) = self.terms.get(&u.term) else {
            return;
        };
        let dims = (v.grid.cols(), v.grid.rows());
        if self.links.hover().is_some_and(|h| {
            h.term == u.term && update_drops_hover(h.rows, v.display_offset, dims, u)
        }) {
            self.links.drop_hover();
        }
    }

    /// Applies the answer to a word-span request: the selection becomes the
    /// word (less a trailing `.`, `:` or `,`, see
    /// [`crate::term_view::TermView::trim_word_end`]), and, if the button is
    /// already up, is offered as PRIMARY. An
    /// answer for any other request changes nothing.
    fn apply_span(&mut self, term: TerminalId, request: u32, range: Option<PosRange>) {
        if !span_answer(&mut self.pending_span, term, request) {
            return;
        }
        let Some(sel) = self.selection.as_mut().filter(|s| s.term == term) else {
            return;
        };
        match range {
            Some(range) => {
                let range = self
                    .terms
                    .get(&term)
                    .map_or(range, |v| v.trim_word_end(range, sel.anchor));
                sel.apply_span(range);
            }
            // Nothing to select: drop the click the word was to grow from.
            None if sel.anchor == sel.head => self.selection = None,
            None => {}
        }
        if self.sel_drag.is_none()
            && let Some(sel) = self.selection.clone()
        {
            self.request_text(&sel, CopyTarget::Primary);
        }
    }

    /// Shows a consent request now, or queues it behind the open dialog (a
    /// request for the adapter already being asked about is dropped).
    fn consent_request(&mut self, v: jetty_protocol::ConsentView) {
        let open = match self.dialog.as_ref() {
            None => OpenDialog::None,
            Some(super::Dialog::Consent(c)) => OpenDialog::Consent(&c.view.adapter),
            Some(_) => OpenDialog::Other,
        };
        if let Some(v) = self.consent_queue.arrive(open, v) {
            self.open_dialog(super::Dialog::Consent(super::dialogs::ConsentDialog::new(
                v,
            )));
        }
    }

    /// Takes a new workspace view: applies the window's ratio overrides,
    /// forgets terminals that are gone (a hidden scratch terminal is kept,
    /// but not its selection),
    /// follows the server's focus, and gives the scratch terminal the
    /// keyboard when it turns shown.
    fn set_workspace(&mut self, mut ws: WorkspaceView) {
        self.ratios.reconcile(ws.tabs.iter().map(|t| &t.layout));
        for tab in &mut ws.tabs {
            self.ratios.apply(&mut tab.layout);
        }
        let live = |t: TerminalId| {
            ws.scratch.as_ref().is_some_and(|s| s.term == t) || shows_in_tab(&ws, t)
        };
        let gone: Vec<TerminalId> = self.terms.keys().copied().filter(|t| !live(*t)).collect();
        for t in gone {
            self.terms.remove(&t);
            self.removed.push(ViewKey::Terminal(t));
        }
        if self.links.hover().is_some_and(|h| !live(h.term)) {
            self.links.drop_hover();
        }
        self.busy.retain(|t, _| live(*t));
        self.statuses.terminals = ws
            .terminals
            .iter()
            .filter(|v| live(v.id))
            .map(|v| (v.id, v.clone()))
            .collect();
        self.statuses.seen_sent.retain(|t, _| live(*t));
        self.activity.panels.retain(|t, _| live(*t));
        self.activity.open.retain(live);
        self.resizes.retain(live);
        self.toasts.retain_terminals(live);
        if self
            .selection
            .as_ref()
            .is_some_and(|s| !selection_survives_scratch(s.term, &ws))
        {
            self.selection = None;
            self.sel_drag = None;
        }
        let prev = self.ws.as_ref().and_then(|w| w.scratch.as_ref());
        self.scratch.focus = scratch_focus_after(prev, ws.scratch.as_ref(), self.scratch.focus);
        let active = usize::try_from(ws.active_tab).unwrap_or(usize::MAX);
        let tab = ws.tabs.get(active);
        self.focused = tab.map(|t| t.focused);
        self.active_layout = tab.and_then(|t| match t.layout.to_layout() {
            Ok(l) => Some(l),
            Err(e) => {
                tracing::warn!(error = %e, "server sent an invalid layout");
                None
            }
        });
        let prev_id = self.ws.as_ref().map(|w| w.id);
        self.ws = Some(ws);
        self.refresh_tab_decos();
        self.geom.valid = false;
        if prev_id != self.ws.as_ref().map(|w| w.id) {
            self.refresh_switcher();
        }
        self.overview_workspace_changed();
        // After the Overview adopted a preview that joined this workspace.
        self.empty_window_attached();
    }

    /// Recomputes the tab decorations from the workspace view and the colour
    /// scheme. Runs when either arrives, never per frame.
    pub(super) fn refresh_tab_decos(&mut self) {
        if let Some(ws) = &self.ws {
            crate::context::tab_decos(ws, &self.settings.colors.palette, &mut self.tab_decos);
        }
    }

    /// Marks the terminals in view seen (see [`seen_to_send`]): the active
    /// tab's and the shown scratch terminal, while the window has focus.
    pub(super) fn send_seen(&mut self, ctx: &egui::Context) {
        let focused = super::window_has_focus(ctx);
        if self.overview.is_some() {
            // The overlay covers the panes: only its preview is in view.
            self.overview_seen(focused);
            return;
        }
        let Some(ws) = &self.ws else { return };
        self.statuses.visible.clear();
        if let Some(tab) = usize::try_from(ws.active_tab)
            .ok()
            .and_then(|i| ws.tabs.get(i))
        {
            self.statuses
                .visible
                .extend(tab.layout.nodes.iter().filter_map(|n| match n {
                    LayoutNode::Leaf(t) => Some(*t),
                    _ => None,
                }));
        }
        if let Some(s) = self.shown_scratch() {
            self.statuses.visible.push(s.term);
        }
        for msg in seen_to_send(
            focused,
            &self.statuses.visible,
            &self.statuses.terminals,
            &mut self.statuses.seen_sent,
        ) {
            self.send(msg);
        }
    }

    /// Re-derives the active layout after a local ratio change.
    pub(super) fn refresh_active_layout(&mut self) {
        let Some(ws) = &self.ws else { return };
        let active = usize::try_from(ws.active_tab).unwrap_or(usize::MAX);
        self.active_layout = ws.tabs.get(active).and_then(|t| t.layout.to_layout().ok());
        self.geom.valid = false;
    }

    /// Sends `Pace` when the display's refresh rate is first known or changes.
    pub(super) fn pace(&mut self) {
        let hz = self
            .ctx
            .input(|i| i.viewport().monitor_refresh_rate)
            .filter(|hz| hz.is_finite() && *hz > 0.0)
            .unwrap_or(DEFAULT_HZ);
        if self.sent_hz != Some(hz) {
            self.sent_hz = Some(hz);
            self.send(ClientMsg::Pace { refresh_hz: hz });
        }
    }

    /// Acknowledges every update applied since the last drawn frame. Called
    /// only from `ui`, after drawing: while the window is hidden nothing is
    /// acknowledged, so the server stops pushing once its credit runs out.
    /// With the latency trace on, it also logs each update's arrival and
    /// this frame, and keeps the `seq`s for this frame's paint stamp, which
    /// the next frame's end logs (see [`crate::latency`]).
    pub(super) fn frame_done(&mut self, frame_start: Instant) {
        if self.seqs.is_empty() {
            return;
        }
        let draw_ms = frame_start.elapsed().as_secs_f32() * 1000.0;
        if self.trace.on() {
            trace_drawn(&self.trace, &self.seqs);
        }
        if self.frame_trace.on() {
            self.frame_trace.drawn(&self.seqs);
            // The next frame logs this one's paint: make sure it comes, even
            // on an idle screen.
            self.ctx.request_repaint();
        }
        for seq in std::mem::take(&mut self.seqs) {
            self.send(ClientMsg::FrameDone { seq, draw_ms });
        }
    }
}

impl ClientApp {
    /// The latency trace at the end of a frame, after its work and before
    /// its paint: logs this frame's `key_in`, if its input held a key, then
    /// `painted` for each update the last frame applied, with that frame's
    /// paint stamp (see [`crate::latency`]). Called only when the trace is on.
    pub(super) fn trace_frame_end(&mut self) {
        if let Some(key_in) = self.frame_trace.take_key_in() {
            tracing::info!(target: "jetty_latency", key_in, "key in");
        }
        self.frame_trace
            .frame_end(self.paint_stamp.take(), |seq, painted| {
                tracing::info!(target: "jetty_latency", seq, painted, "update painted");
            });
    }
}

/// Logs, once per `seq`, when each of `seqs` arrived and that the frame
/// that applied it was drawn now (see [`crate::latency`]).
fn trace_drawn(trace: &FrameStamps, seqs: &[u64]) {
    let drawn = jetty_platform::monotonic_ns();
    for &seq in seqs {
        if let Some(received) = trace.drawn(seq) {
            tracing::info!(target: "jetty_latency", seq, received, drawn, "update drawn");
        }
    }
}

/// A connection made before the window, as [`spawn_connect`]'s result, so
/// [`ClientApp::poll_link`] takes it up like any other.
pub(super) fn connected(
    conn: Connection<SocketTransport>,
) -> Receiver<Result<Connection<SocketTransport>, UiError>> {
    let (tx, rx) = crossbeam_channel::bounded(1);
    // Cannot fail: the receiver is alive and the channel empty.
    let _ = tx.send(Ok(conn));
    rx
}

/// Connects (starting the server if needed) on a background thread;
/// `launch` starts a workspace the attach creates.
pub(super) fn spawn_connect(
    start: &StartServer,
    attach: AttachTo,
    launch: Option<LaunchSpec>,
    env: ClientEnv,
    ctx: &egui::Context,
    trace: &Arc<FrameStamps>,
) -> Receiver<Result<Connection<SocketTransport>, UiError>> {
    let (tx, rx) = crossbeam_channel::bounded(1);
    let (start, ctx, trace) = (Arc::clone(start), ctx.clone(), Arc::clone(trace));
    let spawned = thread::Builder::new().name("jetty-connect".into()).spawn({
        let tx = tx.clone();
        move || {
            let wake = ctx.clone();
            let r = connect_or_start_server(
                || start(),
                attach,
                launch,
                env,
                Box::new(move || wake.request_repaint()),
                trace,
            );
            let _ = tx.send(r);
            ctx.request_repaint();
        }
    });
    if let Err(e) = spawned {
        let _ = tx.send(Err(UiError::Io(e)));
    }
    rx
}

/// Stops the server `conn` reached, then connects (starting this version's
/// server) on a background thread; `launch` as for [`spawn_connect`].
fn spawn_restart(
    conn: Connection<SocketTransport>,
    start: &StartServer,
    launch: Option<LaunchSpec>,
    env: ClientEnv,
    ctx: &egui::Context,
    trace: &Arc<FrameStamps>,
) -> Receiver<Result<Connection<SocketTransport>, UiError>> {
    let (tx, rx) = crossbeam_channel::bounded(1);
    let (start, ctx, trace) = (Arc::clone(start), ctx.clone(), Arc::clone(trace));
    let spawned = thread::Builder::new().name("jetty-restart".into()).spawn({
        let tx = tx.clone();
        move || {
            let stopped = conn.stop_server(STOP_GRACE);
            // The old server is gone (or was not stopped): let go of it.
            drop(conn);
            let r = match stopped {
                Ok(()) => {
                    let wake = ctx.clone();
                    connect_or_start_server(
                        || start(),
                        AttachTo::Default,
                        launch,
                        env,
                        Box::new(move || wake.request_repaint()),
                        trace,
                    )
                }
                Err(e) => {
                    tracing::warn!(error = %e, "could not stop the old server");
                    Err(UiError::StopServer(e))
                }
            };
            let _ = tx.send(r);
            ctx.request_repaint();
        }
    });
    if let Err(e) = spawned {
        let _ = tx.send(Err(UiError::Io(e)));
    }
    rx
}

/// The banner text for a failed connect or restart.
fn failure_text(e: &UiError) -> String {
    match e {
        UiError::StopServer(cause) => format!("Could not stop the old Jetty server: {cause}."),
        UiError::StartServer(cause) => format!("Could not start the Jetty server: {cause}."),
        other => format!("Could not reach the Jetty server: {other}."),
    }
}

/// Whether a `Span` answer is the one wanted: it is for the pending request,
/// which is then done. Any other answer leaves `pending` as it was.
fn span_answer(pending: &mut Option<(TerminalId, u32)>, term: TerminalId, request: u32) -> bool {
    if *pending == Some((term, request)) {
        *pending = None;
        true
    } else {
        false
    }
}

/// Pops the target the answer belongs to; empty text consumes its target
/// but sets nothing.
fn route_selected_text(
    targets: &mut VecDeque<CopyTarget>,
    text: String,
) -> Option<(CopyTarget, String)> {
    let target = targets.pop_front()?;
    (!text.is_empty()).then_some((target, text))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::conn::StopError;

    #[test]
    fn span_answer_applies_only_to_the_pending_request() {
        let t = TerminalId::from(1);
        let mut pending = Some((t, 7));
        assert!(!span_answer(&mut pending, t, 6), "an older request");
        assert!(
            !span_answer(&mut pending, TerminalId::from(2), 7),
            "another terminal"
        );
        assert_eq!(pending, Some((t, 7)));
        assert!(span_answer(&mut pending, t, 7));
        assert_eq!(pending, None);
        assert!(!span_answer(&mut pending, t, 7), "answered once");
    }

    #[test]
    fn a_stop_failure_is_not_called_unreachable() {
        let text = failure_text(&UiError::StopServer(StopError::StillRunning));
        assert_eq!(
            text,
            "Could not stop the old Jetty server: the server is still running after SIGKILL."
        );
        let text = failure_text(&UiError::UntrustedPeer);
        assert_eq!(
            text,
            "Could not reach the Jetty server: the server socket belongs to another user."
        );
    }

    #[test]
    fn a_start_failure_says_so_once() {
        let text = failure_text(&UiError::StartServer(std::io::Error::other(
            "another server uses the state folder (/s/jetty)",
        )));
        assert_eq!(
            text,
            "Could not start the Jetty server: another server uses the state folder (/s/jetty)."
        );
    }

    #[test]
    fn answers_go_to_their_targets_in_order() {
        let mut q = VecDeque::from([CopyTarget::Primary, CopyTarget::Clipboard]);
        assert_eq!(
            route_selected_text(&mut q, "a".into()),
            Some((CopyTarget::Primary, "a".into()))
        );
        assert_eq!(
            route_selected_text(&mut q, "b".into()),
            Some((CopyTarget::Clipboard, "b".into()))
        );
        assert!(q.is_empty());
    }

    #[test]
    fn empty_answers_still_consume_a_target() {
        let mut q = VecDeque::from([CopyTarget::Primary, CopyTarget::Clipboard]);
        assert_eq!(route_selected_text(&mut q, String::new()), None);
        assert_eq!(
            route_selected_text(&mut q, "b".into()),
            Some((CopyTarget::Clipboard, "b".into()))
        );
    }

    use super::super::test_support::{split, term, term_view};
    use crate::selection::{SelKind, Selection};
    use jetty_protocol::{Pos, ScreenView, SplitDir};

    fn p(offset: u32) -> Pos {
        Pos::new(ScreenView::Primary, 0, offset)
    }

    /// Terminal 1 showing `text` on its first row, with a double click's
    /// word request pending at offset `click`; returns the request id.
    fn clicked(text: &str, click: u32) -> (ClientApp, u32) {
        let mut app = ClientApp::for_test();
        app.show(split(SplitDir::Down, term(1), term(2)));
        let mut v = term_view(10, 3, 0, 0);
        for (cell, ch) in v.grid.row_mut(0).iter_mut().zip(text.chars()) {
            cell.text = ch.to_string();
        }
        app.add_term(term(1), v);
        app.add_term(term(2), term_view(10, 3, 0, 0));
        app.selection = Some(Selection::new(term(1), p(click)));
        app.request_span(term(1), p(click));
        let request = app.pending_span.expect("a request").1;
        (app, request)
    }

    #[test]
    fn a_word_span_answer_drops_a_trailing_full_stop() {
        let (mut app, request) = clicked("x.rs.", 1);
        app.handle(ServerMsg::Span {
            term: term(1),
            request,
            range: Some(PosRange::new(p(0), p(4))),
        });
        let sel = app.selection.expect("the word");
        assert_eq!(
            (sel.anchor, sel.head, sel.kind),
            (p(0), p(3), SelKind::Word)
        );
    }
}
