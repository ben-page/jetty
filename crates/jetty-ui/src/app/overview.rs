//! The Overview overlay in the window: opening, closing and toggling it,
//! feeding it server messages and keys, preparing and drawing it (a panel
//! over the whole window, or all of an empty window under its menu bar),
//! and carrying out what it asks for. The overlay never changes
//! pane geometry, so nothing here sends `Scroll` or `Mouse`; the preview's
//! `Resize` while it has the keyboard is `preview_hold`'s.

use std::time::Instant;

use egui::Rect;
use jetty_core::grid_dims;
use jetty_protocol::{OverviewRequest, OverviewView, TermUpdate, TerminalId};
use jetty_render::RenderResources;

use super::commands::shows_in_tab;
use super::empty_window::{CloseStep, Toggle};
use super::raise::Bring;
use super::view::grid_rect;
use super::{ClientApp, Confirmed, Dialog, WindowTarget};
use crate::chrome::color32;
use crate::menus::Command;
use crate::overview::dialogs::OverviewDialog;
use crate::overview::frame::{self, Look, OverlayRects};
use crate::overview::overlay::{Effect, OverviewState, UpdateRoute, route_update};
use crate::overview::preview::{PREVIEW_PAD, preview_key};
use crate::term_view::TermView;

/// Whether `ev` is the Escape key (pressed or released).
fn is_escape(ev: &egui::Event) -> bool {
    matches!(
        ev,
        egui::Event::Key {
            key: egui::Key::Escape,
            ..
        }
    )
}

impl ClientApp {
    /// Opens the overlay for `request` with the remembered layout (grouping
    /// and folds, shared by every window) and the filter and search it had
    /// when last closed in this window; already open, a Quit and End
    /// Everything request raises its list there.
    pub(super) fn open_overview(&mut self, request: OverviewRequest) {
        if let Some(ov) = &mut self.overview {
            ov.request(request);
        } else {
            let mut ov = OverviewState::new(
                request,
                self.key_target(),
                &self.bindings,
                self.overview_list.clone(),
            );
            ov.set_home(self.home.clone());
            ov.set_homes(self.workspace_list());
            ov.set_window_mode(self.settings.workspaces.window_mode);
            ov.set_layout(self.client_state.overview);
            self.overview = Some(ov);
        }
        self.refresh_overview();
        self.ctx.request_repaint();
    }

    /// Closes the overlay: the subscription and the preview stop, the
    /// preview's GPU state goes, and the window keeps its grouping, filter
    /// and search for the next opening. (In a window with no workspace
    /// closing the overlay closes the window instead: see `close_overlay`.)
    pub(super) fn close_overview(&mut self) {
        let Some(ov) = self.overview.take() else {
            return;
        };
        self.end_preview_hold();
        self.overview_list = ov.list_options();
        // Its updates still in flight are dropped, not kept as a stray copy
        // (only while the window has a workspace: see `route_update`). A
        // dropped update the window later needs, such as the first full one
        // of a terminal that joins its workspace, is healed by the full
        // update the server sends for the `Resize` of the new pane.
        if let Some(t) = ov.streamed()
            && !self.stopped_previews.contains(&t)
        {
            self.stopped_previews.push(t);
        }
        for m in OverviewState::closing() {
            self.send(m);
        }
        self.removed.push(preview_key());
        self.ctx.request_repaint();
    }

    /// The Overview's command (`Command::OpenOverview`: Workspace menu,
    /// palette, shortcut): opens or closes the overlay here, with no round
    /// trip to the server. Closing it in a window with no workspace closes
    /// the window.
    pub(super) fn toggle_overview(&mut self) {
        match self.empty.toggle(self.overview.is_some()) {
            Toggle::Open(request) => self.open_overview(request),
            Toggle::Close(step) => self.apply_close(step),
        }
    }

    /// Closes the overlay, or the window when the overlay is all it shows
    /// (`after_attach`: a workspace was chosen in the same step, so the
    /// overlay waits for its view).
    pub(super) fn close_overlay(&mut self, after_attach: bool) {
        let step = self.empty.close_step(after_attach);
        self.apply_close(step);
    }

    fn apply_close(&mut self, step: CloseStep) {
        match step {
            CloseStep::Overlay => self.close_overview(),
            CloseStep::Window => self.close_empty_window(),
            CloseStep::WhenAttached => {}
        }
    }

    /// Takes a view from the server (a late one after closing is dropped).
    pub(super) fn overview_view(&mut self, view: OverviewView) {
        if let Some(ov) = &mut self.overview {
            ov.set_view(view);
        }
    }

    /// Whether `term` is in this window's workspace (a tab or the scratch
    /// terminal).
    pub(super) fn in_workspace(&self, term: TerminalId) -> bool {
        self.ws.as_ref().is_some_and(|ws| {
            shows_in_tab(ws, term) || ws.scratch.as_ref().is_some_and(|s| s.term == term)
        })
    }

    /// Where a screen update for `term` goes (see [`route_update`]): the
    /// preview's screen for the streamed terminal outside this workspace
    /// (not `terms`: a workspace change prunes it there, and the server then
    /// sends only damage), nowhere for a stopped preview's late updates.
    pub(super) fn update_route(&self, term: TerminalId) -> UpdateRoute {
        let streamed = self.overview.as_ref().and_then(OverviewState::streamed);
        route_update(
            term,
            self.in_workspace(term),
            self.ws.is_some(),
            streamed,
            &self.stopped_previews,
        )
    }

    /// Applies an update routed to the preview.
    pub(super) fn apply_preview(&mut self, u: &TermUpdate) {
        if let Some(ov) = &mut self.overview {
            ov.apply_preview(u);
        }
    }

    /// The workspace view changed: stopped previews are forgotten (their late
    /// updates have arrived by now or are pruned with the next view), the
    /// rows rebuild, and a streamed terminal that just joined this workspace
    /// keeps its live screen (its updates now go to the window's own copy).
    pub(super) fn overview_workspace_changed(&mut self) {
        self.stopped_previews.clear();
        let Some(t) = self.overview.as_ref().map(OverviewState::streamed) else {
            return;
        };
        let joined = t.filter(|t| self.in_workspace(*t));
        let Some(ov) = &mut self.overview else { return };
        ov.invalidate();
        if let Some(t) = joined
            && let Some(v) = ov.preview_view.take()
        {
            // The live screen wins over any copy the window made.
            self.terms.insert(t, v);
        }
    }

    /// The window's own copy of `term`, only while it is in this workspace
    /// (a copy of any other terminal would be stale).
    fn own_screen(&self, term: TerminalId) -> Option<&TermView> {
        if self.in_workspace(term) {
            self.terms.get(&term)
        } else {
            None
        }
    }

    /// Rebuilds the rows if their inputs changed and carries out what that
    /// asks for (a new `Preview`, a waiting dialog). Cheap when nothing
    /// changed; runs every `logic`.
    pub(super) fn refresh_overview(&mut self) {
        let mine = self.ws.as_ref().map(|w| w.id);
        let (now, hidden) = self
            .ctx
            .input(|i| (i.time, i.viewport().visible() == Some(false)));
        let Some(ov) = &mut self.overview else { return };
        if hidden {
            // A hidden window runs only `logic`, whose clock stands still
            // (egui's `run_logic`): the hold would never end, and its timed
            // repaint would wake the window over and over.
            ov.release_rows();
        } else if let Some(left) = ov.rows_held(now) {
            // A rebuild a click sequence holds runs when it ends, without
            // input.
            self.ctx.request_repaint_after(left);
        }
        if ov.refresh(&self.closed, mine) {
            // A change made while drawing (a click) shows next frame.
            self.ctx.request_repaint();
        }
        self.overview_effects();
    }

    /// `MarkSeen` for the previewed terminal once it has been on screen for
    /// the dwell while the window has focus, or was typed into; the panes
    /// under the overlay are not in view. A running dwell repaints when it
    /// ends, so the mark goes out without input.
    pub(super) fn overview_seen(&mut self, window_focused: bool) {
        let now = Instant::now();
        let Some(ov) = &mut self.overview else { return };
        let msgs = ov.seen(window_focused, now);
        if let Some(left) = ov.dwell_left(now) {
            self.ctx.request_repaint_after(left);
        }
        for m in msgs {
            self.send(m);
        }
    }

    /// Gives this frame's events to the overlay (menu mode first). Stops
    /// when the overlay closes or a dialog opens. Escape with a popup open
    /// (the Show menu) only closes the popup: egui does that when it draws
    /// it.
    pub(super) fn overview_keys(&mut self) {
        let events = std::mem::take(&mut self.events);
        let tags = std::mem::take(&mut self.tags);
        let has_workspace = self.has_workspace();
        let popup_open = egui::Popup::is_any_open(&self.ctx);
        debug_assert_eq!(tags.len(), events.len(), "`tag_keys` tags every event");
        for (i, ev) in events.iter().enumerate() {
            // `tags` is `events`' (filled by `tag_keys`). A release build that broke that would go untagged, not
            // panic.
            let tag = tags.get(i).copied().flatten();
            if self.overview.is_none() || self.dialog.is_open() {
                break;
            }
            if popup_open && is_escape(ev) {
                continue;
            }
            if self.menu_mode_event(ev) {
                continue;
            }
            if let Some(ov) = &mut self.overview {
                ov.key(ev, tag, &mut self.key_tags, has_workspace);
            }
            self.overview_effects();
        }
        if let Some(ov) = &mut self.overview {
            ov.finish_keys(&mut self.key_tags);
        }
        self.overview_effects();
        self.events = events;
        self.tags = tags;
        // A filter or fold changed by a key shows in this frame's drawing.
        self.refresh_overview();
    }

    /// The overlay's layout and the preview's grid rect (snapped like a
    /// pane's), for the whole window `window` and the pane area `area`.
    pub(super) fn overview_layout(&self, window: Rect, area: Rect) -> Option<(OverlayRects, Rect)> {
        self.overview.as_ref()?;
        let rects = frame::layout(window, area, self.has_workspace());
        let inset = PREVIEW_PAD - crate::panes::PANE_PAD;
        Some((rects, grid_rect(rects.preview.shrink(inset), self.ppp)))
    }

    /// The grid size `(cols, rows)` that fits the preview's grid rect
    /// `grid`: what the preview shows, and the size it gives the terminal
    /// while it holds the keyboard (see `preview_hold`).
    pub(super) fn preview_fit(&self, grid: Rect) -> (u16, u16) {
        let core = jetty_core::Rect {
            x: 0.0,
            y: 0.0,
            w: grid.width() * self.ppp,
            h: grid.height() * self.ppp,
        };
        grid_dims(core, self.cell_px.0, self.cell_px.1)
    }

    /// Copies the part of the previewed grid that fits `grid` and prepares
    /// it for drawing (under its own renderer key).
    pub(super) fn prepare_overview(
        &mut self,
        res: &mut RenderResources,
        rs: &egui_wgpu::RenderState,
        grid: Rect,
    ) {
        let Some(term) = self.overview.as_ref().and_then(|ov| ov.preview) else {
            return;
        };
        let own = self.in_workspace(term);
        let fit = self.preview_fit(grid);
        let Some(ov) = &mut self.overview else { return };
        // By ownership: the window's copy only for its own terminals.
        let src = match (own, self.terms.get(&term), &ov.preview_view) {
            (true, Some(v), _) | (false, _, Some(v)) => &v.grid,
            _ => return,
        };
        let px = [grid.width() * self.ppp, grid.height() * self.ppp];
        ov.shown.sync(term, src, fit);
        res.prepare(preview_key(), &rs.device, &rs.queue, &mut ov.shown.grid, px);
    }

    /// Draws the overlay and carries out what the pointer asked for.
    pub(super) fn draw_overview(&mut self, rects: &OverlayRects, grid: Rect) {
        let has_workspace = self.has_workspace();
        let bg = color32(self.settings.colors.background).gamma_multiply(self.window_opacity());
        let has_screen = self.overview.as_ref().is_some_and(|ov| {
            let own = ov.preview.and_then(|t| self.own_screen(t));
            ov.preview.is_some() && ov.screen(own).is_some()
        });
        let look = Look {
            chrome: self.chrome,
            bg,
            rows: self.settings.overview.rows,
        };
        let Some(ov) = &mut self.overview else { return };
        frame::draw(
            &self.ctx,
            ov,
            rects,
            has_screen.then_some(grid),
            &look,
            has_workspace,
        );
        self.overview_effects();
        // Rebuild now what a click changed, repainting so it shows.
        self.refresh_overview();
    }

    /// Saves the open overlay's layout when the user changed it (the
    /// grouping or a Quiet or Recently closed fold), so the next window opens
    /// with it.
    fn remember_overview_layout(&mut self) {
        let Some(layout) = self.overview.as_ref().map(OverviewState::layout) else {
            return;
        };
        if layout != self.client_state.overview {
            self.client_state.overview = layout;
            self.save_client_state(move |s| s.overview = layout);
        }
    }

    /// Carries out the overlay's effects, then shows its dialog when no
    /// other dialog is open.
    fn overview_effects(&mut self) {
        self.remember_overview_layout();
        let effects = self
            .overview
            .as_mut()
            .map_or_else(Vec::new, OverviewState::take_effects);
        // `AttachHere` then `Close`: the overlay waits for the new view.
        let mut attached = false;
        for e in effects {
            match e {
                Effect::Send(m) => self.send(m),
                Effect::Close => self.close_overlay(attached),
                Effect::RunAction(a) => self.run_action(a),
                Effect::RequestPaste => self
                    .ctx
                    .send_viewport_cmd(egui::ViewportCommand::RequestPaste),
                Effect::Notice(text) => self.show_notice(text),
                Effect::Reveal(term) => self.reveal_with_token(Bring::Terminal(term)),
                Effect::RaiseWorkspace(ws) => self.reveal_with_token(Bring::Workspace(ws)),
                Effect::AttachHere(to) => {
                    attached = true;
                    self.attach_here(to);
                }
                Effect::Launch(target) => {
                    // Single window mode shows a detached workspace here
                    // instead: the Overview closes, as for this window's own.
                    let here = self.single_window() && matches!(target, WindowTarget::Workspace(_));
                    self.queue_launch(target);
                    if here {
                        self.close_overlay(attached);
                    }
                }
                Effect::CloseWindow => self.close_after_reveal(),
                Effect::StreamStopped(t) => {
                    if !self.stopped_previews.contains(&t) {
                        self.stopped_previews.push(t);
                    }
                }
            }
        }
        self.show_overview_dialog();
    }

    /// Shows the overlay's dialog as one of the window's own (so the rename,
    /// confirmation and re-run dialogs are the existing ones). Taken from
    /// the overlay either way: refused while a dialog is open, it is
    /// dropped, never shown later out of context.
    pub(super) fn show_overview_dialog(&mut self) {
        let Some(d) = self.overview.as_mut().and_then(|ov| ov.dialog.take()) else {
            return;
        };
        let d = match d {
            OverviewDialog::ConfirmEnd { text, then } => Dialog::Confirm {
                text,
                ok: crate::end_workspace::ok_label(&then),
                then: Confirmed::Send(vec![then]),
            },
            OverviewDialog::Rename { tab, title } => Dialog::Rename { tab, text: title },
            OverviewDialog::QuitAll { text } => Dialog::Confirm {
                text,
                ok: "Quit and End Everything",
                then: Confirmed::QuitAll,
            },
            OverviewDialog::Reopen(session) => {
                self.run(Command::ReopenClosed(session));
                return;
            }
        };
        self.open_dialog(d);
    }
}
