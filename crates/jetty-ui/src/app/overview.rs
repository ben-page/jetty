//! The Overview overlay in the window: opening, closing and toggling it,
//! feeding it server messages and keys, preparing and drawing it over the
//! pane area, and carrying out what it asks for. The overlay never changes
//! pane geometry, so nothing here sends `Resize`, `Scroll` or `Mouse`.

use egui::Rect;
use jetty_core::grid_dims;
use jetty_protocol::{
    AttachTo, ClientMsg, Modes, OverviewRequest, OverviewView, TermUpdate, TerminalId,
};
use jetty_render::pipeline::RenderResources;

use super::commands::shows_in_tab;
use super::view::{color, grid_rect};
use super::{ClientApp, Confirmed, Dialog};
use crate::menus::Command;
use crate::overview::dialogs::OverviewDialog;
use crate::overview::frame::{self, OverlayRects};
use crate::overview::overlay::{Effect, OverviewState};
use crate::overview::preview::preview_key;

impl ClientApp {
    /// Opens the overlay for `request`; already open, a Quit and End
    /// Everything request raises its list there.
    pub(super) fn open_overview(&mut self, request: OverviewRequest) {
        if let Some(ov) = &mut self.overview {
            ov.request(request);
        } else {
            self.overview = Some(OverviewState::new(request, self.key_target()));
        }
        self.refresh_overview();
        self.ctx.request_repaint();
    }

    /// Closes the overlay: the subscription and the preview stop, and the
    /// preview's GPU state goes.
    pub(super) fn close_overview(&mut self) {
        if self.overview.take().is_none() {
            return;
        }
        for m in OverviewState::closing() {
            self.send(m);
        }
        self.removed.push(preview_key());
        self.ctx.request_repaint();
    }

    /// The Overview's shortcut (`Action::OpenOverview`): open or close.
    pub(super) fn toggle_overview(&mut self) {
        if self.overview.is_some() {
            self.close_overview();
        } else {
            self.open_overview(OverviewRequest::Show);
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
    fn in_workspace(&self, term: TerminalId) -> bool {
        self.ws.as_ref().is_some_and(|ws| {
            shows_in_tab(ws, term) || ws.scratch.as_ref().is_some_and(|s| s.term == term)
        })
    }

    /// Takes a screen update meant for the preview (R16): the streamed
    /// terminal outside this window's workspace. Returns whether it did; the
    /// caller still acknowledges it.
    pub(super) fn overview_takes(&mut self, u: &TermUpdate) -> bool {
        let streamed = self.overview.as_ref().is_some_and(|ov| ov.streams(u.term));
        if !streamed || self.in_workspace(u.term) {
            return false;
        }
        if let Some(ov) = &mut self.overview {
            ov.apply_preview(u);
        }
        true
    }

    /// The workspace view changed: rebuild the rows, and keep the screen of a
    /// streamed terminal that just joined this workspace (its updates now go
    /// to the window's own copy).
    pub(super) fn overview_workspace_changed(&mut self) {
        let Some(t) = self.overview.as_ref().map(OverviewState::streamed) else {
            return;
        };
        let joined = t.filter(|t| self.in_workspace(*t));
        let Some(ov) = &mut self.overview else { return };
        ov.invalidate();
        if let Some(t) = joined
            && let Some(v) = ov.preview_view.take()
        {
            self.terms.entry(t).or_insert(v);
        }
    }

    /// Rebuilds the rows if their inputs changed and carries out what that
    /// asks for (a new `Preview`, a waiting dialog). Cheap when nothing
    /// changed; runs every `logic`.
    pub(super) fn refresh_overview(&mut self) {
        let mine = self.ws.as_ref().map(|w| w.id);
        let Some(ov) = &mut self.overview else { return };
        ov.refresh(&self.closed, mine);
        self.overview_effects();
    }

    /// `MarkSeen` for the previewed terminal while the window has focus; the
    /// panes under the overlay are not in view.
    pub(super) fn overview_seen(&mut self, window_focused: bool) {
        let Some(ov) = &mut self.overview else { return };
        for m in ov.seen(window_focused) {
            self.send(m);
        }
    }

    /// The previewed terminal's modes, for encoding keys typed into it.
    fn preview_modes(&self) -> Modes {
        let Some(ov) = &self.overview else {
            return Modes::default();
        };
        ov.preview
            .and_then(|t| self.terms.get(&t))
            .or(ov.preview_view.as_ref())
            .map_or_default(|v| v.modes)
    }

    /// Gives this frame's events to the overlay (menu mode first). Stops
    /// when the overlay closes or a dialog opens.
    pub(super) fn overview_keys(&mut self) {
        let events = std::mem::take(&mut self.events);
        let has_workspace = self.ws.is_some();
        for ev in &events {
            if self.overview.is_none() || self.dialog.is_some() {
                break;
            }
            if self.menu_mode_event(ev) {
                continue;
            }
            let modes = self.preview_modes();
            if let Some(ov) = &mut self.overview {
                ov.key(ev, &self.bindings, modes, has_workspace);
            }
            self.overview_effects();
        }
        self.events = events;
    }

    /// The overlay's layout and the preview's grid rect (snapped like a
    /// pane's), for the pane area `area`.
    pub(super) fn overview_layout(&self, area: Rect) -> Option<(OverlayRects, Rect)> {
        self.overview.as_ref()?;
        let rects = frame::layout(area);
        Some((rects, grid_rect(rects.preview, self.ppp)))
    }

    /// Copies the part of the previewed grid that fits `grid` and prepares
    /// it for drawing (under its own renderer key).
    pub(super) fn prepare_overview(
        &mut self,
        res: &mut RenderResources,
        rs: &egui_wgpu::RenderState,
        grid: Rect,
    ) {
        let Some(ov) = &mut self.overview else { return };
        let Some(term) = ov.preview else { return };
        let src = match self.terms.get(&term) {
            Some(v) => &v.grid,
            None => match &ov.preview_view {
                Some(v) => &v.grid,
                None => return,
            },
        };
        let px = [grid.width() * self.ppp, grid.height() * self.ppp];
        let core = jetty_core::Rect {
            x: 0.0,
            y: 0.0,
            w: px[0],
            h: px[1],
        };
        let fit = grid_dims(core, self.cell_px.0, self.cell_px.1);
        ov.shown.sync(term, src, fit);
        res.prepare(preview_key(), &rs.device, &rs.queue, &mut ov.shown.grid, px);
    }

    /// Draws the overlay over the pane area and carries out what the
    /// pointer asked for.
    pub(super) fn draw_overview(&mut self, rects: &OverlayRects, grid: Rect) {
        let has_workspace = self.ws.is_some();
        let bg = color(self.settings.colors.background).gamma_multiply(self.window_opacity());
        let has_screen = self.overview.as_ref().is_some_and(|ov| {
            ov.preview
                .is_some_and(|t| self.terms.contains_key(&t) || ov.preview_view.is_some())
        });
        let Some(ov) = &mut self.overview else { return };
        frame::draw(
            &self.ctx,
            ov,
            rects,
            has_screen.then_some(grid),
            bg,
            has_workspace,
        );
        self.overview_effects();
    }

    /// Carries out the overlay's effects, then shows its dialog when no
    /// other dialog is open.
    fn overview_effects(&mut self) {
        let effects = self
            .overview
            .as_mut()
            .map_or_else(Vec::new, OverviewState::take_effects);
        for e in effects {
            match e {
                Effect::Send(m) => self.send(m),
                Effect::Close => self.close_overview(),
                Effect::RunAction(a) => self.run_action(a),
                Effect::RequestPaste => self
                    .ctx
                    .send_viewport_cmd(egui::ViewportCommand::RequestPaste),
                Effect::Notice(text) => self.show_notice(text),
                Effect::Reveal(term) => self.reveal_with_token(term),
                Effect::AttachHere(to) => self.attach_here(to),
                Effect::Launch(target) => {
                    self.windows.queue(target);
                    self.ctx.request_repaint();
                }
                Effect::CloseWindow => self.close_empty_window(),
            }
        }
        self.show_overview_dialog();
    }

    /// Shows the overlay's dialog as one of the window's own (so the rename,
    /// confirmation and re-run dialogs are the existing ones).
    fn show_overview_dialog(&mut self) {
        if self.dialog.is_some() {
            return;
        }
        let Some(d) = self.overview.as_mut().and_then(|ov| ov.dialog.take()) else {
            return;
        };
        self.dialog = match d {
            OverviewDialog::ConfirmEnd { text, then } => Some(Dialog::Confirm {
                text,
                ok: "End",
                then: Confirmed::Send(vec![then]),
            }),
            OverviewDialog::Rename { tab, title } => Some(Dialog::Rename { tab, text: title }),
            OverviewDialog::QuitAll { text } => Some(Dialog::Confirm {
                text,
                ok: "Quit and End Everything",
                then: Confirmed::QuitAll,
            }),
            OverviewDialog::Reopen(session) => {
                self.run(Command::ReopenClosed(session));
                return;
            }
        };
    }

    /// Raises the window showing `term`. Task 15 fills this in: an activation
    /// token first (`RevealWithToken`); until then the server raises it
    /// without one.
    fn reveal_with_token(&mut self, term: TerminalId) {
        self.send(ClientMsg::Reveal {
            term,
            activation_token: None,
        });
    }

    /// A window with no workspace attaches `to`. Task 15 fills this in
    /// (`AttachWorkspace`); no such window exists before it.
    #[allow(clippy::unused_self, clippy::needless_pass_by_value)] // Task 15 uses both.
    fn attach_here(&mut self, to: AttachTo) {
        tracing::debug!(?to, "attach here needs a window without a workspace");
    }

    /// Closes a window with no workspace after its choice is sent. Task 15
    /// fills this in; no such window exists before it.
    #[allow(clippy::unused_self)] // Task 15 uses `self`.
    fn close_empty_window(&mut self) {
        tracing::debug!("close window needs a window without a workspace");
    }
}
