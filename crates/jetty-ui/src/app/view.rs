//! Drawing: the menu bar, the "server stopped" banner, the tab bar, notices,
//! and the panes (geometry, resizes, grid preparation, paint callbacks,
//! separators and the focus border). Open activity panels are carved from
//! their panes here and drawn by `activity_view`. The scratch terminal is
//! drawn over them (see `scratch`), then the search bar (see `search`) or
//! select mode's hint (see `select_mode`), and the Overview last: a panel
//! over the whole window, chrome included, or all of the window under the
//! menu bar when it has no workspace (see `overview`).

use egui::{
    Color32, CornerRadius, EventFilter, Frame, Id, Margin, Sense, Stroke, StrokeKind, Ui, pos2,
    vec2,
};
use jetty_config::{TabPosition, WindowMode};
use jetty_core::grid_dims;
use jetty_protocol::{ClientMsg, MouseMode, PROTO_VERSION};
use jetty_render::pipeline::{RenderResources, TermCallback};
use std::cmp::Ordering;

use super::activity_view::{min_grid_width, panel_item};
use super::workspaces::{alone_in_tab, only_terminal};
use super::{ClientApp, Confirmed, Dialog, Link, NOTICE_TIME};
use crate::conn::ConnState;
use crate::menus::{Command, OverviewButton, menu_bar, pane_menu, scratch_menu};
use crate::panes::{GRAB, PANE_PAD, SCROLL_LANE, panel_split, separators};
use crate::scrollbar::THUMB_W;
use crate::tabs::{TabBarModel, tab_bar};
use crate::term_view::{grid_fit_delta, sel_range};
use crate::workspaces::workspace_switcher;

/// Window resizes tried for `--grid` before giving up.
const MAX_FIT_ATTEMPTS: u8 = 5;

/// The link as the banner sees it, so [`banner`] needs no socket.
enum LinkStatus<'a> {
    Connecting,
    Failed(&'a str),
    Conn(ConnState),
}

impl<'a> LinkStatus<'a> {
    fn of(link: &'a Link) -> Self {
        match link {
            Link::Connecting(_) => Self::Connecting,
            Link::Failed(e) => Self::Failed(e),
            Link::Live(c) => Self::Conn(c.state()),
        }
    }
}

/// The banner's button.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BannerAction {
    /// No button.
    None,
    /// "Restart": connect again, starting the server if needed.
    Reconnect,
    /// "Restart server": stop the older server and start this version's,
    /// once confirmed.
    RestartServer,
}

/// What the banner shows: its text and its button.
fn banner(link: &LinkStatus) -> Option<(String, BannerAction)> {
    match link {
        LinkStatus::Connecting | LinkStatus::Conn(ConnState::Connecting) => {
            Some(("Connecting to the Jetty server…".into(), BannerAction::None))
        }
        LinkStatus::Failed(text) => Some(((*text).to_owned(), BannerAction::Reconnect)),
        LinkStatus::Conn(ConnState::ServerGone) => {
            Some(("The Jetty server stopped.".into(), BannerAction::Reconnect))
        }
        LinkStatus::Conn(ConnState::Incompatible {
            server_version,
            server_proto,
        }) => Some(incompatible_banner(server_version, *server_proto)),
        LinkStatus::Conn(ConnState::Ready | ConnState::Closed) => None,
    }
}

/// The banner for a server speaking protocol `server_proto`: an older one
/// can be restarted from here; for a newer one this window must go.
fn incompatible_banner(server_version: &str, server_proto: u32) -> (String, BannerAction) {
    let ours = env!("CARGO_PKG_VERSION");
    let theirs = format!("version {server_version}, protocol {server_proto}");
    let this = format!("version {ours}, protocol {PROTO_VERSION}");
    match server_proto.cmp(&PROTO_VERSION) {
        Ordering::Less => (
            format!(
                "The running Jetty server ({theirs}) is older than this window ({this}). \
                 Restarting it ends every terminal in every workspace."
            ),
            BannerAction::RestartServer,
        ),
        Ordering::Greater => (
            format!(
                "This window ({this}) is older than the running server ({theirs}). Close it and \
                 start Jetty again."
            ),
            BannerAction::None,
        ),
        // A server of this protocol does not refuse this window; never offer
        // to stop it.
        Ordering::Equal => (
            format!("The running Jetty server ({theirs}) refused this window ({this})."),
            BannerAction::None,
        ),
    }
}

/// The confirmation "Restart server" shows.
pub(super) fn restart_server_dialog() -> Dialog {
    Dialog::Confirm {
        text: "Restarting the Jetty server ends every terminal in every workspace, including \
               detached ones."
            .to_owned(),
        ok: "Restart server",
        then: Confirmed::RestartServer,
    }
}

/// The banner's fill: a dark red, whatever the scheme.
const BANNER_FILL: Color32 = Color32::from_rgb(0x6b, 0x24, 0x24);

/// The "server stopped" banner's panel: its own fill, no separator line.
fn banner_panel() -> egui::Panel {
    egui::Panel::top("jetty-banner")
        .frame(
            Frame::new()
                .fill(BANNER_FILL)
                .inner_margin(Margin::symmetric(8, 4)),
        )
        .show_separator_line(false)
}

/// The banner button's look: white text on reds a step lighter than the
/// banner, whatever the scheme (the chrome's text and fills are made for
/// the chrome background, not for the banner's red).
fn banner_button_style(style: &mut egui::Style) {
    let w = &mut style.visuals.widgets;
    for (v, fill) in [
        (&mut w.inactive, Color32::from_rgb(0x8a, 0x34, 0x34)),
        (&mut w.hovered, Color32::from_rgb(0x9e, 0x3d, 0x3d)),
        (&mut w.active, Color32::from_rgb(0x7a, 0x2c, 0x2c)),
    ] {
        v.weak_bg_fill = fill;
        v.fg_stroke = Stroke::new(1.0, Color32::WHITE);
    }
}

/// The notice line's panel: the chrome's fill and no separator line.
fn notice_panel(colors: &crate::chrome::ChromeColors) -> egui::Panel {
    egui::Panel::bottom("jetty-notice")
        .frame(crate::chrome::bar_frame(colors))
        .show_separator_line(false)
}

/// The terminal area's focus widget: it holds keyboard focus (and the input
/// method) while no dialog is open.
pub(super) fn terminal_focus_id() -> Id {
    Id::unique("jetty-terminal-focus")
}

/// The notice line while resize mode is on.
const RESIZE_HINT: &str = "Resize panes: arrows (Shift: 5 cells); Enter or Esc to finish.";

impl ClientApp {
    /// The menu bar, the banner, the tab bar and the notice line.
    pub(super) fn chrome(&mut self, ui: &mut Ui) {
        let mut picked: Option<Command> = None;
        let menu_frame = crate::chrome::menu_frame(&self.chrome);
        egui::Panel::top("jetty-menu")
            .frame(menu_frame)
            .show_separator_line(false)
            .show(ui, |ui| {
                let cx = self.menu_context();
                let overview = OverviewButton {
                    count: self.needs_you,
                    open: self.overview.is_some(),
                    shown: cx.has_workspace,
                };
                picked = menu_bar(
                    ui,
                    &cx,
                    &self.menu.mode,
                    self.menu.highlight,
                    &self.chrome,
                    overview,
                );
            });
        if picked.is_some() {
            // Picked with the mouse from menu mode's drop-down.
            self.menu.leave();
        }

        if let Some((text, action)) = banner(&LinkStatus::of(&self.link)) {
            let mut clicked = false;
            banner_panel().show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.colored_label(Color32::WHITE, text);
                    let label = match action {
                        BannerAction::None => None,
                        BannerAction::Reconnect => Some("Restart"),
                        BannerAction::RestartServer => Some("Restart server"),
                    };
                    if let Some(label) = label {
                        clicked = ui
                            .scope(|ui| {
                                banner_button_style(ui.style_mut());
                                ui.button(label).clicked()
                            })
                            .inner;
                    }
                });
            });
            if clicked {
                match action {
                    BannerAction::None => {}
                    BannerAction::Reconnect => self.restart(),
                    BannerAction::RestartServer => self.dialog = Some(restart_server_dialog()),
                }
            }
        }

        if self.resize_mode.is_some() {
            notice_panel(&self.chrome).show(ui, |ui| {
                ui.label(RESIZE_HINT);
            });
        } else if let Some((text, at)) = &self.notice {
            let shown = at.elapsed();
            if shown < NOTICE_TIME {
                notice_panel(&self.chrome).show(ui, |ui| {
                    ui.label(text.as_str());
                });
                self.ctx
                    .request_repaint_after(NOTICE_TIME.saturating_sub(shown));
            } else {
                self.notice = None;
            }
        }

        // egui gives the first panel on an edge the outermost spot, so the
        // notice (above) stays lowest when the tab bar is at the bottom.
        if let Some(c) = self.tab_panel(ui) {
            picked = Some(c);
        }

        if let Some(c) = picked {
            self.run(c);
        }
    }

    /// The opacity actually drawn: a window opened opaque cannot show the desktop, so it stays
    /// at 1.0 whatever the setting says (D12).
    pub(super) fn window_opacity(&self) -> f32 {
        if self.transparent {
            self.settings.window.opacity
        } else {
            1.0
        }
    }

    /// The tab bar, at the top or bottom as set, with the workspace switcher
    /// left of it in switcher mode (wrapped rows stay to its right). Returns the command picked, if any.
    fn tab_panel(&mut self, ui: &mut Ui) -> Option<Command> {
        let ws = self.ws.as_ref()?;
        let tab_rects = &mut self.windows.tab_rects;
        let cache = &mut self.windows.tab_bar_cache;
        let entries = self.workspaces.switcher.as_slice();
        let switcher = self.settings.workspaces.window_mode == WindowMode::Switcher;
        let (a, terminals, geom) = (&self.activity, &self.statuses.terminals, &self.geom);
        let for_agents = self.settings.activity_panel.open_for_agents;
        let open = |t| a.open.is_open(t, terminals, &a.panels, for_agents);
        let panel_of = |t| panel_item(t, open(t), geom);
        let model = TabBarModel {
            tabs: &ws.tabs,
            decos: &self.tab_decos,
            active: usize::try_from(ws.active_tab).unwrap_or(usize::MAX),
            style: self.tab_style,
            profiles: &self.profiles.labels,
            shortcuts: &self.new_shortcuts,
            focused: self.focused,
            workspaces: entries,
            terminals: &self.statuses.terminals,
            panel: &panel_of,
            colors: &self.chrome,
        };
        let panel = match self.tab_position {
            TabPosition::Bottom => egui::Panel::bottom("jetty-tabs"),
            // Top, and any position added later until it is drawn.
            _ => egui::Panel::top("jetty-tabs"),
        };
        let bar = panel
            .frame(crate::chrome::bar_frame(&self.chrome))
            .show_separator_line(false)
            .show(ui, |ui| {
                let mut tabs = |ui: &mut Ui| tab_bar(ui, &model, cache, tab_rects).picked;
                if switcher {
                    ui.horizontal_top(|ui| {
                        let chosen = workspace_switcher(ui, entries, &ws.name, &self.chrome);
                        let from_tabs = ui.vertical(|ui| tabs(ui)).inner;
                        chosen.or(from_tabs)
                    })
                    .inner
                } else {
                    tabs(ui)
                }
            });
        self.tab_bar_drawn(bar.response.rect);
        bar.inner
    }

    /// The panes area.
    pub(super) fn central(&mut self, ui: &mut Ui, frame: &eframe::Frame) {
        // Premultiplied, like the grid's clear: the default background only (D12).
        let bg = crate::chrome::color32(self.settings.colors.background)
            .gamma_multiply(self.window_opacity());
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
        let overview = self.overview_layout(self.ctx.content_rect(), area);

        // Before the pane widgets, so the scratch terminal's (registered
        // last) takes the clicks where it covers a panel.
        let from_panel = self.draw_activity_panels(ui);
        let picked = self.pane_widgets(ui).or(from_panel);
        self.pointer(layer);
        self.update_selection_ranges();
        self.update_search_highlights();
        self.update_select_cursor();
        // After the geometry, the pointer and the cursor: they are this frame's.
        self.ime_output(ui, area);
        // Ending a preedit above put the program's cursor back over select mode's.
        self.update_select_cursor();

        {
            let mut renderer = rs.renderer.write();
            let Some(res) = renderer.callback_resources.get_mut::<RenderResources>() else {
                return;
            };
            for t in self.removed.drain(..) {
                res.remove(t);
                self.scroll_fades.remove(&t);
            }
            if let Some((_, grid)) = overview {
                self.prepare_overview(res, rs, grid);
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
        self.draw_tab_scrollbars(ui);
        // The scratch terminal covers the tab's bars under it; its own bar
        // comes after, over its fill.
        self.draw_scratch(ui);
        self.draw_scratch_scrollbars(ui);
        self.draw_search_bar(ui);
        self.draw_select_hint(ui);
        if let Some((rects, grid)) = overview {
            self.draw_overview(&rects, grid);
        }
        if let Some(c) = picked {
            self.run(c);
        }
    }

    /// Keeps keyboard focus on the terminal area so egui never moves focus
    /// with Tab, arrows or Escape (those keys belong to the terminal).
    pub(super) fn hold_keyboard_focus(&self, ui: &mut Ui, area: egui::Rect) {
        let id = terminal_focus_id();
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

    /// Applies color, font, emoji font, cursor style, opacity, ligature and scale changes to the
    /// renderer.
    fn apply_render_changes(&mut self, rs: &egui_wgpu::RenderState) {
        let changes = std::mem::take(&mut self.render_changes);
        if !changes.colors
            && !changes.font
            && !changes.emoji
            && !changes.cursor
            && !changes.opacity
            && !changes.ligatures
        {
            return;
        }
        let mut renderer = rs.renderer.write();
        let Some(res) = renderer.callback_resources.get_mut::<RenderResources>() else {
            return;
        };
        if changes.colors {
            res.shared.set_colors(&self.settings.colors);
        }
        if changes.emoji {
            res.shared.set_emoji_font(&self.settings.emoji_font);
        }
        if changes.cursor {
            res.shared.set_cursor_style(self.settings.cursor.style);
        }
        if changes.opacity {
            res.shared.set_opacity(self.window_opacity());
        }
        if changes.ligatures {
            res.shared.set_ligatures(self.settings.font.ligatures);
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
    pub(super) fn layout_geometry(&mut self, area: egui::Rect) {
        self.layout_tab(area);
        self.layout_scratch();
    }

    /// The active tab's pane, activity panel and separator rectangles. An
    /// open panel is carved from its pane first, so the grid rect (and the
    /// `Resize` that `pane_widgets` sends) is what is left for the terminal.
    fn layout_tab(&mut self, area: egui::Rect) {
        let g = &mut self.geom;
        g.area = area;
        g.panes.clear();
        g.panels.clear();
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
        let ap = &self.settings.activity_panel;
        let min_grid = min_grid_width(self.cell_px.0, self.ppp);
        for (t, r) in layout.rects(core) {
            let term: jetty_protocol::TerminalId = t.into();
            let pane = egui::Rect::from_min_size(pos2(r.x, r.y), vec2(r.w, r.h));
            let open = self.activity.open.is_open(
                term,
                &self.statuses.terminals,
                &self.activity.panels,
                ap.open_for_agents,
            );
            let (outer, panel) = if open {
                panel_split(pane, ap.side, ap.width_px, min_grid)
            } else {
                (pane, None)
            };
            g.panes.push((term, pane_grid_rect(outer, self.ppp), outer));
            if let Some(p) = panel {
                g.panels.push((term, p));
            }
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
                let panel = self.activity_panel_item(term);
                let styles = crate::chrome::menu_styles(ui.ctx(), &self.chrome);
                let menu = egui::Popup::context_menu(&resp).style(styles.popup.clone());
                menu.show(|ui| {
                    let c = if scratch == Some(term) {
                        scratch_menu(ui, term, has_selection)
                    } else {
                        let alone = self.ws.as_ref().is_some_and(|w| only_terminal(w, term));
                        let switcher = &self.workspaces.switcher;
                        let alone_in_tab = self.ws.as_ref().is_some_and(|w| alone_in_tab(w, term));
                        pane_menu(
                            ui,
                            term,
                            has_selection,
                            switcher,
                            alone,
                            alone_in_tab,
                            panel,
                            &styles,
                        )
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
                .and_then(|s| sel_range(s, &v.row_starts, v.grid.cols));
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
    inset_grid(outer, ppp, PANE_PAD)
}

/// The grid rect of a terminal pane: like [`grid_rect`], with the scrollbar
/// lane added to the right padding.
pub(super) fn pane_grid_rect(outer: egui::Rect, ppp: f32) -> egui::Rect {
    inset_grid(outer, ppp, PANE_PAD + SCROLL_LANE)
}

/// The scrollbar lane of a pane whose grid rect is `inner`: just right of the
/// grid, as tall as it.
pub(super) fn lane_rect(inner: egui::Rect) -> egui::Rect {
    egui::Rect::from_min_max(
        pos2(inner.right(), inner.top()),
        pos2(inner.right() + SCROLL_LANE, inner.bottom()),
    )
}

/// The scrollbar lane of a pane, clipped to its whole rect `outer` (on a tiny
/// pane the grid collapses and [`lane_rect`] would overhang it); `None` when
/// what is left is narrower than the thumb. Hit-testing and drawing both use
/// this, so they never disagree.
pub(super) fn pane_lane(inner: egui::Rect, outer: egui::Rect) -> Option<egui::Rect> {
    let lane = lane_rect(inner).intersect(outer);
    (lane.width() >= THUMB_W && lane.height() > 0.0).then_some(lane)
}

/// `outer` inset by `pad` on every side but the right, which takes `right`,
/// snapped to physical pixels.
fn inset_grid(outer: egui::Rect, ppp: f32, right: f32) -> egui::Rect {
    let snap = |v: f32| (v * ppp).round() / ppp;
    let min = pos2(snap(outer.min.x + PANE_PAD), snap(outer.min.y + PANE_PAD));
    let max = pos2(
        snap(outer.max.x - right).max(min.x),
        snap(outer.max.y - PANE_PAD).max(min.y),
    );
    egui::Rect::from_min_max(min, max)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_banner_button_reads_on_every_scheme() {
        use crate::chrome::{apply_style_to, chrome_colors, contrast32};
        for name in jetty_config::SCHEME_NAMES {
            let mut st = egui::Style::default();
            apply_style_to(
                &mut st,
                &chrome_colors(&jetty_config::scheme(name).unwrap()),
            );
            banner_button_style(&mut st);
            let w = &st.visuals.widgets;
            for (state, v) in [
                ("rest", w.inactive),
                ("hover", w.hovered),
                ("pressed", w.active),
            ] {
                // A transparent fill shows the banner's own.
                let fill = if v.weak_bg_fill.a() == 0 {
                    BANNER_FILL
                } else {
                    v.weak_bg_fill
                };
                let r = contrast32(v.fg_stroke.color, fill);
                assert!(r >= 4.5, "{name}: banner button text at {state} is {r:.2}");
            }
        }
    }

    /// The line segments a panel drew in one headless frame.
    fn panel_lines(panel: impl FnOnce() -> egui::Panel) -> usize {
        let ctx = egui::Context::default();
        let mut panel = Some(panel);
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            if let Some(p) = panel.take() {
                p().show(ui, |ui| ui.label("notice"));
            }
        });
        out.textures_delta.clear();
        out.shapes
            .iter()
            .filter(|cs| matches!(cs.shape, egui::Shape::LineSegment { .. }))
            .count()
    }

    #[test]
    fn the_banner_and_notice_draw_no_separator_line() {
        let colors = crate::chrome::chrome_colors(&jetty_config::ColorScheme::default());
        assert_eq!(panel_lines(banner_panel), 0, "banner");
        assert_eq!(panel_lines(|| notice_panel(&colors)), 0, "notice");
    }

    fn incompatible(server_proto: u32) -> LinkStatus<'static> {
        LinkStatus::Conn(ConnState::Incompatible {
            server_version: "0.0.9".into(),
            server_proto,
        })
    }

    #[test]
    fn pane_grid_rect_leaves_the_lane() {
        let outer = egui::Rect::from_min_size(pos2(10.0, 20.0), egui::vec2(400.0, 300.0));
        let g = pane_grid_rect(outer, 1.0);
        assert_eq!(
            g,
            egui::Rect::from_min_max(pos2(14.0, 24.0), pos2(398.0, 316.0))
        );
        let l = lane_rect(g);
        assert_eq!(l.min.x, 398.0);
        assert_eq!(l.max.x, 406.0);
        assert_eq!((l.min.y, l.max.y), (g.min.y, g.max.y));
        let g = pane_grid_rect(outer, 1.5);
        for v in [g.min.x, g.min.y, g.max.x, g.max.y] {
            let px = v * 1.5;
            assert!((px - px.round()).abs() < 1e-3, "{v} is not on a pixel");
        }
    }

    #[test]
    fn lane_is_clipped_to_the_pane() {
        let outer = egui::Rect::from_min_size(pos2(10.0, 20.0), egui::vec2(400.0, 300.0));
        let inner = pane_grid_rect(outer, 1.0);
        assert_eq!(pane_lane(inner, outer), Some(lane_rect(inner)));
        // 12 pt wide: the grid collapses at x = 14 and the lane still fits.
        let narrow = egui::Rect::from_min_size(pos2(10.0, 20.0), egui::vec2(12.0, 300.0));
        let lane = pane_lane(pane_grid_rect(narrow, 1.0), narrow).expect("a lane");
        assert_eq!((lane.min.x, lane.max.x), (14.0, 22.0));
        // 10 pt wide: the lane would overhang; clipped, the thumb still fits.
        let tiny = egui::Rect::from_min_size(pos2(10.0, 20.0), egui::vec2(10.0, 300.0));
        let lane = pane_lane(pane_grid_rect(tiny, 1.0), tiny).expect("a lane");
        assert_eq!((lane.min.x, lane.max.x), (14.0, 20.0));
        // 9 pt wide: 5 pt is left, narrower than the thumb.
        let tinier = egui::Rect::from_min_size(pos2(10.0, 20.0), egui::vec2(9.0, 300.0));
        assert_eq!(pane_lane(pane_grid_rect(tinier, 1.0), tinier), None);
    }

    #[test]
    fn banner_offers_restart_only_for_an_older_server() {
        let (text, action) = banner(&incompatible(PROTO_VERSION - 1)).expect("banner");
        assert_eq!(action, BannerAction::RestartServer);
        assert_eq!(
            text,
            format!(
                "The running Jetty server (version 0.0.9, protocol {}) is older than this window \
                 (version {}, protocol {PROTO_VERSION}). Restarting it ends every terminal in \
                 every workspace.",
                PROTO_VERSION - 1,
                env!("CARGO_PKG_VERSION"),
            )
        );
        assert!(text.ends_with("Restarting it ends every terminal in every workspace."));

        let (text, action) = banner(&incompatible(PROTO_VERSION + 1)).expect("banner");
        assert_eq!(action, BannerAction::None);
        assert_eq!(
            text,
            format!(
                "This window (version {}, protocol {PROTO_VERSION}) is older than the running \
                 server (version 0.0.9, protocol {}). Close it and start Jetty again.",
                env!("CARGO_PKG_VERSION"),
                PROTO_VERSION + 1,
            )
        );

        // The other states keep their actions.
        assert_eq!(
            banner(&LinkStatus::Conn(ConnState::ServerGone)).map(|b| b.1),
            Some(BannerAction::Reconnect)
        );
        assert_eq!(
            banner(&LinkStatus::Failed("x")),
            Some(("x".to_owned(), BannerAction::Reconnect))
        );
        assert_eq!(
            banner(&LinkStatus::Connecting).map(|b| b.1),
            Some(BannerAction::None)
        );
        assert_eq!(banner(&LinkStatus::Conn(ConnState::Ready)), None);
    }
}
