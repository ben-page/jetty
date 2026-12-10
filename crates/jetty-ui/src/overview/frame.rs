//! The overlay's frame: where its parts go, and drawing them. In a window
//! with a workspace the Overview is a centred panel over a dimmed window (a
//! scrim that takes every click; a click on it outside the panel closes the
//! Overview, unless it dismisses an open menu); in a window with no workspace it fills the pane area, since
//! there is nothing behind it. Inside the panel: the toolbar across the top,
//! the rows on the left with the footer under them, the preview on the
//! right. Space and fill separate the parts, never lines.

use egui::{Color32, CornerRadius, Id, Order, Rect, Sense, Shadow, pos2};
use jetty_config::RowLayout;

use super::list;
use super::overlay::{Effect, Focus, OverviewState};
use super::preview;
use crate::chrome::ChromeColors;

/// Height of the toolbar's row, in points.
const TOOLBAR_H: f32 = 32.0;
/// Height of the footer's row under the list, in points.
const FOOTER_H: f32 = 36.0;
/// Height of the preview's heading, in points.
const TITLE_H: f32 = 26.0;
/// Space between the panel's edge and its parts, in points.
const PAD: f32 = 16.0;
/// Space between the toolbar and what is under it, in points.
const GAP: f32 = 12.0;
/// Space between the list and the preview, in points.
const SPLIT_GAP: f32 = 20.0;
/// The least margin around the panel, in points.
const MARGIN: f32 = 12.0;
/// The margin's share of the window's width and height on each side (the
/// panel's share is 80%), where it is more than [`MARGIN`].
const MARGIN_SHARE: f32 = 0.1;
/// The panel's corner radius, in points.
const RADIUS: u8 = 12;
/// The scrim's opacity (black, out of 255): about 50%.
const SCRIM_ALPHA: u8 = 128;
/// The panel's soft shadow.
const SHADOW: Shadow = Shadow {
    offset: [0, 8],
    blur: 28,
    spread: 0,
    color: Color32::from_black_alpha(90),
};

/// Where the overlay's parts go.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct OverlayRects {
    /// The dimmed window behind the panel; `None` in a window with no
    /// workspace (nothing is behind it).
    pub(crate) scrim: Option<Rect>,
    /// The panel.
    pub(crate) panel: Rect,
    toolbar: Rect,
    /// The rows.
    pub(crate) list: Rect,
    /// The row under the list where Clear all goes.
    pub(crate) footer: Rect,
    title: Rect,
    /// The preview pane (the grid goes inside, padded like a pane).
    pub(crate) preview: Rect,
}

/// The margin around the panel along an axis `size` points long: a tenth
/// of it, and at least [`MARGIN`]. Continuous, so a bigger window never
/// gets a smaller panel.
fn panel_margin(size: f32) -> f32 {
    (size * MARGIN_SHARE).max(MARGIN)
}

/// The list's width for the panel's inner width `inner`: half of it, 280
/// to 640 points, and never wider than `inner`.
fn list_width(inner: f32) -> f32 {
    (inner * 0.5).clamp(280.0, 640.0).min(inner)
}

/// The overlay's layout. With a workspace: a scrim over the whole `window`
/// and the panel centred in it, inset by [`panel_margin`] on each axis (80%
/// of the window, less in a tiny one). Without: no scrim, and the panel is the
/// `pane_area`. Inside the panel the toolbar runs across the top; the list
/// takes the left (see [`list_width`]) with the footer under it, and the
/// preview's heading and grid the rest, full height below the toolbar.
pub(crate) fn layout(window: Rect, pane_area: Rect, has_workspace: bool) -> OverlayRects {
    let (scrim, panel) = if has_workspace {
        let panel = window.shrink2(egui::vec2(
            panel_margin(window.width()),
            panel_margin(window.height()),
        ));
        (Some(window), panel)
    } else {
        (None, pane_area)
    };
    let inner = panel.shrink(PAD);
    let right_of = |x: f32| x.min(inner.right()).max(inner.left());
    let below = |y: f32| y.min(inner.bottom()).max(inner.top());
    let toolbar = Rect::from_min_max(
        inner.min,
        pos2(inner.right(), below(inner.top() + TOOLBAR_H)),
    );
    let top = below(toolbar.bottom() + GAP);
    let list_right = right_of(inner.left() + list_width(inner.width()));
    let footer_top = below(inner.bottom() - FOOTER_H).max(top);
    let list = Rect::from_min_max(pos2(inner.left(), top), pos2(list_right, footer_top));
    let footer = Rect::from_min_max(
        pos2(inner.left(), footer_top),
        pos2(list_right, inner.bottom()),
    );
    let left = right_of(list_right + SPLIT_GAP);
    let title = Rect::from_min_max(pos2(left, top), pos2(inner.right(), below(top + TITLE_H)));
    let preview = Rect::from_min_max(pos2(left, title.bottom()), inner.max);
    OverlayRects {
        scrim,
        panel,
        toolbar,
        list,
        footer,
        title,
        preview,
    }
}

/// How the overlay looks: the window's colours and the rows setting.
pub(crate) struct Look {
    /// The chrome's colours (the panel's fill, text).
    pub(crate) chrome: ChromeColors,
    /// The terminal background the preview's grid sits on.
    pub(crate) bg: Color32,
    /// `[overview] rows`.
    pub(crate) rows: RowLayout,
}

/// Draws the overlay: the scrim (taking every click: one outside the panel
/// closes the Overview, unless it dismisses an open menu), the panel, the toolbar, the rows, the footer, the
/// preview (its grid in `grid`, prepared by the window) and the row menu.
/// Clicking a part moves the keyboard there.
pub(crate) fn draw(
    ctx: &egui::Context,
    s: &mut OverviewState,
    r: &OverlayRects,
    grid: Option<Rect>,
    look: &Look,
    has_workspace: bool,
) {
    s.set_lines(list::lines(look.rows, r.list.width()));
    let whole = r.scrim.unwrap_or(r.panel);
    egui::Area::new(Id::unique("jetty-overview"))
        .order(Order::Middle)
        .fixed_pos(whole.min)
        .constrain(false)
        .show(ctx, |ui| {
            ui.set_clip_rect(whole);
            let painter = ui.painter();
            if r.scrim.is_some() {
                painter.rect_filled(whole, 0.0, Color32::from_black_alpha(SCRIM_ALPHA));
                painter.add(SHADOW.as_shape(r.panel, CornerRadius::same(RADIUS)));
                painter.rect_filled(r.panel, CornerRadius::same(RADIUS), look.chrome.bg);
            } else {
                painter.rect_filled(r.panel, 0.0, look.chrome.bg);
            }
            // Allocated first, so the parts drawn after it take their own
            // clicks and this takes every other one (nothing reaches the
            // window below). A click that dismisses the row menu or a popup
            // (the Show menu, drawn later this frame) does only that.
            let menu_open = s.menu.is_some() || egui::Popup::is_any_open(ctx);
            let back = ui.allocate_rect(whole, Sense::click());
            if back.clicked()
                && let Some(p) = back.interact_pointer_pos()
            {
                if !r.panel.contains(p) {
                    if !menu_open {
                        s.effects.push(Effect::Close);
                    }
                } else if r.title.union(r.preview).contains(p) {
                    s.focus = Focus::Preview;
                    s.menu = None;
                }
            }
            list::toolbar(ui, r.toolbar, s, &look.chrome);
            list::rows(ui, r.list, s, has_workspace, &look.chrome);
            list::footer(ui, r.footer, s);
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
                look.bg,
            );
        });
    list::menu(ctx, s, has_workspace);
}

#[cfg(test)]
mod tests {
    use egui::vec2;

    use super::*;

    fn window(w: f32, h: f32) -> Rect {
        Rect::from_min_size(pos2(0.0, 0.0), vec2(w, h))
    }

    /// A pane area under a menu bar and a tab bar.
    fn panes(w: f32, h: f32) -> Rect {
        Rect::from_min_max(pos2(0.0, 60.0), pos2(w, h))
    }

    #[test]
    fn panel_is_centred_at_80_percent() {
        let win = window(1280.0, 800.0);
        let r = layout(win, panes(1280.0, 800.0), true);
        assert_eq!(r.scrim, Some(win));
        assert_eq!(
            r.panel,
            Rect::from_min_size(pos2(128.0, 80.0), vec2(1024.0, 640.0))
        );
    }

    #[test]
    fn panel_margin_is_a_tenth_of_each_axis_and_at_least_12_points() {
        assert!((panel_margin(1280.0) - 128.0).abs() < 0.01);
        assert!((panel_margin(600.0) - 60.0).abs() < 0.01);
        assert!((panel_margin(100.0) - 12.0).abs() < f32::EPSILON);
        let win = window(600.0, 90.0);
        let r = layout(win, panes(600.0, 90.0), true);
        assert_eq!(r.scrim, Some(win));
        assert_eq!(
            r.panel,
            Rect::from_min_max(pos2(60.0, 12.0), pos2(540.0, 78.0))
        );
    }

    #[test]
    fn the_panel_never_shrinks_as_the_window_grows() {
        // No size threshold: across every width and height (the old 640×420
        // boundary included) a bigger window never gets a smaller panel.
        let mut last = Rect::NOTHING.size();
        for w in (40..=2000).step_by(1) {
            #[allow(clippy::cast_precision_loss)]
            let w = w as f32;
            let p = layout(window(w, w * 0.6), panes(w, w * 0.6), true).panel;
            assert!(p.width() >= last.x && p.height() >= last.y, "{w}: {p:?}");
            last = p.size();
        }
        let at = |w: f32, h: f32| layout(window(w, h), panes(w, h), true).panel.size();
        assert!(at(640.0, 500.0).x >= at(639.0, 500.0).x);
        assert!(at(800.0, 420.0).y >= at(800.0, 419.0).y);
    }

    #[test]
    fn empty_window_has_no_scrim() {
        let area = panes(1280.0, 800.0);
        let r = layout(window(1280.0, 800.0), area, false);
        assert_eq!(r.scrim, None);
        assert_eq!(r.panel, area);
    }

    #[test]
    fn list_is_half_the_panel_clamped() {
        assert!((list_width(400.0) - 280.0).abs() < f32::EPSILON);
        assert!((list_width(2000.0) - 640.0).abs() < f32::EPSILON);
        assert!((list_width(260.0) - 260.0).abs() < f32::EPSILON);
        assert!((list_width(1000.0) - 500.0).abs() < f32::EPSILON);
        // In the layout: the default window's list is half the panel's
        // inner width; the footer sits under it, the preview beside both.
        let r = layout(window(1280.0, 800.0), panes(1280.0, 800.0), true);
        let inner = r.panel.shrink(PAD);
        assert!((r.list.width() - inner.width() * 0.5).abs() < 0.01);
        assert!((r.footer.top() - r.list.bottom()).abs() < f32::EPSILON);
        assert!((r.footer.width() - r.list.width()).abs() < f32::EPSILON);
        assert!(r.preview.left() > r.list.right());
        assert!(r.title.top() >= r.toolbar.bottom());
        assert!(r.list.top() >= r.toolbar.bottom());
        assert!(r.panel.contains_rect(r.preview));
    }
}
