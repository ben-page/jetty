//! The activity panel beside agent terminals: the server's activity
//! messages, opening and closing panels, and drawing the active tab's open
//! panels (header, one row per command, expanded output). Each panel's rect
//! is carved from its pane in `view::layout_tab`, so the terminal's grid
//! (and the `Resize` it sends) already excludes it.
//!
//! Nothing here repaints on a timer except a visible running row, whose
//! time so far is redrawn once a second.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use egui::text::{LayoutJob, TextWrapping};
use egui::{
    Align, Color32, CornerRadius, FontId, Frame, Label, Layout, Margin, Rect, RichText, Role,
    ScrollArea, Sense, Stroke, TextStyle, Ui, UiBuilder, WidgetInfo, pos2, vec2,
};
use jetty_config::PanelSide;
use jetty_protocol::{EntryStateView, ServerMsg, TerminalId};

use super::{ClientApp, Link};
use crate::activity::{ActivityPanel, RowView, row_text};
use crate::menus::Command;

/// Columns a terminal keeps beside its panel; a narrower pane shows none.
pub(super) const MIN_GRID_COLS: f32 = 20.0;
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
    /// (created on first use), sending any output requests it queues.
    pub(super) fn activity_message(&mut self, term: TerminalId, msg: &ServerMsg) {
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
    }

    /// Whether `term`'s activity panel is open in this window.
    pub(super) fn activity_panel_open(&self, term: TerminalId) -> bool {
        self.activity.open.is_open(
            term,
            &self.statuses.terminals,
            self.settings.activity_panel.open_for_agents,
        )
    }

    /// Opens or closes `term`'s activity panel in this window. The scratch
    /// terminal has none (D16).
    pub(super) fn toggle_activity_panel(&mut self, term: TerminalId) {
        let scratch = self.ws.as_ref().and_then(|w| w.scratch.as_ref());
        if scratch.is_some_and(|s| s.term == term) {
            return;
        }
        self.activity.open.toggle(
            term,
            &self.statuses.terminals,
            self.settings.activity_panel.open_for_agents,
        );
        self.geom.valid = false;
    }

    /// Draws the active tab's open panels. Returns a command (a panel's
    /// close button); sends output requests for rows expanded this frame.
    pub(super) fn draw_activity_panels(&mut self, ui: &mut Ui) -> Option<Command> {
        if self.geom.panels.is_empty() {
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
            let out = panel_ui(ui, rect, side, term, panel, now, covered);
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
        if ticking {
            self.ctx.request_repaint_after(RUNNING_TICK);
        }
        picked
    }
}

/// Milliseconds since the Unix epoch (0 if the clock is before it).
fn unix_ms_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

/// One panel in `rect`, its border on the terminal's side. `covered` is the
/// shown scratch terminal's rect, drawn over it.
fn panel_ui(
    ui: &mut Ui,
    rect: Rect,
    side: PanelSide,
    term: TerminalId,
    panel: Option<&ActivityPanel>,
    now: u64,
    covered: Option<Rect>,
) -> PanelOutcome {
    let mut out = PanelOutcome::default();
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
            .id_salt(("jetty-activity", term.0))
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
                out.close = true;
            }
        });
    });
    ui.separator();
    match panel {
        Some(p) if p.entries().len() > 0 => rows_ui(&mut ui, term, p, now, covered, &mut out),
        _ => {
            ui.weak("No commands yet.");
        }
    }
    out
}

/// The rows, newest at the bottom, following new rows unless the user has
/// scrolled up. Row text is built only for rows on screen.
fn rows_ui(
    ui: &mut Ui,
    term: TerminalId,
    panel: &ActivityPanel,
    now: u64,
    covered: Option<Rect>,
    out: &mut PanelOutcome,
) {
    let body = TextStyle::Body.resolve(ui.style());
    let mono = TextStyle::Monospace.resolve(ui.style());
    let row_h = ui
        .text_style_height(&TextStyle::Body)
        .max(ui.text_style_height(&TextStyle::Monospace))
        + 6.0;
    ScrollArea::vertical()
        .id_salt(("jetty-activity-rows", term.0))
        .auto_shrink(false)
        .stick_to_bottom(true)
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            for row in panel.rows() {
                let fonts = (&body, &mono);
                if row_ui(ui, row, now, covered, row_h, fonts, out) {
                    out.toggle = Some(row.entry.id);
                }
                if row.expanded {
                    output_ui(ui, term, row);
                }
            }
        });
}

/// One row; returns whether it was clicked.
fn row_ui(
    ui: &mut Ui,
    row: RowView<'_>,
    now: u64,
    covered: Option<Rect>,
    row_h: f32,
    (body, mono): (&FontId, &FontId),
    out: &mut PanelOutcome,
) -> bool {
    let width = ui.available_width();
    let (r, resp) = ui.allocate_exact_size(vec2(width, row_h), Sense::click());
    if ui.is_rect_visible(r) {
        let e = row.entry;
        if e.state == EntryStateView::Running && covered.is_none_or(|c| !c.contains_rect(r)) {
            out.running_visible = true;
        }
        let text = row_text(e, now);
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
        let duration = painter.layout_no_wrap(text.duration, body.clone(), weak);
        let dur_x = r.right() - 2.0 - duration.size().x;
        let cmd_x = r.left() + MARK_W;
        let mut job =
            LayoutJob::simple_singleline(text.command, mono.clone(), visuals.text_color());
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
/// area, at most [`OUTPUT_MAX_H`] high.
fn output_ui(ui: &mut Ui, term: TerminalId, row: RowView<'_>) {
    Frame::new()
        .fill(ui.visuals().extreme_bg_color)
        .inner_margin(Margin::same(4))
        .corner_radius(CornerRadius::same(2))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let Some((text, truncated)) = row.output else {
                ui.weak("Loading…");
                return;
            };
            ScrollArea::vertical()
                .id_salt(("jetty-activity-output", term.0, row.entry.id))
                .max_height(OUTPUT_MAX_H)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    if text.is_empty() {
                        ui.weak("No output.");
                    } else {
                        ui.add(Label::new(RichText::new(text).monospace()).selectable(true));
                    }
                });
            if truncated {
                ui.weak("Output cut short.");
            }
        });
    ui.add_space(2.0);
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
