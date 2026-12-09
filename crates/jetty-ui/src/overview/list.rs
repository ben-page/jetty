//! The list side of the overlay: the filter chips, the rows and the row
//! menu, and the text they show (built with the rows, so drawing formats
//! nothing).

use egui::{
    Align2, Color32, CornerRadius, Id, Order, Pos2, Rect, Sense, Shape, Stroke, Ui, pos2, vec2,
};
use jetty_protocol::{AttentionView, OverviewView, StatusView};

use super::actions::RowAction;
use super::model::{Place, Row, StateFilter};
use super::overlay::{CHIPS, Effect, Focus, OverviewState, ToolbarItem};
use crate::status::marker;

/// A row's height, in points.
const ROW_H: f32 = 22.0;
/// Indentation per depth level, in points.
const INDENT: f32 = 16.0;
/// Room for a fold triangle or a status marker, in points.
const ICON_W: f32 = 14.0;
/// A status marker's radius, in points.
const MARK_R: f32 = 4.0;

/// What a row shows, built with the rows.
pub(super) struct RowText {
    /// Indentation level: sections 0, terminals 1, terminals in a group 2.
    pub(super) depth: u8,
    /// The text on the left.
    pub(super) main: String,
    /// The muted text on the right (place, branch, status, marks).
    pub(super) detail: String,
    /// The preview's heading when this row is previewed.
    pub(super) heading: String,
}

/// The heading of a status in the status grouping.
fn status_heading(status: StatusView) -> &'static str {
    match status {
        StatusView::NeedsYou => "Needs you",
        StatusView::Failed => "Failed",
        StatusView::Done => "Done",
        StatusView::Working => "Working",
        StatusView::GoneQuiet => "Gone quiet",
        StatusView::NewOutput => "New output",
        _ => "Quiet",
    }
}

/// Each row's text, in row order.
pub(super) fn texts(rows: &[Row]) -> Vec<RowText> {
    let mut ws_name = "";
    rows.iter()
        .map(|r| {
            let (depth, main, detail) = match r {
                Row::Notice { text } => (0, text.clone(), String::new()),
                Row::Workspace {
                    name, place, here, ..
                } => {
                    ws_name = name;
                    let detail = match place {
                        Place::Window(_) if *here => "this window".to_owned(),
                        Place::Window(w) => format!("window {}", w.0),
                        Place::Detached => "detached".to_owned(),
                    };
                    (0, name.clone(), detail)
                }
                Row::Group { label } => (1, label.clone(), String::new()),
                Row::Terminal {
                    title,
                    status,
                    branch,
                    attention,
                    grouped,
                    ..
                } => {
                    let mut parts: Vec<&str> = Vec::new();
                    if let Some(b) = branch {
                        parts.push(b);
                    }
                    if let Some(m) = marker(*status) {
                        parts.push(m.label);
                    }
                    match attention {
                        AttentionView::Muted => parts.push("muted"),
                        AttentionView::Watched => parts.push("watched"),
                        _ => {}
                    }
                    let depth = if *grouped { 2 } else { 1 };
                    (depth, title.clone(), parts.join("  "))
                }
                Row::ClosedHeader { count, .. } => {
                    ws_name = "";
                    (0, format!("Recently Closed ({count})"), String::new())
                }
                Row::Closed { title, cwd, .. } => {
                    (1, title.clone(), cwd.clone().unwrap_or_default())
                }
                Row::StatusHeader { status, count } => {
                    ws_name = "";
                    (
                        0,
                        format!("{} ({count})", status_heading(*status)),
                        String::new(),
                    )
                }
                Row::QuietHeader { count, .. } => {
                    ws_name = "";
                    (0, format!("Quiet ({count})"), String::new())
                }
            };
            let heading = if ws_name.is_empty() {
                main.clone()
            } else {
                format!("{main} \u{2014} {ws_name}")
            };
            RowText {
                depth,
                main,
                detail,
                heading,
            }
        })
        .collect()
}

/// A chip's name.
fn chip_name(f: StateFilter) -> &'static str {
    match f {
        StateFilter::All => "All",
        StateFilter::Only(s) => marker(s).map_or("Other", |m| m.label),
    }
}

/// The chips' labels: each name with how many terminals it matches.
pub(super) fn chip_labels(view: Option<&OverviewView>) -> Vec<String> {
    let statuses: Vec<_> = view
        .into_iter()
        .flat_map(|v| &v.workspaces)
        .flat_map(|w| {
            w.tabs
                .iter()
                .flat_map(|t| &t.terminals)
                .chain(&w.scratch_terminal)
        })
        .map(|t| t.view.status)
        .collect();
    CHIPS
        .iter()
        .map(|f| {
            let n = match f {
                StateFilter::All => statuses.len(),
                StateFilter::Only(s) => statuses.iter().filter(|x| *x == s).count(),
            };
            format!("{} {n}", chip_name(*f))
        })
        .collect()
}

/// A row menu entry's label.
pub(super) fn action_label(a: RowAction, view: &OverviewView) -> String {
    match a {
        RowAction::Open | RowAction::OpenWorkspace => "Open".to_owned(),
        RowAction::OpenInNewWindow => "Open in New Window".to_owned(),
        RowAction::MoveToWorkspace(id) => {
            let name = view
                .workspaces
                .iter()
                .find(|w| w.id == id)
                .map_or("workspace", |w| w.name.as_str());
            format!("Move to \u{201c}{name}\u{201d}")
        }
        RowAction::Rename => "Rename\u{2026}".to_owned(),
        RowAction::MarkSeen => "Mark Seen".to_owned(),
        RowAction::Mute => "Mute".to_owned(),
        RowAction::Unmute => "Unmute".to_owned(),
        RowAction::Watch => "Watch".to_owned(),
        RowAction::Unwatch => "Unwatch".to_owned(),
        RowAction::End => "End".to_owned(),
        RowAction::Restore => "Restore".to_owned(),
    }
}

/// The filter chips in `rect`, and a Close button at its right (the mouse's
/// way out); a click on a chip picks it and moves the keyboard there.
pub(super) fn chips(ui: &mut Ui, rect: Rect, s: &mut OverviewState) {
    let mut picked = None;
    let mut close = false;
    let focus = s.focus == Focus::Toolbar && s.toolbar == ToolbarItem::Show;
    ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
        // The Close button at the right first; the chips fill what is left
        // of it, so they cannot push it out of view.
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            close = ui
                .button("Close")
                .on_hover_text("Close the Overview")
                .clicked();
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                for (f, label) in CHIPS.iter().zip(&s.chip_labels) {
                    let on = s.list.filter == *f;
                    let resp = ui.selectable_label(on, label.as_str());
                    if on && focus {
                        ui.painter().rect_stroke(
                            resp.rect.expand(1.0),
                            CornerRadius::same(3),
                            Stroke::new(1.0, ui.visuals().selection.stroke.color),
                            egui::StrokeKind::Outside,
                        );
                    }
                    if resp.clicked() {
                        picked = Some(*f);
                    }
                }
            });
        });
    });
    if let Some(f) = picked {
        s.set_filter(f);
        s.focus = Focus::Toolbar;
        s.toolbar = ToolbarItem::Show;
    }
    if close {
        s.effects.push(Effect::Close);
    }
}

/// What the pointer did to the rows this frame.
#[derive(Clone, Copy, Default)]
struct RowClicks {
    select: Option<usize>,
    open: bool,
    menu_at: Option<Pos2>,
    fold: Option<usize>,
}

/// The rows in `rect`, scrolled to keep the selection in view. A click
/// selects, a double click opens, a right click opens the row menu, and a
/// click on a section's triangle (or Recently closed) folds it.
pub(super) fn rows(ui: &mut Ui, rect: Rect, s: &mut OverviewState, has_workspace: bool) {
    let mut clicks = RowClicks::default();
    let total = s.rows().len();
    let visible = (rect.height() / ROW_H).floor();
    // Truncation is intended: a count of whole rows.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    {
        s.page = (visible.max(1.0)) as usize;
    }
    let mut area = egui::ScrollArea::vertical()
        .id_salt("jetty-overview-rows")
        .auto_shrink([false, false]);
    if std::mem::take(&mut s.scroll_to_selected)
        && let Some(i) = s.selected
    {
        // Precision loss is harmless: row counts are far below 2^23.
        #[allow(clippy::cast_precision_loss)]
        let top = i as f32 * ROW_H;
        let offset = s.list_offset;
        if top < offset {
            area = area.vertical_scroll_offset(top);
        } else if top + ROW_H > offset + rect.height() {
            area = area.vertical_scroll_offset(top + ROW_H - rect.height());
        }
    }
    let list_focus = s.focus == Focus::List;
    let out = ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        area.show_rows(ui, ROW_H, total, |ui, range| {
            for i in range {
                let (r, resp) =
                    ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), Sense::click());
                paint_row(ui, r, s, i, list_focus, resp.hovered());
                if resp.clicked() {
                    clicks.select = Some(i);
                    let icon = Rect::from_min_size(
                        pos2(r.left() + indent(s, i), r.top()),
                        vec2(ICON_W, ROW_H),
                    );
                    let header = matches!(
                        s.rows()[i],
                        Row::ClosedHeader { .. } | Row::Workspace { .. }
                    );
                    let on_icon = resp
                        .interact_pointer_pos()
                        .is_some_and(|p| icon.contains(p));
                    if header && (on_icon || matches!(s.rows()[i], Row::ClosedHeader { .. })) {
                        clicks.fold = Some(i);
                    }
                }
                if resp.double_clicked() {
                    clicks.open = true;
                }
                if resp.secondary_clicked() {
                    clicks.select = Some(i);
                    clicks.menu_at = resp.interact_pointer_pos().or(Some(r.left_bottom()));
                }
                if s.selected == Some(i) {
                    s.selected_rect = Some(r);
                }
            }
        })
    });
    s.list_offset = out.inner.state.clamped_offset().y;
    apply_clicks(s, clicks, has_workspace);
}

fn apply_clicks(s: &mut OverviewState, clicks: RowClicks, has_workspace: bool) {
    if let Some(i) = clicks.fold {
        match &s.rows()[i] {
            Row::Workspace { id, .. } => {
                let id = *id;
                s.toggle_workspace(id);
            }
            Row::ClosedHeader { .. } => s.toggle_closed(),
            Row::QuietHeader { .. } => s.toggle_quiet(),
            _ => {}
        }
        s.focus = Focus::List;
        return;
    }
    if let Some(i) = clicks.select {
        s.focus = Focus::List;
        s.select(i);
    }
    if clicks.menu_at.is_some() {
        s.open_menu(clicks.menu_at);
    } else if clicks.open
        && let Some(a) = s.primary_action()
    {
        s.choose(a, has_workspace);
    }
}

fn indent(s: &OverviewState, i: usize) -> f32 {
    6.0 + f32::from(s.texts.get(i).map_or(0, |t| t.depth)) * INDENT
}

/// Paints row `i` in `r`: the selection, a fold triangle or status marker,
/// the text and the detail on the right.
fn paint_row(ui: &Ui, r: Rect, s: &OverviewState, i: usize, focused: bool, hovered: bool) {
    let (Some(row), Some(text)) = (s.rows().get(i), s.texts.get(i)) else {
        return;
    };
    let painter = ui.painter_at(r);
    let visuals = ui.visuals();
    if s.selected == Some(i) {
        let fill = if focused {
            visuals.selection.bg_fill
        } else {
            visuals.selection.bg_fill.gamma_multiply(0.5)
        };
        painter.rect_filled(r, CornerRadius::same(2), fill);
    } else if hovered {
        painter.rect_filled(
            r,
            CornerRadius::same(2),
            visuals.widgets.hovered.weak_bg_fill,
        );
    }
    let x = r.left() + indent(s, i);
    let icon = pos2(x + ICON_W / 2.0, r.center().y);
    let mut color = visuals.text_color();
    match row {
        Row::Workspace { collapsed, .. }
        | Row::ClosedHeader { collapsed, .. }
        | Row::QuietHeader { collapsed, .. } => {
            fold_triangle(&painter, icon, *collapsed, visuals.text_color());
            color = visuals.strong_text_color();
        }
        Row::Terminal { status, .. } => {
            if let Some(m) = marker(*status) {
                if m.small {
                    painter.circle_filled(icon, MARK_R * 0.5, m.color);
                } else if m.filled {
                    painter.circle_filled(icon, MARK_R, m.color);
                } else {
                    painter.circle_stroke(icon, MARK_R - 0.75, (1.5, m.color));
                }
            }
        }
        Row::Notice { .. } => color = visuals.warn_fg_color,
        Row::Group { .. } => color = visuals.weak_text_color(),
        Row::StatusHeader { .. } => color = visuals.strong_text_color(),
        Row::Closed { .. } => {}
    }
    let font = egui::TextStyle::Body.resolve(ui.style());
    let detail_w = if text.detail.is_empty() {
        0.0
    } else {
        r.width() * 0.4
    };
    let main_clip = Rect::from_min_max(r.min, pos2((r.right() - detail_w).max(x), r.max.y));
    painter.with_clip_rect(main_clip).text(
        pos2(x + ICON_W + 2.0, r.center().y),
        Align2::LEFT_CENTER,
        &text.main,
        font.clone(),
        color,
    );
    if !text.detail.is_empty() {
        painter.text(
            pos2(r.right() - 6.0, r.center().y),
            Align2::RIGHT_CENTER,
            &text.detail,
            font,
            visuals.weak_text_color(),
        );
    }
}

fn fold_triangle(painter: &egui::Painter, c: Pos2, collapsed: bool, color: Color32) {
    let h = 4.0;
    let points = if collapsed {
        vec![
            pos2(c.x - h / 2.0, c.y - h),
            pos2(c.x - h / 2.0, c.y + h),
            pos2(c.x + h, c.y),
        ]
    } else {
        vec![
            pos2(c.x - h, c.y - h / 2.0),
            pos2(c.x + h, c.y - h / 2.0),
            pos2(c.x, c.y + h),
        ]
    };
    painter.add(Shape::convex_polygon(points, color, Stroke::NONE));
}

/// The row menu, if open: beside the selected row (or where it was
/// right-clicked); a click on an entry runs it, a click elsewhere closes it.
pub(super) fn menu(ctx: &egui::Context, s: &mut OverviewState, has_workspace: bool) {
    let Some(m) = &mut s.menu else { return };
    let fresh = std::mem::take(&mut m.fresh);
    let m = &*m;
    let at =
        m.at.or_else(|| s.selected_rect.map(|r| r.left_bottom() + vec2(INDENT, 0.0)))
            .unwrap_or_else(|| ctx.content_rect().center());
    let mut picked = None;
    let resp = egui::Area::new(Id::unique("jetty-overview-row-menu"))
        .order(Order::Foreground)
        .fixed_pos(at)
        .show(ctx, |ui| {
            egui::Frame::menu(ui.style()).show(ui, |ui| {
                ui.set_min_width(160.0);
                for (i, label) in m.labels.iter().enumerate() {
                    if ui
                        .selectable_label(i == m.highlight, label.as_str())
                        .clicked()
                    {
                        picked = Some(i);
                    }
                }
            });
        });
    if let Some(i) = picked {
        s.run_menu_entry(i, has_workspace);
    } else if !fresh && resp.response.clicked_elsewhere() {
        s.menu = None;
    }
}
