//! The activity panel beside agent terminals: the server's activity
//! messages, opening and closing panels, and drawing the active tab's open
//! panels (header, one row per command, expanded output). Each panel's rect
//! is carved from its pane in `view::layout_tab`, so the terminal's grid
//! (and the `Resize` it sends) already excludes it.
//!
//! Nothing here repaints on a timer except a visible running row, whose
//! time so far is redrawn once a second.

use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use egui::epaint::text::TextOptions;
use egui::text::{LayoutJob, TextWrapping};
use egui::{
    Align, Align2, Color32, CornerRadius, FontId, Frame, Galley, Label, Layout, Margin, Rect,
    RichText, Role, ScrollArea, Sense, Stroke, TextStyle, Ui, UiBuilder, WidgetInfo, pos2, vec2,
};
use jetty_config::{PanelSide, SettingChange};
use jetty_protocol::{EntryStateView, ServerMsg, TerminalId};

use super::{ClientApp, Geometry, Link};
use crate::activity::{
    ActivityPanel, OutputView, RowView, commands, commands_pill, row_text, running_duration,
};
use crate::chrome::ChromeColors;
use crate::menus::{Command, PanelItem};
use crate::panes::{PANE_PAD, SCROLL_LANE};

/// Columns a terminal keeps beside its panel; a narrower pane shows none.
const MIN_GRID_COLS: f32 = 20.0;
/// The panel's header.
const HEADER: &str = "Agent activity";
/// Most height of an expanded entry's output, in points.
const OUTPUT_MAX_H: f32 = 300.0;
/// How often a visible running row's time so far is redrawn.
const RUNNING_TICK: Duration = Duration::from_secs(1);
/// Padding inside the panel, in points.
const PAD: f32 = 6.0;
/// Width of a row's mark column, in points.
const MARK_W: f32 = 18.0;
/// Space between a row's command and its duration, in points.
const GAP: f32 = 8.0;
/// Space between the "N commands" pill and its pane's corner, in points.
const PILL_MARGIN: f32 = 8.0;
/// Space inside the "N commands" pill, in points.
const PILL_PAD: egui::Vec2 = vec2(9.0, 3.0);

/// The least width, in points, a pane keeps for its terminal beside a
/// panel: [`MIN_GRID_COLS`] cells of `cell_w_px` physical pixels at `ppp`
/// pixels per point, plus the pane padding on both sides, the scrollbar
/// lane and one physical pixel that snapping the grid rect to pixels may
/// take.
pub(super) fn min_grid_width(cell_w_px: f32, ppp: f32) -> f32 {
    (MIN_GRID_COLS * cell_w_px + 1.0) / ppp + 2.0 * PANE_PAD + SCROLL_LANE
}

/// What an expanded entry's output was laid out with: a change in any of
/// it lays the output out again.
#[derive(Clone, Debug, PartialEq)]
struct LayoutKey {
    /// The answer laid out ([`OutputView::fetch`]).
    fetch: u64,
    wrap_width: f32,
    ppp: f32,
    font: FontId,
    color: Color32,
}

/// What a laid-out output is cached as.
struct Cached<T> {
    key: LayoutKey,
    value: T,
    /// The frame that last drew it.
    frame: u64,
}

/// egui's font atlas as a cached galley depends on it: a galley's glyphs
/// point into the atlas, which egui clears (with its own galley cache) when
/// it is over 80% full or when its [`TextOptions`] change (epaint
/// `Fonts::begin_pass`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct AtlasState {
    /// `font_atlas_fill_ratio`: it only grows until the atlas is cleared.
    fill_ratio: f32,
    /// The options egui builds the atlas with (the style's, with the
    /// window's `max_texture_side`).
    text_options: TextOptions,
}

impl AtlasState {
    /// The atlas `ui`'s context draws with now.
    pub(super) fn of(ui: &Ui) -> Self {
        let mut text_options = ui.visuals().text_options;
        text_options.max_texture_side = ui.input(|i| i.max_texture_side);
        Self {
            fill_ratio: ui
                .ctx()
                .fonts(|f: &egui::epaint::FontsView<'_>| f.font_atlas_fill_ratio()),
            text_options,
        }
    }
}

/// Whether egui rebuilt its font atlas since `before` (`None`: nothing
/// seen yet): the fill ratio fell, or the text options changed. (Fonts are
/// also rebuilt by `set_fonts`, `add_font` or a new rasterizer: Jetty calls
/// `set_fonts` once, in `ClientApp::new` before the first frame, when
/// nothing is cached yet, and never the others; a rebuilt atlas starts
/// empty, so its ratio falls too.)
pub(super) fn atlas_was_reset(before: Option<AtlasState>, now: AtlasState) -> bool {
    before.is_some_and(|b| now.fill_ratio < b.fill_ratio || now.text_options != b.text_options)
}

/// Expanded entries' outputs, laid out once (an `Arc<Galley>` in the app)
/// and kept while a frame draws them: a big output is not copied, hashed or
/// laid out again every frame.
pub(super) struct LayoutCache<T> {
    map: HashMap<(TerminalId, u64), Cached<T>>,
    frame: u64,
    /// The atlas at the end of the last frame that kept something.
    atlas: Option<AtlasState>,
}

impl<T> Default for LayoutCache<T> {
    fn default() -> Self {
        Self {
            map: HashMap::new(),
            frame: 0,
            atlas: None,
        }
    }
}

impl<T> LayoutCache<T> {
    /// Starts a frame; `atlas` is read (only while something is cached) to
    /// drop everything if egui rebuilt its font atlas since the last frame.
    fn begin_frame(&mut self, atlas: impl FnOnce() -> AtlasState) {
        self.frame += 1;
        if !self.map.is_empty() && atlas_was_reset(self.atlas, atlas()) {
            self.map.clear();
        }
    }

    /// Ends a frame: drops what it did not draw (collapsed, gone, or in a
    /// panel no longer shown), and notes the atlas (after this frame's
    /// layouts, so a later fall means a rebuild) while something is cached.
    fn end_frame(&mut self, atlas: impl FnOnce() -> AtlasState) {
        let frame = self.frame;
        self.map.retain(|_, c| c.frame == frame);
        self.atlas = (!self.map.is_empty()).then(atlas);
    }

    /// Entry `id`'s laid-out output: the cached one if `key` is unchanged,
    /// else `layout()`'s.
    fn get_or_layout(
        &mut self,
        id: (TerminalId, u64),
        key: LayoutKey,
        layout: impl FnOnce() -> T,
    ) -> &T {
        let frame = self.frame;
        let c = match self.map.entry(id) {
            Entry::Occupied(o) => {
                let c = o.into_mut();
                if c.key != key {
                    c.value = layout();
                    c.key = key;
                }
                c
            }
            Entry::Vacant(v) => v.insert(Cached {
                key,
                value: layout(),
                frame,
            }),
        };
        c.frame = frame;
        &c.value
    }

    /// How many outputs are cached.
    #[cfg(test)]
    fn len(&self) -> usize {
        self.map.len()
    }
}

/// One frame's drawing of one panel: what its parts read, and what they
/// report.
struct PanelFrame<'a> {
    term: TerminalId,
    /// Wall-clock milliseconds since the Unix epoch, for running rows.
    now: u64,
    /// The shown scratch terminal's rect, drawn over the panel.
    covered: Option<Rect>,
    galleys: &'a mut LayoutCache<Arc<Galley>>,
    out: PanelOutcome,
}

/// What drawing one panel asked for.
#[derive(Default)]
struct PanelOutcome {
    /// The entry whose row was clicked.
    toggle: Option<u64>,
    /// The header's close button was clicked.
    close: bool,
    /// A running row is on screen.
    running_visible: bool,
}

impl ClientApp {
    /// An `Activity` or `ActivityOutput` for `term`: applied to its panel
    /// (created on first use), sending any output requests it queues. A
    /// message that opens or closes the panel by default (its first entry,
    /// or a reset to none) lays the panes out again.
    pub(super) fn activity_message(&mut self, term: TerminalId, msg: &ServerMsg) {
        let was_open = self.activity_panel_open(term);
        let panel = self
            .activity
            .panels
            .entry(term)
            .or_insert_with(|| ActivityPanel::new(term));
        panel.apply(msg);
        let requests = panel.take_requests();
        if let Link::Live(c) = &self.link {
            requests.for_each(|m| c.send(m));
        } else {
            requests.for_each(drop);
        }
        if self.activity_panel_open(term) != was_open {
            self.geom.valid = false;
        }
    }

    /// Whether `term`'s activity panel is open in this window.
    pub(super) fn activity_panel_open(&self, term: TerminalId) -> bool {
        self.activity.open.is_open(
            term,
            &self.statuses.terminals,
            &self.activity.panels,
            self.settings.activity_panel.open_for_agents,
        )
    }

    /// `term`'s activity panel as its menu items show it: open, and whether
    /// its pane in the active tab is too narrow to show it.
    pub(super) fn activity_panel_item(&self, term: TerminalId) -> PanelItem {
        panel_item(term, self.activity_panel_open(term), &self.geom)
    }

    /// Opens or closes `term`'s activity panel. For a terminal with an
    /// agent that is the choice for every agent terminal: set here and saved
    /// to `activity_panel.open_for_agents`, so every window and a reattach
    /// follow it. The scratch terminal has none.
    pub(super) fn toggle_activity_panel(&mut self, term: TerminalId) {
        let scratch = self.ws.as_ref().and_then(|w| w.scratch.as_ref());
        if scratch.is_some_and(|s| s.term == term) {
            return;
        }
        let chosen = self.activity.open.toggle(
            term,
            &self.statuses.terminals,
            &self.activity.panels,
            self.settings.activity_panel.open_for_agents,
        );
        if let Some(open) = chosen {
            self.settings.activity_panel.open_for_agents = open;
            self.save_setting(SettingChange::ActivityPanelOpen(open));
        }
        self.geom.valid = false;
    }

    /// Draws an "N commands" pill at the top of each active-tab pane whose
    /// terminal has an agent, at least one command and its panel closed, in
    /// the corner on the panel's side; a click opens the panel (the
    /// discoverable way in, since the panel no longer opens by itself). None
    /// while the Overview is open, under the shown scratch terminal, or on a
    /// pane showing the search bar. Returns the command a click picked.
    pub(super) fn draw_activity_pills(&self, ui: &Ui) -> Option<Command> {
        if self.overview.is_some() {
            return None;
        }
        let side = self.settings.activity_panel.side;
        let searching = self.search.bar().map(|b| b.term);
        let mut picked = None;
        for &(term, _, outer) in self.geom.tab_panes() {
            let n = commands(term, &self.activity.panels);
            let agent = self
                .statuses
                .terminals
                .get(&term)
                .is_some_and(|v| v.agent.is_some());
            if n == 0 || !agent || searching == Some(term) || self.activity_panel_open(term) {
                continue;
            }
            let (pivot, at) = match side {
                PanelSide::Left => (
                    Align2::LEFT_TOP,
                    outer.left_top() + vec2(PILL_MARGIN, PILL_MARGIN),
                ),
                _ => (
                    Align2::RIGHT_TOP,
                    outer.right_top() + vec2(-PILL_MARGIN, PILL_MARGIN),
                ),
            };
            if self.geom.scratch.is_some_and(|r| r.contains(at)) {
                continue;
            }
            let text = commands_pill(n);
            let clicked = egui::Area::new(pill_id(term))
                .order(egui::Order::Middle)
                .pivot(pivot)
                .fixed_pos(at)
                .show(ui.ctx(), |ui| {
                    commands_pill_ui(ui, &text, &self.chrome).clicked()
                })
                .inner;
            if clicked {
                picked = Some(Command::ToggleActivityPanel(term));
            }
        }
        picked
    }

    /// Draws the active tab's open panels. Returns a command (a panel's
    /// close button); sends output requests for rows expanded this frame.
    pub(super) fn draw_activity_panels(&mut self, ui: &mut Ui) -> Option<Command> {
        let atlas = || AtlasState::of(ui);
        let galleys = &mut self.activity.galleys;
        galleys.begin_frame(atlas);
        if self.geom.panels.is_empty() {
            galleys.end_frame(atlas);
            return None;
        }
        let now = unix_ms_now();
        let side = self.settings.activity_panel.side;
        let covered = self.geom.scratch;
        let mut picked = None;
        let mut ticking = false;
        for i in 0..self.geom.panels.len() {
            let (term, rect) = self.geom.panels[i];
            let panel = self.activity.panels.get(&term);
            let mut frame = PanelFrame {
                term,
                now,
                covered,
                galleys: &mut self.activity.galleys,
                out: PanelOutcome::default(),
            };
            panel_ui(ui, rect, side, panel, &mut frame);
            let out = frame.out;
            ticking |= out.running_visible;
            if out.close {
                picked = Some(Command::ToggleActivityPanel(term));
            }
            if let Some(id) = out.toggle
                && let Some(msg) = self
                    .activity
                    .panels
                    .get_mut(&term)
                    .and_then(|p| p.toggle(id))
            {
                self.send(msg);
            }
        }
        self.activity.galleys.end_frame(|| AtlasState::of(ui));
        if ticking {
            self.ctx.request_repaint_after(RUNNING_TICK);
        }
        picked
    }
}

/// The id of `term`'s "N commands" pill (an egui `Area`).
pub(super) fn pill_id(term: TerminalId) -> egui::Id {
    egui::Id::unique(("jetty-activity-pill", term.0))
}

/// The "N commands" pill: a quiet pill like an unselected tab, one step
/// brighter under the pointer. Returns its response.
fn commands_pill_ui(ui: &mut Ui, text: &str, colors: &ChromeColors) -> egui::Response {
    let font = TextStyle::Button.resolve(ui.style());
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_owned(), font, colors.tab_text);
    let size = galley.size() + PILL_PAD * 2.0;
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let fill = if resp.hovered() {
        colors.tab_hover
    } else {
        colors.tab
    };
    ui.painter().rect_filled(rect, size.y / 2.0, fill);
    ui.painter()
        .galley(rect.min + PILL_PAD, galley, colors.tab_text);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text("Show the agent's activity panel")
}

/// A panel's menu item: `open`, and too narrow when its pane is in the
/// active tab (`geom`) but no panel was laid out for it.
pub(super) fn panel_item(term: TerminalId, open: bool, geom: &Geometry) -> PanelItem {
    let in_tab = geom.tab_panes().iter().any(|(t, _, _)| *t == term);
    let shown = geom.panels.iter().any(|(t, _)| *t == term);
    PanelItem {
        open,
        too_narrow: open && in_tab && !shown,
    }
}

/// Milliseconds since the Unix epoch (0 if the clock is before it).
fn unix_ms_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

/// One panel in `rect`, its border on the terminal's side.
fn panel_ui(
    ui: &mut Ui,
    rect: Rect,
    side: PanelSide,
    panel: Option<&ActivityPanel>,
    f: &mut PanelFrame<'_>,
) {
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, CornerRadius::ZERO, ui.visuals().panel_fill);
    let edge = if side == PanelSide::Left {
        rect.right() - 0.5
    } else {
        rect.left() + 0.5
    };
    let line = ui.visuals().widgets.noninteractive.bg_stroke.color;
    painter.vline(edge, rect.y_range(), Stroke::new(1.0, line));

    let inner = rect.shrink(PAD);
    let mut ui = ui.new_child(
        UiBuilder::new()
            .id_salt(("jetty-activity", f.term.0))
            .max_rect(inner)
            .layout(Layout::top_down(Align::Min)),
    );
    ui.set_clip_rect(inner.intersect(ui.clip_rect()));
    ui.horizontal(|ui| {
        ui.strong(HEADER);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if ui
                .small_button("×")
                .on_hover_text("Hide the activity panel")
                .clicked()
            {
                f.out.close = true;
            }
        });
    });
    ui.separator();
    match panel {
        Some(p) if p.entries().len() > 0 => rows_ui(&mut ui, p, f),
        _ => {
            ui.weak("No commands yet.");
        }
    }
}

/// The rows, newest at the bottom, following new rows unless the user has
/// scrolled up. Row text is built only for rows on screen.
fn rows_ui(ui: &mut Ui, panel: &ActivityPanel, f: &mut PanelFrame<'_>) {
    let body = TextStyle::Body.resolve(ui.style());
    let mono = TextStyle::Monospace.resolve(ui.style());
    let row_h = ui
        .text_style_height(&TextStyle::Body)
        .max(ui.text_style_height(&TextStyle::Monospace))
        + 6.0;
    ScrollArea::vertical()
        .id_salt(("jetty-activity-rows", f.term.0))
        .auto_shrink(false)
        .stick_to_bottom(true)
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            for row in panel.rows() {
                let fonts = (&body, &mono);
                if row_ui(ui, row, row_h, fonts, f) {
                    f.out.toggle = Some(row.entry.id);
                }
                if row.expanded {
                    output_ui(ui, row, &mono, f);
                }
            }
        });
}

/// One row; returns whether it was clicked.
fn row_ui(
    ui: &mut Ui,
    row: RowView<'_>,
    row_h: f32,
    (body, mono): (&FontId, &FontId),
    f: &mut PanelFrame<'_>,
) -> bool {
    let (now, covered) = (f.now, f.covered);
    let width = ui.available_width();
    let (r, resp) = ui.allocate_exact_size(vec2(width, row_h), Sense::click());
    if ui.is_rect_visible(r) {
        let e = row.entry;
        if e.state == EntryStateView::Running && covered.is_none_or(|c| !c.contains_rect(r)) {
            f.out.running_visible = true;
        }
        let visuals = ui.visuals();
        let painter = ui.painter();
        if resp.hovered() {
            painter.rect_filled(
                r,
                CornerRadius::same(2),
                visuals.widgets.hovered.weak_bg_fill,
            );
        } else if row.expanded {
            painter.rect_filled(r, CornerRadius::same(2), visuals.faint_bg_color);
        }
        let mid = r.center().y;
        let mark_at = pos2(r.left() + MARK_W / 2.0 - 1.0, mid);
        paint_mark(painter, mark_at, body.size * 0.7, e.state);
        let weak = visuals.weak_text_color();
        // Only a running row's text is formatted per frame.
        let duration = if e.state == EntryStateView::Running {
            running_duration(e, now)
        } else {
            row.duration.to_owned()
        };
        let duration = painter.layout_no_wrap(duration, body.clone(), weak);
        let dur_x = r.right() - 2.0 - duration.size().x;
        let cmd_x = r.left() + MARK_W;
        let mut job = LayoutJob::simple_singleline(
            row.command.to_owned(),
            mono.clone(),
            visuals.text_color(),
        );
        job.wrap = TextWrapping::truncate_at_width((dur_x - GAP - cmd_x).max(0.0));
        let command = painter.layout_job(job);
        let cmd_y = mid - command.size().y / 2.0;
        painter.galley(pos2(cmd_x, cmd_y), command, visuals.text_color());
        let dur_y = mid - duration.size().y / 2.0;
        painter.galley(pos2(dur_x, dur_y), duration, weak);
    }
    let clicked = resp.clicked();
    // Built only when an accessibility tree is being produced.
    resp.widget_info(|| {
        let t = row_text(row.entry, now);
        let label = format!("{} {} {}", t.mark, t.command, t.duration);
        WidgetInfo::labeled(Role::Button, true, label)
    });
    // Built only while hovered: the whole command and how it ended.
    resp.on_hover_ui(|ui| {
        ui.label(RichText::new(&row.entry.command).monospace());
        if let EntryStateView::Failed { exit: Some(code) } = row.entry.state {
            ui.label(format!("Exit status {code}"));
        }
    });
    clicked
}

/// An expanded row's output: selectable monospace text in its own scroll
/// area, at most [`OUTPUT_MAX_H`] high, laid out once into a galley.
fn output_ui(ui: &mut Ui, row: RowView<'_>, mono: &FontId, f: &mut PanelFrame<'_>) {
    let term = f.term;
    Frame::new()
        .fill(ui.visuals().extreme_bg_color)
        .inner_margin(Margin::same(4))
        .corner_radius(CornerRadius::same(2))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let Some(output) = row.output else {
                ui.weak("Loading…");
                return;
            };
            ScrollArea::vertical()
                .id_salt(("jetty-activity-output", term.0, row.entry.id))
                .max_height(OUTPUT_MAX_H)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    if output.text.is_empty() {
                        ui.weak("No output.");
                    } else {
                        let galley = output_galley(ui, term, row.entry.id, output, mono, f.galleys);
                        ui.add(Label::new(galley).selectable(true));
                    }
                });
            if output.truncated {
                ui.weak("Output cut short.");
            }
        });
    ui.add_space(2.0);
}

/// Entry `id`'s output laid out for this frame's width, scale, font and
/// text color: the cached galley unless one of those (or the answer)
/// changed.
fn output_galley(
    ui: &Ui,
    term: TerminalId,
    id: u64,
    output: OutputView<'_>,
    mono: &FontId,
    galleys: &mut LayoutCache<Arc<Galley>>,
) -> Arc<Galley> {
    let key = LayoutKey {
        fetch: output.fetch,
        wrap_width: ui.available_width(),
        ppp: ui.pixels_per_point(),
        font: mono.clone(),
        color: ui.visuals().text_color(),
    };
    let (width, color) = (key.wrap_width, key.color);
    let galley = galleys.get_or_layout((term, id), key, || {
        ui.painter()
            .layout(output.text.to_owned(), mono.clone(), color, width)
    });
    Arc::clone(galley)
}

/// Paints a row's mark, `size` points across, centred on `c`: ✓ passed,
/// ✗ failed, ■ interrupted, ⋯ running ([`row_text`]'s marks), in the tab
/// markers' colors (Done, Failed, Gone quiet, Working). Painted rather than
/// drawn as text: egui's bundled fonts have no ✓ or ✗.
fn paint_mark(painter: &egui::Painter, c: egui::Pos2, size: f32, state: EntryStateView) {
    let h = size / 2.0;
    let at = |x: f32, y: f32| pos2(c.x + x * h, c.y + y * h);
    match state {
        EntryStateView::Passed => {
            let stroke = Stroke::new(1.6, Color32::from_rgb(0xb5, 0xbd, 0x68));
            painter.line_segment([at(-0.9, 0.0), at(-0.3, 0.7)], stroke);
            painter.line_segment([at(-0.3, 0.7), at(0.9, -0.7)], stroke);
        }
        EntryStateView::Failed { .. } => {
            let stroke = Stroke::new(1.6, Color32::from_rgb(0xcc, 0x66, 0x66));
            painter.line_segment([at(-0.7, -0.7), at(0.7, 0.7)], stroke);
            painter.line_segment([at(-0.7, 0.7), at(0.7, -0.7)], stroke);
        }
        EntryStateView::Interrupted => {
            let square = Rect::from_center_size(c, vec2(1.2 * h, 1.2 * h));
            let fill = Color32::from_rgb(0xc5, 0xa4, 0x6a);
            painter.rect_filled(square, CornerRadius::ZERO, fill);
        }
        _ => {
            let fill = Color32::from_rgb(0x81, 0xa2, 0xbe);
            for x in [-0.75, 0.0, 0.75] {
                painter.circle_filled(at(x, 0.0), 0.18 * size, fill);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::panes::panel_split;

    fn key(fetch: u64, width: f32) -> LayoutKey {
        LayoutKey {
            fetch,
            wrap_width: width,
            ppp: 1.0,
            font: FontId::monospace(13.0),
            color: Color32::WHITE,
        }
    }

    #[test]
    fn output_layout_is_cached_until_its_inputs_change() {
        let mut cache: LayoutCache<u32> = LayoutCache::default();
        let mut layouts = 0;
        let mut get = |cache: &mut LayoutCache<u32>, id: u64, k: LayoutKey| {
            *cache.get_or_layout((TerminalId::from(1), id), k, || {
                layouts += 1;
                layouts
            })
        };
        cache.begin_frame(|| atlas(0.1));
        assert_eq!(get(&mut cache, 7, key(1, 300.0)), 1);
        assert_eq!(get(&mut cache, 7, key(1, 300.0)), 1, "same inputs: reused");
        assert_eq!(get(&mut cache, 7, key(2, 300.0)), 2, "a new fetch");
        assert_eq!(get(&mut cache, 7, key(2, 280.0)), 3, "a new wrap width");
        let mut k = key(2, 280.0);
        k.ppp = 2.0;
        assert_eq!(get(&mut cache, 7, k.clone()), 4, "a new scale");
        k.font = FontId::monospace(15.0);
        assert_eq!(get(&mut cache, 7, k.clone()), 5, "a new font");
        k.color = Color32::BLACK;
        assert_eq!(get(&mut cache, 7, k.clone()), 6, "a new text color");
        assert_eq!(get(&mut cache, 8, key(1, 300.0)), 7, "another entry");
        cache.end_frame(|| atlas(0.1));
        assert_eq!(cache.len(), 2);

        // Only what a frame drew survives it.
        cache.begin_frame(|| atlas(0.1));
        assert_eq!(get(&mut cache, 7, k), 6);
        cache.end_frame(|| atlas(0.1));
        assert_eq!(cache.len(), 1);
        cache.begin_frame(|| atlas(0.1));
        cache.end_frame(|| atlas(0.1));
        assert_eq!(cache.len(), 0);
    }

    fn atlas(fill_ratio: f32) -> AtlasState {
        AtlasState {
            fill_ratio,
            text_options: TextOptions::default(),
        }
    }

    #[test]
    fn a_reset_font_atlas_is_noticed() {
        let at = |r| Some(atlas(r));
        assert!(!atlas_was_reset(None, atlas(0.0)), "nothing seen yet");
        assert!(!atlas_was_reset(at(0.4), atlas(0.4)), "unchanged");
        assert!(!atlas_was_reset(at(0.4), atlas(0.5)), "glyphs added");
        assert!(atlas_was_reset(at(0.85), atlas(0.1)), "cleared when full");
        assert!(atlas_was_reset(at(0.4), atlas(0.39)), "any fall");
        // New text options rebuild the atlas whatever its fill.
        let mut other = atlas(0.4);
        other.text_options.font_hinting = !other.text_options.font_hinting;
        assert!(atlas_was_reset(at(0.4), other));
        let mut bigger = atlas(0.4);
        bigger.text_options.max_texture_side += 1;
        assert!(atlas_was_reset(at(0.4), bigger));
    }

    #[test]
    fn a_reset_font_atlas_empties_the_layout_cache() {
        let mut cache: LayoutCache<u32> = LayoutCache::default();
        let mut layouts = 0;
        let mut get = |cache: &mut LayoutCache<u32>| {
            *cache.get_or_layout((TerminalId::from(1), 1), key(1, 300.0), || {
                layouts += 1;
                layouts
            })
        };
        cache.begin_frame(|| atlas(0.1));
        assert_eq!(get(&mut cache), 1);
        cache.end_frame(|| atlas(0.5));
        // Equal or rising: kept.
        cache.begin_frame(|| atlas(0.5));
        assert_eq!(cache.len(), 1);
        assert_eq!(get(&mut cache), 1);
        cache.end_frame(|| atlas(0.7));
        cache.begin_frame(|| atlas(0.75));
        assert_eq!(get(&mut cache), 1);
        cache.end_frame(|| atlas(0.82));
        // egui cleared its atlas: the old galley points into it.
        cache.begin_frame(|| atlas(0.05));
        assert_eq!(cache.len(), 0);
        assert_eq!(get(&mut cache), 2, "laid out again");
        cache.end_frame(|| atlas(0.06));
        // With nothing cached, the atlas is not even read.
        cache.begin_frame(|| atlas(0.06));
        cache.end_frame(|| atlas(0.06));
        cache.begin_frame(|| panic!("read with nothing cached"));
        cache.end_frame(|| panic!("read with nothing cached"));
    }

    #[test]
    fn min_grid_keeps_twenty_columns() {
        for ppp in [1.0, 1.25, 1.5, 1.75, 2.0] {
            for cell_w in [7.0_f32, 8.4, 9.6, 17.0] {
                for x in [0.0, 0.3, 100.37, 513.9] {
                    let min_grid = min_grid_width(cell_w, ppp);
                    // The narrowest pane that keeps a panel (0.01 pt for
                    // the float error of `(x + w) - x`).
                    let w = 360.0 + min_grid + 0.01;
                    let pane = Rect::from_min_size(pos2(x, 10.0), vec2(w, 300.0));
                    for side in [PanelSide::Left, PanelSide::Right] {
                        let (term, panel) = panel_split(pane, side, 360.0, min_grid);
                        assert!(panel.is_some());
                        let grid = super::super::view::pane_grid_rect(term, ppp);
                        let px = jetty_core::Rect {
                            x: 0.0,
                            y: 0.0,
                            w: grid.width() * ppp,
                            h: grid.height() * ppp,
                        };
                        let (cols, _) = jetty_core::grid_dims(px, cell_w, 20.0);
                        assert!(
                            f32::from(cols) >= MIN_GRID_COLS,
                            "ppp {ppp}, cell {cell_w}, x {x}, {side:?}: {cols} columns"
                        );
                    }
                }
            }
        }
    }
}
