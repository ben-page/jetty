//! The tab bar while a tab is dragged over it: the gap a drop hits, the
//! slot the drag opens and the tabs moved around it, the floating copy, and
//! a drop's order held until the new order arrives.
//!
//! The tabs are painted where they rest while they are placed (so the
//! scroll area's fades and scroll bar stay on top), and moved afterwards:
//! their shapes are translated in the paint list.

use std::f32::consts::{FRAC_PI_2, PI};
use std::time::Duration;

use egui::layers::ShapeIdx;
use egui::{
    Color32, CornerRadius, FontId, Painter, Pos2, Rect, Shape, Stroke, Ui, Vec2, pos2, vec2,
};
use jetty_protocol::{TabId, TabView};

use super::{
    GAP, Placed, RADIUS, TAB_H, TabDrag, TabFace, draw_marker, drop_command, marker_slot,
    paint_tab_face,
};
use crate::chrome::ChromeColors;
use crate::menus::Command;
use crate::tab_drag::{Bounds, Place, Slot, flow, insert_index};

/// The open slot's dashed outline: dash and gap lengths, in points.
const DASH: f32 = 4.0;
const DASH_GAP: f32 = 3.0;
/// Segments per corner of the open slot's outline.
const CORNER_STEPS: u8 = 4;
/// How opaque the floating copy of a dragged tab is.
const FLOAT_OPACITY: f32 = 0.85;
/// How far the open slot's outline fades from `dim` toward the bar (the
/// mockup's #6b6e76 on a #232428 bar).
const SLOT_FADE: f32 = 0.3;
/// How long a drop's order is drawn while the new order is awaited, in
/// seconds.
const PENDING: f64 = 0.5;

/// What a tab drag keeps between frames, in the tab bar's cache.
#[derive(Default)]
pub(super) struct DragState {
    /// Where each tab is drawn while a slot is open (see [`flow`]).
    display: Vec<Place>,
    /// The open slot's outline and its dashes.
    outline: Vec<Pos2>,
    dashes: Vec<Shape>,
    /// Scroll style's scroll offset that brings the open slot into view,
    /// for the next frame.
    pub(super) scroll_to: Option<f32>,
    /// The dragged tab, and the pointer's offset from its corner when the
    /// drag began: the floating copy is held there.
    grab: Option<(TabId, Vec2)>,
    /// A drop that moved a tab, while its new order is awaited.
    pending: Option<Pending>,
    /// This frame's shapes kept in the rows for the slot's outline and the
    /// empty space's: the first index and how many.
    reserved: Option<(usize, usize)>,
}

/// A drop that moved a tab: the tab, the index it moved to, and when.
#[derive(Clone, Copy)]
struct Pending {
    tab: TabId,
    to: usize,
    since: f64,
}

/// A tab drag over the tab bar this frame.
#[derive(Clone, Copy)]
pub(super) struct Over {
    /// The dragged tab.
    tab: TabId,
    /// The pointer.
    pos: Pos2,
    /// The gap a drop there hits: by [`insert_index`] among this frame's
    /// tab rects, `None` (the end) on no row of tabs.
    gap: Option<usize>,
}

/// The index of the tab being dragged (a button is down), if it is in
/// `tabs`.
pub(super) fn dragged_tab(ctx: &egui::Context, tabs: &[TabView]) -> Option<usize> {
    let drag = egui::DragAndDrop::payload::<TabDrag>(ctx)?;
    if !ctx.input(|i| i.pointer.any_down()) {
        return None;
    }
    tabs.iter().position(|t| t.id == drag.tab)
}

/// The tab being dragged over the tab bar (`area`) this frame, if any.
pub(super) fn drag_over(ctx: &egui::Context, tab_rects: &[Rect], area: Rect) -> Option<Over> {
    let pos = ctx.pointer_latest_pos().filter(|p| area.contains(*p))?;
    let drag = egui::DragAndDrop::payload::<TabDrag>(ctx)?;
    Some(Over {
        tab: drag.tab,
        pos,
        gap: insert_index(tab_rects, pos),
    })
}

/// In the frame a tab dragged over the bar (`over` it) is released, takes
/// the drag payload and says where the tab goes: the gap the slot showed,
/// the rule a tab dropped from another window follows (see
/// [`drop_command`]). While a button is held, the slot the drag opens. A
/// release elsewhere leaves the payload to the app (see
/// [`crate::tab_drag`]).
pub(super) fn drop_or_slot(
    ctx: &egui::Context,
    tabs: &[TabView],
    over: Option<Over>,
) -> (Option<Command>, Option<Slot>) {
    let Some(o) = over else {
        return (None, None);
    };
    let (released, down) = ctx.input(|i| (i.pointer.any_released(), i.pointer.any_down()));
    if released {
        egui::DragAndDrop::clear_payload(ctx);
        return (drop_command(tabs, o.tab, o.gap), None);
    }
    let slot = tabs
        .iter()
        .position(|t| t.id == o.tab)
        .filter(|_| down)
        .map(|dragged| Slot {
            dragged,
            gap: o.gap.unwrap_or(tabs.len()),
        });
    (None, slot)
}

/// What the drag pass works on: the tabs as placed this frame.
pub(super) struct Bar<'a> {
    /// The rows' painter (clipped to their scrolling part).
    pub painter: Painter,
    pub tabs: &'a [TabView],
    /// Where each tab was placed, by index.
    pub placed: &'a [Placed],
    /// The rows: ranges of `order`.
    pub rows: &'a [std::ops::Range<usize>],
    pub order: &'a [usize],
    /// The tabs' widths, each with its gap.
    pub widths: &'a [f32],
    /// The rows' room.
    pub bounds: Bounds,
    /// The tab being dragged, if any (see [`dragged_tab`]).
    pub dragging: Option<usize>,
    /// The bar's empty space (see [`super::empty_space`]).
    pub space: Rect,
    /// Where the rows' scrolling part is, and Scroll style's offset.
    pub view: Rect,
    pub scroll_x: f32,
    /// What tab `i`'s face shows.
    pub face: &'a dyn Fn(usize) -> TabFace<'a>,
    pub font: &'a FontId,
    pub colors: &'a ChromeColors,
}

impl DragState {
    /// Starts a frame: nothing is reserved yet.
    pub(super) fn begin(&mut self) {
        self.reserved = None;
    }

    /// Keeps shapes, after the rows' tabs, for the outline of a slot of
    /// `size` and the empty space's, so both are painted under the scroll
    /// area's fades. Called once the last tab is placed, while a tab is
    /// dragged.
    pub(super) fn reserve(&mut self, painter: &Painter, size: Vec2) {
        rounded_outline(
            Rect::from_min_size(Pos2::ZERO, size).shrink(0.5),
            f32::from(RADIUS),
            &mut self.outline,
        );
        self.dashes.clear();
        Shape::dashed_line_many(
            &self.outline,
            Stroke::NONE,
            DASH,
            DASH_GAP,
            &mut self.dashes,
        );
        // A few spare: a narrowed slot may split its dashes differently.
        let count = self.dashes.len() + 4 + 1;
        self.dashes.clear();
        let first = painter.add(Shape::Noop).0;
        for _ in 1..count {
            painter.add(Shape::Noop);
        }
        self.reserved = Some((first, count));
    }

    /// The drag pass, once every tab is placed and painted where it rests.
    /// With a slot open (`open`, from the drag `over` the bar), or a drop's
    /// order awaited (`dropped` starts one), moves the tabs to where the
    /// rows reflowed around the slot put them. With a slot open, also draws
    /// the slot, the empty space's outline when the pointer is on it, and
    /// the dragged tab floating at the pointer.
    pub(super) fn finish(
        &mut self,
        ui: &Ui,
        bar: &Bar<'_>,
        open: Option<(Slot, Over)>,
        dropped: Option<Command>,
    ) {
        let now = ui.input(|i| i.time);
        self.hold(ui, bar);
        if let Some(Command::MoveTab { from, to }) = dropped
            && let Some(t) = bar.tabs.get(from)
        {
            self.pending = Some(Pending {
                tab: t.id,
                to,
                since: now,
            });
        }
        if open.is_some() {
            self.pending = None;
        }
        let Some(slot) = open
            .map(|(s, _)| s)
            .or_else(|| self.awaited(ui, bar.tabs, now))
        else {
            self.scroll_to = None;
            return;
        };
        let width = flow(bar.widths, Some(slot), &bar.bounds, &mut self.display)
            .unwrap_or(bar.widths[slot.dragged]);
        // Where tab `i` is drawn: its place in the reflowed rows, each row
        // starting where it did.
        let row_start = |r: usize| {
            bar.rows
                .get(r)
                .and_then(|range| bar.order.get(range.start))
                .map(|&i| bar.placed[i].rect.min)
        };
        let drawn_at = |i: usize| {
            let p = self.display[i];
            row_start(p.row).map_or(bar.placed[i].rect.min, |o| o + vec2(p.x, 0.0))
        };
        move_tabs(ui, bar, slot.dragged, open.is_none(), &drawn_at);
        let at = Rect::from_min_size(drawn_at(slot.dragged), vec2(width - GAP, TAB_H));
        let Some((_, over)) = open else {
            return;
        };
        self.paint_slot(ui, bar, at, over);
        if let Some((_, grab)) = self.grab {
            let face = (bar.face)(slot.dragged);
            let size = bar.placed[slot.dragged].rect.size();
            let floating = Rect::from_min_size(over.pos - grab, size);
            paint_floating(ui.ctx(), floating, &face, bar.font, bar.colors);
        }
        self.scroll_to = if bar.bounds.wrap {
            None
        } else {
            offset_to_show(at, bar.view, bar.scroll_x)
        };
    }

    /// Records where the dragged tab is held, when its drag begins; forgets
    /// it when no tab is dragged.
    fn hold(&mut self, ui: &Ui, bar: &Bar<'_>) {
        let Some(d) = bar.dragging else {
            self.grab = None;
            return;
        };
        let (id, home) = (bar.tabs[d].id, bar.placed[d].rect);
        if self.grab.is_none_or(|(t, _)| t != id) {
            let press = ui
                .input(|i| i.pointer.press_origin())
                .unwrap_or(home.center());
            self.grab = Some((id, press - home.min));
        }
    }

    /// The slot of a drop whose new order is awaited: until `tabs` has it,
    /// the tab is gone, or [`PENDING`] has passed since the drop.
    fn awaited(&mut self, ui: &Ui, tabs: &[TabView], now: f64) -> Option<Slot> {
        let p = self.pending?;
        let left = PENDING - (now - p.since);
        let from = tabs.iter().position(|t| t.id == p.tab);
        match from {
            Some(from) if left > 0.0 && from != p.to && p.to < tabs.len() => {
                ui.ctx()
                    .request_repaint_after(Duration::from_secs_f64(left));
                let gap = if p.to > from { p.to + 1 } else { p.to };
                Some(Slot { dragged: from, gap })
            }
            _ => {
                self.pending = None;
                None
            }
        }
    }

    /// Paints the open slot at `at` into the reserved shapes, and the empty
    /// space's outline when the pointer (`over`) is on it.
    fn paint_slot(&mut self, ui: &Ui, bar: &Bar<'_>, at: Rect, over: Over) {
        let painter = &bar.painter;
        rounded_outline(at.shrink(0.5), f32::from(RADIUS), &mut self.outline);
        let stroke = Stroke::new(1.0, slot_color(bar.colors));
        self.dashes.clear();
        Shape::dashed_line_many(&self.outline, stroke, DASH, DASH_GAP, &mut self.dashes);
        let (first, count) = self.reserved.unwrap_or((0, 0));
        // The last reserved shape is the empty space's outline.
        let dashes = count.saturating_sub(1);
        for (k, dash) in self.dashes.drain(..).enumerate() {
            if k < dashes {
                painter.set(ShapeIdx(first + k), dash);
            } else {
                painter.add(dash);
            }
        }
        if !bar.space.contains(over.pos) {
            return;
        }
        // Right of the slot, which ends the reflowed rows (Wrap), or of
        // "+ New ▾" (Scroll), to the end of the space.
        let left = if bar.bounds.wrap {
            at.right() + GAP
        } else {
            bar.space.left()
        };
        let empty = Rect::from_x_y_ranges(left..=bar.space.right(), at.y_range());
        if !empty.is_positive() {
            return;
        }
        let outline = Shape::rect_stroke(
            empty,
            CornerRadius::same(RADIUS),
            (1.0, ui.visuals().selection.stroke.color),
            egui::StrokeKind::Inside,
        );
        if bar.bounds.wrap && count > 0 {
            painter.set(ShapeIdx(first + dashes), outline);
        } else {
            // Scroll style's space is outside the scrolling part.
            ui.painter().add(outline);
        }
    }
}

/// Moves each tab's shapes from where it rests to `drawn_at` its index;
/// the `dragged` tab's go too when `shown` (a drop's order), or are cleared.
fn move_tabs(
    ui: &Ui,
    bar: &Bar<'_>,
    dragged: usize,
    shown: bool,
    drawn_at: &dyn Fn(usize) -> Pos2,
) {
    let layer = bar.painter.layer_id();
    ui.ctx().graphics_mut(|g| {
        let list = g.entry(layer);
        for (i, p) in bar.placed.iter().enumerate() {
            let (start, end) = p.shapes;
            if i == dragged && !shown {
                for k in start..end {
                    list.reset_shape(ShapeIdx(k));
                }
                continue;
            }
            let delta = drawn_at(i) - p.rect.min;
            if delta != Vec2::ZERO {
                for k in start..end {
                    list.mutate_shape(ShapeIdx(k), |cs| cs.shape.translate(delta));
                }
            }
        }
    });
}

/// The scroll offset (Scroll style's, now `offset`) that brings `slot`
/// wholly into `view`, the rows' scrolling part; `None` when it is in view.
fn offset_to_show(slot: Rect, view: Rect, offset: f32) -> Option<f32> {
    // Half a point of slack: a slot that ends on the edge is in view.
    let delta = if slot.right() > view.right() + 0.5 {
        slot.right() - view.right()
    } else if slot.left() < view.left() - 0.5 {
        slot.left() - view.left()
    } else {
        return None;
    };
    Some((offset + delta).max(0.0))
}

/// Paints the floating copy of a dragged tab at `rect`, a little
/// translucent, on a layer above the bar.
fn paint_floating(
    ctx: &egui::Context,
    rect: Rect,
    face: &TabFace<'_>,
    font: &FontId,
    colors: &ChromeColors,
) {
    let layer = egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("jetty-tab-drag"));
    let mut painter = ctx.layer_painter(layer);
    painter.multiply_opacity(FLOAT_OPACITY);
    paint_tab_face(&painter, rect, face, true, font, colors);
    if let Some(m) = &face.marker {
        draw_marker(&painter, marker_slot(rect), m);
    }
}

/// The open slot's outline colour: muted, a little quieter than `dim`.
pub(super) fn slot_color(colors: &ChromeColors) -> Color32 {
    colors.dim.lerp_to_gamma(colors.bg, SLOT_FADE)
}

/// The closed outline of `rect` with corners of `radius`, each
/// [`CORNER_STEPS`] segments, clockwise from the top edge; into `out`,
/// which is cleared first.
fn rounded_outline(rect: Rect, radius: f32, out: &mut Vec<Pos2>) {
    out.clear();
    let r = radius
        .min(rect.width() / 2.0)
        .min(rect.height() / 2.0)
        .max(0.0);
    // Each corner's centre and the angle its arc starts at.
    let corners = [
        (pos2(rect.right() - r, rect.top() + r), -FRAC_PI_2),
        (pos2(rect.right() - r, rect.bottom() - r), 0.0),
        (pos2(rect.left() + r, rect.bottom() - r), FRAC_PI_2),
        (pos2(rect.left() + r, rect.top() + r), PI),
    ];
    for (centre, start) in corners {
        for k in 0..=CORNER_STEPS {
            let a = start + FRAC_PI_2 * f32::from(k) / f32::from(CORNER_STEPS);
            out.push(centre + r * vec2(a.cos(), a.sin()));
        }
    }
    if let Some(&first) = out.first() {
        out.push(first);
    }
}
