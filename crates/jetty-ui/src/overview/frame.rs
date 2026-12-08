//! The overlay's frame over the pane area: where its parts go, and drawing
//! them (an opaque fill that takes every click, the chips, the rows, the
//! preview and the row menu).

use egui::{Color32, Id, Order, Rect, Sense, pos2};

use super::overlay::{Focus, OverviewState};
use super::preview;

/// Height of the filter chips' row, in points.
const CHIPS_H: f32 = 28.0;
/// Height of the preview's heading, in points.
const TITLE_H: f32 = 22.0;
/// Space around and between the parts, in points.
const GAP: f32 = 8.0;

/// Where the overlay's parts go over the pane area.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct OverlayRects {
    /// The whole overlay: the pane area.
    pub(crate) whole: Rect,
    chips: Rect,
    list: Rect,
    title: Rect,
    /// The preview pane (the grid goes inside, padded like a pane).
    pub(crate) preview: Rect,
}

/// The overlay's layout over the pane area `area`: the chips across the
/// top, the rows on the left (40%, 200 to 420 points), the preview on the
/// right with its heading.
pub(crate) fn layout(area: Rect) -> OverlayRects {
    let inner = area.shrink(GAP);
    let right_of = |x: f32| x.min(inner.right()).max(inner.left());
    let below = |y: f32| y.min(inner.bottom()).max(inner.top());
    let chips = Rect::from_min_max(inner.min, pos2(inner.right(), below(inner.top() + CHIPS_H)));
    let top = below(chips.bottom() + GAP);
    let list_w = (inner.width() * 0.4).clamp(200.0, 420.0);
    let list = Rect::from_min_max(
        pos2(inner.left(), top),
        pos2(right_of(inner.left() + list_w), inner.bottom()),
    );
    let left = right_of(list.right() + GAP);
    let title = Rect::from_min_max(pos2(left, top), pos2(inner.right(), below(top + TITLE_H)));
    let preview = Rect::from_min_max(pos2(left, title.bottom()), inner.max);
    OverlayRects {
        whole: area,
        chips,
        list,
        title,
        preview,
    }
}

/// Draws the overlay over the pane area: an opaque fill that takes every
/// click (nothing reaches the panes below), the chips, the rows, the
/// preview (its grid in `grid`, prepared by the window, on `bg`) and the
/// row menu. Clicking a part moves the keyboard there.
pub(crate) fn draw(
    ctx: &egui::Context,
    s: &mut OverviewState,
    r: &OverlayRects,
    grid: Option<Rect>,
    bg: Color32,
    has_workspace: bool,
) {
    egui::Area::new(Id::unique("jetty-overview"))
        .order(Order::Middle)
        .fixed_pos(r.whole.min)
        .constrain(false)
        .show(ctx, |ui| {
            ui.set_clip_rect(r.whole);
            let fill = ui.visuals().panel_fill;
            ui.painter().rect_filled(r.whole, 0.0, fill);
            // Allocated, so the area is as large as the pane area and is the
            // topmost layer everywhere over it.
            let back = ui.allocate_rect(r.whole, Sense::click());
            let on_preview = back
                .interact_pointer_pos()
                .is_some_and(|p| r.title.union(r.preview).contains(p));
            if back.clicked() && on_preview {
                s.focus = Focus::Preview;
                s.menu = None;
            }
            super::list::chips(ui, r.chips, s);
            super::list::rows(ui, r.list, s, has_workspace);
            let grid = grid.filter(|_| s.preview.is_some());
            let empty = s
                .preview
                .is_none()
                .then_some("Select a terminal to preview it.");
            preview::draw(
                ui,
                r.title,
                grid,
                empty.unwrap_or(&s.title),
                s.focus == Focus::Preview,
                bg,
            );
        });
    super::list::menu(ctx, s, has_workspace);
}
