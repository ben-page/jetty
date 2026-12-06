//! Drawing: the menu bar, the "server stopped" banner, the tab bar, notices,
//! and the panes (geometry, resizes, grid preparation, paint callbacks,
//! separators and the focus border). The scratch terminal is drawn last, over
//! them (see `scratch`).

use egui::{
    Color32, CornerRadius, EventFilter, Frame, Id, Margin, Sense, Stroke, StrokeKind, Ui, pos2,
    vec2,
};
use jetty_config::Rgb;
use jetty_core::grid_dims;
use jetty_protocol::{ClientMsg, MouseMode};
use jetty_render::pipeline::{RenderResources, TermCallback};

use super::{ClientApp, Link, NOTICE_TIME};
use crate::conn::ConnState;
use crate::menus::{Command, MenuContext, menu_bar, pane_menu, scratch_menu};
use crate::panes::{GRAB, PANE_PAD, separators};
use crate::tabs::tab_bar;
use crate::term_view::{grid_fit_delta, sel_range};

/// Window resizes tried for `--grid` before giving up.
const MAX_FIT_ATTEMPTS: u8 = 5;

/// What the banner shows: text, and whether Restart is offered.
fn banner(link: &Link) -> Option<(String, bool)> {
    match link {
        Link::Connecting(_) => Some(("Connecting to the Jetty server…".into(), false)),
        Link::Failed(e) => Some((format!("Could not reach the Jetty server: {e}"), true)),
        Link::Live(c) => match c.state() {
            ConnState::Connecting => Some(("Connecting to the Jetty server…".into(), false)),
            ConnState::ServerGone => Some(("The Jetty server stopped.".into(), true)),
            ConnState::Incompatible { server_version } => Some((
                format!(
                    "The running Jetty server (version {server_version}) does not match this \
                     client (version {}). Quit the old server and restart.",
                    env!("CARGO_PKG_VERSION")
                ),
                false,
            )),
            _ => None,
        },
    }
}

pub(super) fn color(c: Rgb) -> Color32 {
    Color32::from_rgb(c.0, c.1, c.2)
}

/// The notice line while resize mode is on.
const RESIZE_HINT: &str = "Resize panes: arrows (Shift: 5 cells); Enter or Esc to finish.";

impl ClientApp {
    /// The menu bar, the banner, the tab bar and the notice line.
    pub(super) fn chrome(&mut self, ui: &mut Ui) {
        let mut picked: Option<Command> = None;
        let ws = self.ws.as_ref();
        egui::Panel::top("jetty-menu").show(ui, |ui| {
            let cx = MenuContext {
                focused: self.focused,
                key_target: self.key_target(),
                closed: &self.closed,
                tab_style: self.tab_style,
                has_selection: self.selection.is_some(),
                active_tab: ws.and_then(|w| usize::try_from(w.active_tab).ok()),
                tab_count: ws.map_or(0, |w| w.tabs.len()),
                has_scratch: ws.is_some_and(|w| w.scratch.is_some()),
                bindings: &self.bindings,
            };
            picked = menu_bar(ui, &cx);
        });

        if let Some((text, offer_restart)) = banner(&self.link) {
            let mut restart = false;
            egui::Panel::top("jetty-banner")
                .frame(
                    Frame::new()
                        .fill(Color32::from_rgb(0x6b, 0x24, 0x24))
                        .inner_margin(Margin::symmetric(8, 4)),
                )
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.colored_label(Color32::WHITE, text);
                        if offer_restart && ui.button("Restart").clicked() {
                            restart = true;
                        }
                    });
                });
            if restart {
                self.restart();
            }
        }

        if let Some(ws) = &self.ws {
            let active = usize::try_from(ws.active_tab).unwrap_or(usize::MAX);
            let tab_rects = &mut self.windows.tab_rects;
            let bar = egui::Panel::top("jetty-tabs").show(ui, |ui| {
                ui.add_space(2.0);
                let r = tab_bar(ui, &ws.tabs, active, self.tab_style, tab_rects);
                ui.add_space(2.0);
                r
            });
            if bar.inner.picked.is_some() {
                picked = bar.inner.picked;
            }
            self.tab_bar_drawn(bar.response.rect);
        }

        if self.resize_mode.is_some() {
            egui::Panel::bottom("jetty-notice").show(ui, |ui| {
                ui.label(RESIZE_HINT);
            });
        } else if let Some((text, at)) = &self.notice {
            let shown = at.elapsed();
            if shown < NOTICE_TIME {
                egui::Panel::bottom("jetty-notice").show(ui, |ui| {
                    ui.label(text.as_str());
                });
                self.ctx
                    .request_repaint_after(NOTICE_TIME.saturating_sub(shown));
            } else {
                self.notice = None;
            }
        }

        if let Some(c) = picked {
            self.run(c);
        }
    }

    /// The panes area.
    pub(super) fn central(&mut self, ui: &mut Ui, frame: &eframe::Frame) {
        let bg = color(self.settings.colors.background);
        egui::CentralPanel::default()
            .frame(Frame::NONE.fill(bg))
            .show(ui, |ui| self.panes(ui, frame));
    }

    fn panes(&mut self, ui: &mut Ui, frame: &eframe::Frame) {
        let area = ui.max_rect();
        let layer = ui.layer_id();
        self.hold_keyboard_focus(ui, area);

        let ppp = self.ctx.pixels_per_point();
        if (ppp - self.ppp).abs() > f32::EPSILON {
            self.ppp = ppp;
            self.render_changes.font = true;
        }
        let Some(rs) = frame.wgpu_render_state() else {
            return;
        };
        self.apply_render_changes(rs);
        if !self.geom.valid || self.geom.area != area {
            self.layout_geometry(area);
        }
        self.fit_grid();

        let picked = self.pane_widgets(ui);
        self.pointer(layer);
        self.update_selection_ranges();

        {
            let mut renderer = rs.renderer.write();
            let Some(res) = renderer.callback_resources.get_mut::<RenderResources>() else {
                return;
            };
            for t in self.removed.drain(..) {
                res.remove(t);
            }
            for (term, inner, _) in &self.geom.panes {
                if let Some(v) = self.terms.get_mut(term) {
                    let px = [inner.width() * ppp, inner.height() * ppp];
                    res.prepare(*term, &rs.device, &rs.queue, &mut v.grid, px);
                }
            }
        }
        for (term, inner, _) in self.geom.tab_panes() {
            if self.terms.contains_key(term) {
                ui.painter().add(egui_wgpu::Callback::new_paint_callback(
                    *inner,
                    TermCallback { term: *term },
                ));
            }
        }
        self.draw_lines(ui);
        self.draw_scratch(ui);
        if let Some(c) = picked {
            self.run(c);
        }
    }

    /// Keeps keyboard focus on the terminal area so egui never moves focus
    /// with Tab, arrows or Escape (those keys belong to the terminal).
    fn hold_keyboard_focus(&self, ui: &mut Ui, area: egui::Rect) {
        let id = Id::unique("jetty-terminal-focus");
        let resp = ui.interact(area, id, Sense::focusable_noninteractive());
        if self.dialog.is_some() {
            return;
        }
        if !resp.has_focus() {
            resp.request_focus();
        }
        ui.memory_mut(|m| {
            m.set_focus_lock_filter(
                id,
                EventFilter {
                    tab: true,
                    horizontal_arrows: true,
                    vertical_arrows: true,
                    escape: true,
                },
            );
        });
    }

    /// Applies color, font and scale changes to the renderer.
    fn apply_render_changes(&mut self, rs: &egui_wgpu::RenderState) {
        let changes = std::mem::take(&mut self.render_changes);
        if !changes.colors && !changes.font {
            return;
        }
        let mut renderer = rs.renderer.write();
        let Some(res) = renderer.callback_resources.get_mut::<RenderResources>() else {
            return;
        };
        if changes.colors {
            res.shared.set_colors(&self.settings.colors);
        }
        if changes.font {
            let mut font = self.settings.font.clone();
            font.size_px = self.font_px;
            res.shared.set_font(&font, self.ppp);
            self.cell_px = res.shared.cell_size();
            self.geom.valid = false;
        }
    }

    /// For `--grid`: resizes the window until its single pane holds the
    /// requested grid, then stops (the user may resize freely afterwards).
    /// The chrome (menu bar, tab bar, padding) needs no arithmetic here: the
    /// pane's measured size tells how far off the window is.
    fn fit_grid(&mut self) {
        let [(_, inner, _)] = self.geom.tab_panes() else {
            return;
        };
        let Some(fit) = &mut self.grid_fit else {
            return;
        };
        let ppp = self.ppp;
        let window = self.ctx.viewport_rect().size();
        let grid_px = (inner.width() * ppp, inner.height() * ppp);
        match grid_fit_delta(fit.target, grid_px, self.cell_px) {
            None => {
                tracing::info!(
                    cols = fit.target.0,
                    rows = fit.target.1,
                    "window fits the grid"
                );
                self.grid_fit = None;
            }
            // The last resize has not been applied yet.
            Some(_) if fit.asked_at == Some(window) => {}
            Some(_) if fit.attempts >= MAX_FIT_ATTEMPTS => {
                tracing::warn!("the window manager did not allow the --grid size");
                self.grid_fit = None;
            }
            Some((dx, dy)) => {
                fit.attempts += 1;
                fit.asked_at = Some(window);
                let size = window + vec2(dx / ppp, dy / ppp);
                self.ctx
                    .send_viewport_cmd(egui::ViewportCommand::InnerSize(size));
            }
        }
    }

    /// Recomputes pane, separator and scratch terminal rectangles for `area`.
    fn layout_geometry(&mut self, area: egui::Rect) {
        self.layout_tab(area);
        self.layout_scratch();
    }

    /// The active tab's pane and separator rectangles.
    fn layout_tab(&mut self, area: egui::Rect) {
        let g = &mut self.geom;
        g.area = area;
        g.panes.clear();
        g.seps.clear();
        g.valid = true;
        let Some(layout) = &self.active_layout else {
            return;
        };
        let core = jetty_core::Rect {
            x: area.left(),
            y: area.top(),
            w: area.width(),
            h: area.height(),
        };
        for (t, r) in layout.rects(core) {
            let outer = egui::Rect::from_min_size(pos2(r.x, r.y), vec2(r.w, r.h));
            g.panes.push((t.into(), grid_rect(outer, self.ppp), outer));
        }
        if let Some(ws) = &self.ws {
            let active = usize::try_from(ws.active_tab).unwrap_or(usize::MAX);
            if let Some(tab) = ws.tabs.get(active) {
                g.seps = separators(&tab.layout, core);
            }
        }
    }

    /// Sends resizes for panes whose grid size changed and attaches the pane
    /// menus (the scratch terminal's last, so it is on top). Returns a
    /// command picked from a menu.
    fn pane_widgets(&mut self, ui: &mut Ui) -> Option<Command> {
        let mut picked = None;
        let shift = ui.input(|i| i.modifiers.shift);
        let scratch = self.geom.scratch_pane().map(|(t, _, _)| *t);
        for i in 0..self.geom.panes.len() {
            let (term, inner, outer) = self.geom.panes[i];
            let px = jetty_core::Rect {
                x: 0.0,
                y: 0.0,
                w: inner.width() * self.ppp,
                h: inner.height() * self.ppp,
            };
            let (cols, rows) = grid_dims(px, self.cell_px.0, self.cell_px.1);
            if self.resizes.changed(term, (cols, rows)) {
                self.send(ClientMsg::Resize { term, cols, rows });
            }
            let resp = ui.interact(outer, Id::unique(("jetty-pane", term.0)), Sense::CLICK);
            let reporting = self
                .terms
                .get(&term)
                .is_some_and(|v| v.modes.mouse != MouseMode::Off);
            if !reporting || shift || resp.context_menu_opened() {
                let has_selection = self.selection.is_some();
                resp.context_menu(|ui| {
                    let c = if scratch == Some(term) {
                        scratch_menu(ui, term, has_selection)
                    } else {
                        pane_menu(ui, term, has_selection)
                    };
                    if c.is_some() {
                        picked = c;
                    }
                });
            }
        }
        picked
    }

    /// Shows the selection in its terminal's grid; clears it elsewhere.
    fn update_selection_ranges(&mut self) {
        for (t, v) in &mut self.terms {
            v.grid.selection = self
                .selection
                .as_ref()
                .filter(|s| s.term == *t)
                .and_then(|s| sel_range(s, v.top_line(), v.grid.cols, v.grid.rows));
        }
    }

    /// The 1 px separators and the focused pane's border (none while the
    /// scratch terminal has the keyboard).
    fn draw_lines(&self, ui: &Ui) {
        let painter = ui.painter();
        let line = Stroke::new(1.0, ui.visuals().widgets.noninteractive.bg_stroke.color);
        for s in &self.geom.seps {
            let (a, b) = match s.dir {
                jetty_core::SplitDir::Right => {
                    let x = s.grab.x + GRAB / 2.0;
                    (pos2(x, s.grab.y), pos2(x, s.grab.y + s.grab.h))
                }
                jetty_core::SplitDir::Down => {
                    let y = s.grab.y + GRAB / 2.0;
                    (pos2(s.grab.x, y), pos2(s.grab.x + s.grab.w, y))
                }
            };
            painter.line_segment([a, b], line);
        }
        let panes = self.geom.tab_panes();
        let keys = self.key_target();
        if panes.len() > 1
            && let Some((_, _, outer)) = panes.iter().find(|(t, _, _)| Some(*t) == keys)
        {
            let accent = ui.visuals().selection.bg_fill.gamma_multiply(0.8);
            painter.rect_stroke(
                outer.shrink(1.0),
                CornerRadius::ZERO,
                Stroke::new(1.0, accent),
                StrokeKind::Inside,
            );
        }
    }
}

/// The grid rect of a pane whose whole rect is `outer`: inset by the pane
/// padding and snapped to physical pixels.
pub(super) fn grid_rect(outer: egui::Rect, ppp: f32) -> egui::Rect {
    let snap = |v: f32| (v * ppp).round() / ppp;
    let pad = outer.shrink(PANE_PAD);
    let min = pos2(snap(pad.min.x), snap(pad.min.y));
    let max = pos2(snap(pad.max.x).max(min.x), snap(pad.max.y).max(min.y));
    egui::Rect::from_min_max(min, max)
}
