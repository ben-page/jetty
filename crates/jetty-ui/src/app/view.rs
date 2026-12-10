//! Drawing: the menu bar, the "server stopped" banner, the tab bar, notices,
//! and the panes (geometry, resizes, grid preparation, which pane the
//! renderer dims, paint callbacks and separators). Open activity panels are carved from
//! their panes here and drawn by `activity_view`. The scratch terminal is
//! drawn over them (see `scratch`), then the search bar (see `search`) or
//! select mode's hint (see `select_mode`), and the Overview last: a panel
//! over the whole window, chrome included, or all of the window under the
//! menu bar when it has no workspace (see `overview`).

use egui::{
    Align, Color32, EventFilter, Frame, Id, Layout, Margin, RichText, Sense, Stroke, Ui, pos2, vec2,
};
use jetty_config::TabPosition;
use jetty_core::grid_dims;
use jetty_protocol::{ClientMsg, MouseMode};
use jetty_render::{PaneFocus, RenderResources, TermCallback, ViewKey};

use super::activity_view::{min_grid_width, panel_item};
use super::banner::BannerAction;
use super::workspaces::{alone_in_tab, only_terminal};
use super::{ClientApp, Confirmed, Dialog};
use crate::menus::{Command, OverviewButton, menu_bar, pane_menu, scratch_menu};
use crate::panes::{GRAB, PANE_PAD, SCROLL_LANE, panel_split, separators};
use crate::scrollbar::THUMB_W;
use crate::tabs::{TabBarModel, tab_bar};
use crate::term_view::{grid_fit_delta, sel_range};
use crate::workspaces::workspace_switcher;

/// Window resizes tried for `--grid` before giving up.
const MAX_FIT_ATTEMPTS: u8 = 5;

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

/// The terminal area's focus widget: it holds keyboard focus (and the input
/// method) while no dialog is open.
pub(super) fn terminal_focus_id() -> Id {
    Id::unique("jetty-terminal-focus")
}

impl ClientApp {
    /// The menu bar, the banner and the tab bar.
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

        if let Some((text, action)) = self.current_banner() {
            let mut clicked = false;
            let mut later = false;
            // The buttons are laid out first, from the right edge, so they
            // stay in the window; the text wraps in the width they leave.
            banner_panel().show(ui, |ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.scope(|ui| {
                        banner_button_style(ui.style_mut());
                        match action {
                            BannerAction::None => {}
                            BannerAction::Reconnect => clicked = ui.button("Restart").clicked(),
                            BannerAction::RestartNowOrLater { .. } => {
                                later = ui.button("Later").clicked();
                                clicked = ui.button("Restart Now…").clicked();
                            }
                        }
                    });
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        ui.add(egui::Label::new(RichText::new(text).color(Color32::WHITE)).wrap());
                    });
                });
            });
            match action {
                BannerAction::Reconnect if clicked => self.restart(),
                BannerAction::RestartNowOrLater { closes_window } => {
                    if clicked {
                        self.ask_restart_server();
                    } else if later {
                        self.later(closes_window);
                    }
                }
                _ => {}
            }
        }

        if let Some(c) = self.tab_panel(ui) {
            picked = Some(c);
        }

        if let Some(c) = picked {
            self.run(c);
        }
    }

    /// Titles the window after the shown workspace (`"<name> | Jetty"`),
    /// sending the title only when the name changes.
    pub(super) fn sync_title(&mut self) {
        if let Some(title) = self.title.update(self.ws.as_ref().map(|w| w.name.as_str())) {
            self.ctx
                .send_viewport_cmd(egui::ViewportCommand::Title(title));
        }
    }

    /// The opacity actually drawn: a window opened opaque cannot show the desktop, so it stays
    /// at 1.0 whatever the setting says.
    pub(super) fn window_opacity(&self) -> f32 {
        if self.transparent {
            self.settings.window.opacity
        } else {
            1.0
        }
    }

    /// The tab bar, at the top or bottom as set, with the workspace switcher
    /// left of it in switcher and single window mode (wrapped rows stay to
    /// its right). Returns the command picked, if any.
    fn tab_panel(&mut self, ui: &mut Ui) -> Option<Command> {
        let ws = self.ws.as_ref()?;
        let tab_rects = &mut self.windows.tab_rects;
        let cache = &mut self.windows.tab_bar_cache;
        let entries = self.workspaces.switcher.as_slice();
        let switcher = self.settings.workspaces.window_mode.switches();
        let (a, terminals, geom) = (&self.activity, &self.statuses.terminals, &self.geom);
        let for_agents = self.settings.activity_panel.open_for_agents;
        let open = |t| a.open.is_open(t, terminals, &a.panels, for_agents);
        let panel_of = |t| panel_item(t, open(t), geom);
        let frame = crate::chrome::bar_frame(&self.chrome);
        // The whole bar, its frame included, takes at most a third of the
        // window's height: the panes always keep some.
        let max_height = ui.ctx().content_rect().height() / 3.0 - frame.total_margin().sum().y;
        let model = TabBarModel {
            tabs: &ws.tabs,
            decos: &self.tab_decos,
            active: usize::try_from(ws.active_tab).unwrap_or(usize::MAX),
            style: self.tab_style,
            max_height,
            profiles: &self.profiles.labels,
            shortcuts: &self.new_shortcuts,
            focused: self.focused,
            workspaces: entries,
            terminals: &self.statuses.terminals,
            panel: &panel_of,
            colors: &self.chrome,
            window_mode: self.settings.workspaces.window_mode,
        };
        let panel = match self.tab_position {
            TabPosition::Bottom => egui::Panel::bottom("jetty-tabs"),
            // Top, and any position added later until it is drawn.
            _ => egui::Panel::top("jetty-tabs"),
        };
        let bar = panel
            .frame(frame)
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
        // Premultiplied, like the grid's clear: the default background only.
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
        // Before the pane pass, which leaves a held terminal alone and sends
        // the pane's size for one just let go. `test_support::window_frame`
        // copies this order.
        self.sync_preview_hold(overview.map(|(_, grid)| grid));

        // Before the pane widgets, so the scratch terminal's (registered
        // last) takes the clicks where it covers a panel.
        let from_panel = self.draw_activity_panels(ui);
        let from_pill = self.draw_activity_pills(ui);
        let picked = self.pane_widgets(ui).or(from_panel).or(from_pill);
        self.pointer(layer);
        self.update_selection_ranges();
        self.update_pane_focus();
        self.sync_link_view();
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
            for key in self.removed.drain(..) {
                res.remove(key);
                if let Some(t) = key.terminal() {
                    self.scroll_fades.remove(&t);
                }
            }
            // Again while an atlas eviction left a terminal prepared before it behind.
            let current = res.prepare_until_current(|res| {
                if let Some((_, grid)) = overview {
                    self.prepare_overview(res, rs, grid);
                }
                for (term, inner, _) in &self.geom.panes {
                    if let Some(v) = self.terms.get_mut(term) {
                        let px = [inner.width() * ppp, inner.height() * ppp];
                        let key = ViewKey::Terminal(*term);
                        res.prepare(key, &rs.device, &rs.queue, &mut v.grid, px);
                    }
                }
            });
            if !current {
                self.ctx.request_repaint();
            }
        }
        for (term, inner, _) in self.geom.tab_panes() {
            if self.terms.contains_key(term) {
                ui.painter().add(egui_wgpu::Callback::new_paint_callback(
                    *inner,
                    TermCallback {
                        key: ViewKey::Terminal(*term),
                    },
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
        self.draw_notice(ui);
        self.draw_link_pill(ui);
        if let Some((rects, grid)) = overview {
            self.draw_overview(&rects, grid);
        }
        if let Some(c) = picked {
            self.run(c);
        }
    }

    /// The banner's Restart Now…: asks before stopping the older server.
    pub(super) fn ask_restart_server(&mut self) {
        self.open_dialog(restart_server_dialog());
    }

    /// Keeps keyboard focus on the terminal area so egui never moves focus
    /// with Tab, arrows or Escape (those keys belong to the terminal).
    pub(super) fn hold_keyboard_focus(&self, ui: &mut Ui, area: egui::Rect) {
        let id = terminal_focus_id();
        let resp = ui.interact(area, id, Sense::focusable_noninteractive());
        if self.dialog.is_open() {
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

    /// Applies color, font, emoji font, cursor style, opacity, unfocused dim, ligature and scale changes to the
    /// renderer, and gives a newly opened settings dialog the installed font families.
    fn apply_render_changes(&mut self, rs: &egui_wgpu::RenderState) {
        let changes = std::mem::take(&mut self.render_changes);
        // Before the early return: opening the dialog changes nothing else.
        let font_list =
            changes.font_list && matches!(self.dialog.as_ref(), Some(Dialog::Settings(_)));
        if !changes.colors
            && !changes.font
            && !changes.emoji
            && !changes.cursor
            && !changes.opacity
            && !changes.dim
            && !changes.ligatures
            && !font_list
        {
            return;
        }
        let mut renderer = rs.renderer.write();
        let Some(res) = renderer.callback_resources.get_mut::<RenderResources>() else {
            return;
        };
        if changes.colors {
            res.shared.set_colors(&self.settings.colors);
            let (hover, armed) = crate::chrome::link_colors(&self.chrome);
            res.shared.set_link_colors(hover, armed);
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
        if changes.dim {
            res.shared
                .set_unfocused_dim(self.settings.panes.unfocused_dim);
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
        if font_list && let Some(Dialog::Settings(d)) = self.dialog.as_mut() {
            // The font database in memory: no file I/O.
            d.fonts = res.shared.font_families();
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

    /// Sends resizes for panes whose grid size changed (not for one the
    /// Overview's preview holds, see `preview_hold`) and attaches the pane
    /// menus (the scratch terminal's last, so it is on top). Returns a
    /// command picked from a menu.
    pub(super) fn pane_widgets(&mut self, ui: &mut Ui) -> Option<Command> {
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
            // The preview holds its terminal at the preview's size.
            if !self.holds_size(term) && self.resizes.changed(term, (cols, rows)) {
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
                            &self.profiles.labels,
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
                .and_then(|s| sel_range(s, &v.row_starts, v.grid.cols()));
        }
    }

    /// Marks which pane has the keyboard for the renderer: with more than
    /// one pane shown (the scratch terminal counts), every pane but the key
    /// target is unfocused, so it is dimmed and its cursor drawn hollow. A
    /// single pane is always focused.
    pub(super) fn update_pane_focus(&mut self) {
        let keys = self.key_target();
        let several = self.geom.panes.len() > 1;
        for (term, _, _) in &self.geom.panes {
            if let Some(v) = self.terms.get_mut(term) {
                v.grid.focus = if several && keys != Some(*term) {
                    PaneFocus::Unfocused
                } else {
                    PaneFocus::Focused
                };
            }
        }
    }

    /// The 1 px separators between split panes: the handles a resize drags.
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
    fn panes_without_the_keyboard_are_unfocused_only_when_several_show() {
        use super::super::test_support::{split, term, term_view, with_scratch};
        use jetty_protocol::SplitDir;
        let mut app = ClientApp::for_test();
        app.show(split(SplitDir::Right, term(1), term(2)));
        app.add_term(term(1), term_view(80, 24, 0, 0));
        app.add_term(term(2), term_view(80, 24, 0, 0));
        app.add_term(term(9), term_view(80, 10, 0, 0));
        let focus = |app: &ClientApp, t| app.terms[&term(t)].grid.focus;
        app.focused = Some(term(1));
        app.update_pane_focus();
        assert_eq!(app.key_target(), Some(term(1)));
        assert_eq!(
            (focus(&app, 1), focus(&app, 2)),
            (PaneFocus::Focused, PaneFocus::Unfocused)
        );
        // The keyboard moves right.
        app.focused = Some(term(2));
        app.update_pane_focus();
        assert_eq!(
            (focus(&app, 1), focus(&app, 2)),
            (PaneFocus::Unfocused, PaneFocus::Focused)
        );
        // One pane alone is drawn as is.
        let mut one = split(SplitDir::Right, term(1), term(2));
        one.tabs[0].layout.nodes = vec![jetty_protocol::LayoutNode::Leaf(term(1))];
        app.show(one.clone());
        app.focused = Some(term(1));
        app.update_pane_focus();
        assert_eq!(focus(&app, 1), PaneFocus::Focused);
        // With the scratch terminal shown and holding the keyboard, the
        // tab's pane is unfocused.
        app.show(with_scratch(one, term(9)));
        app.scratch.focus = true;
        app.update_pane_focus();
        assert_eq!(
            (focus(&app, 1), focus(&app, 9)),
            (PaneFocus::Unfocused, PaneFocus::Focused)
        );
    }

    #[test]
    fn the_window_is_titled_after_its_workspace_once_per_change() {
        let title_commands = |out: &egui::FullOutput| -> Vec<String> {
            out.viewport_output[&egui::ViewportId::ROOT]
                .commands
                .iter()
                .filter_map(|c| match c {
                    egui::ViewportCommand::Title(t) => Some(t.clone()),
                    _ => None,
                })
                .collect()
        };
        let mut app = ClientApp::for_test();
        let mut ws = jetty_protocol::WorkspaceView::default();
        ws.name = "api".into();
        app.show(ws);
        let area = super::super::test_support::AREA;
        let out = app.frame_in(area, 1.0, Vec::new(), |app, _| app.sync_title());
        assert_eq!(title_commands(&out), ["api | Jetty"]);
        let out = app.frame_in(area, 2.0, Vec::new(), |app, _| app.sync_title());
        assert_eq!(title_commands(&out), Vec::<String>::new());
        app.ws.as_mut().unwrap().name = "web".into();
        let out = app.frame_in(area, 3.0, Vec::new(), |app, _| app.sync_title());
        assert_eq!(title_commands(&out), ["web | Jetty"]);
    }

    /// The titles one frame of `sync_title` sends to the window.
    fn titles_sent(app: &mut ClientApp, t: f64) -> Vec<String> {
        let out = app.frame_in(super::super::test_support::AREA, t, Vec::new(), |app, _| {
            app.sync_title();
        });
        out.viewport_output[&egui::ViewportId::ROOT]
            .commands
            .iter()
            .filter_map(|c| match c {
                egui::ViewportCommand::Title(t) => Some(t.clone()),
                _ => None,
            })
            .collect()
    }

    fn named(id: u64, name: &str) -> jetty_protocol::WorkspaceView {
        let mut ws = jetty_protocol::WorkspaceView::default();
        ws.id = jetty_protocol::WorkspaceId::from(id);
        ws.name = name.into();
        ws
    }

    #[test]
    fn title_follows_a_rename() {
        let mut app = ClientApp::for_test();
        app.show(named(1, "api"));
        assert_eq!(titles_sent(&mut app, 1.0), ["api | Jetty"]);
        app.show(named(1, "web"));
        assert_eq!(titles_sent(&mut app, 2.0), ["web | Jetty"]);
    }

    #[test]
    fn title_follows_a_switch() {
        let mut app = ClientApp::for_test();
        app.show(named(1, "api"));
        assert_eq!(titles_sent(&mut app, 1.0), ["api | Jetty"]);
        app.show(named(2, "docs"));
        assert_eq!(titles_sent(&mut app, 2.0), ["docs | Jetty"]);
    }

    #[test]
    fn title_returns_to_jetty_without_a_workspace() {
        let mut app = ClientApp::for_test();
        app.show(named(1, "api"));
        assert_eq!(titles_sent(&mut app, 1.0), ["api | Jetty"]);
        app.ws = None;
        assert_eq!(titles_sent(&mut app, 2.0), ["Jetty"]);
    }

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
    fn the_banner_draws_no_separator_line() {
        assert_eq!(panel_lines(banner_panel), 0, "banner");
    }

    #[test]
    fn a_long_banner_wraps_inside_a_narrow_window() {
        use super::super::test_support::window;
        let screen = window(600.0, 400.0);
        let mut app = ClientApp::for_test();
        crate::chrome::install_fonts(&app.ctx);
        app.link = super::super::Link::Failed("The Jetty server could not start. ".repeat(6));
        let mut out = None;
        for t in 1..=3 {
            out = Some(app.frame_in(screen, f64::from(t), Vec::new(), |app, ui| {
                app.chrome(ui);
            }));
        }
        let texts: Vec<(String, egui::Rect)> = out
            .expect("a frame")
            .shapes
            .iter()
            .filter_map(|cs| match &cs.shape {
                egui::Shape::Text(t) => {
                    Some((t.galley.text().to_owned(), t.visual_bounding_rect()))
                }
                _ => None,
            })
            .collect();
        assert!(
            texts.iter().any(|(t, _)| t == "Restart"),
            "no Restart button: {texts:?}"
        );
        let (_, body) = texts
            .iter()
            .find(|(t, _)| t.starts_with("The Jetty server could not start."))
            .expect("the banner's text");
        assert!(body.left() < 20.0, "the text starts at {}", body.left());
        assert!(body.height() > 30.0, "one line, {} high", body.height());
        for (text, rect) in &texts {
            assert!(
                rect.right() <= screen.right(),
                "{text:?} ends at {} in a window {} wide",
                rect.right(),
                screen.width()
            );
        }
    }

    /// A workspace of `n` tabs (ids 1 to `n`, each terminals 1 and 2 side by
    /// side), the last one active.
    fn many_tabs(n: u64) -> jetty_protocol::WorkspaceView {
        use super::super::test_support::{split, term};
        let mut ws = split(jetty_protocol::SplitDir::Right, term(1), term(2));
        let first = ws.tabs.remove(0);
        ws.tabs = (1..=n)
            .map(|i| {
                let mut tab = first.clone();
                tab.id = jetty_protocol::TabId::from(i);
                tab.title = format!("tab {i}");
                tab
            })
            .collect();
        ws.active_tab = u32::try_from(n - 1).unwrap();
        ws
    }

    /// One frame of `chrome` (the menu bar, the banner and the tab bar, as
    /// `ui` draws them before `central`) in a window of `screen` at `time`;
    /// the panes are laid out in the space it leaves, the space `central`'s
    /// panel takes. Returns that space. It models the panels' layout, not
    /// the renderer, the dialogs or the pane widgets.
    fn chrome_frame(app: &mut ClientApp, screen: egui::Rect, time: f64) -> egui::Rect {
        let mut left = egui::Rect::NOTHING;
        app.frame_in(screen, time, Vec::new(), |app, ui| {
            app.chrome(ui);
            left = ui.available_rect_before_wrap();
            app.layout_geometry(left);
        });
        left
    }

    #[test]
    fn wrap_style_leaves_the_panes_their_height() {
        use super::super::test_support::{term, window};
        // A tall window with rows enough to fill it, and a short one.
        for (screen, n) in [(window(1200.0, 800.0), 400), (window(1200.0, 150.0), 60)] {
            let h = screen.height();
            // Where the panes start with no tab bar: below the menu bar and
            // the banner (the test app has no connection).
            let mut bare = ClientApp::for_test();
            crate::chrome::install_fonts(&bare.ctx);
            let above = (1..=3)
                .map(|t| chrome_frame(&mut bare, screen, f64::from(t)))
                .last()
                .unwrap()
                .top();

            let mut app = ClientApp::for_test();
            crate::chrome::install_fonts(&app.ctx);
            app.tab_style = jetty_config::TabStyle::Wrap;
            app.show(many_tabs(n));
            let mut left = egui::Rect::NOTHING;
            // Half a second of egui's clock: any scroll's animation ends.
            for i in 0..30 {
                left = chrome_frame(&mut app, screen, 1.0 + f64::from(i) / 60.0);
            }
            let bar = left.top() - above;
            assert!(bar <= h / 3.0 + 0.5, "{h}: the bar takes {bar} of {h}");
            let (_, pane) = app.pane_rects(term(1));
            assert!(
                pane.height() > 0.0 && pane.height() >= h - above - h / 3.0 - 1.0,
                "{h}: the panes keep their height: {pane:?}"
            );
            // The active tab, on the last row, past the cap, is scrolled into view.
            let active = app.windows.tab_rects[usize::try_from(n - 1).unwrap()];
            assert!(
                active.height() >= crate::tabs::TAB_H - 0.5
                    && active.top() >= above
                    && active.bottom() <= left.top(),
                "{h}: the active tab {active:?} is in the bar, {above} to {}",
                left.top()
            );
        }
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
}
