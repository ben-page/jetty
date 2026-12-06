//! The tab bar: row layout (pure, tested) and the egui widget.
//!
//! Click selects a tab, middle-click closes it, dragging one onto another
//! moves it there, right-click opens the tab menu, and "+" opens a new tab.
//! A tab dragged out of the window carries a [`TabDrag`] payload; the app
//! decides what its release means (see [`crate::tab_drag`]).

use egui::{Align2, Color32, CornerRadius, FontId, Rect, Sense, TextStyle, Ui, vec2};
use jetty_config::TabStyle;
use jetty_protocol::{TabId, TabView};

use crate::menus::{Command, tab_menu};

/// Tab height, in points.
const TAB_H: f32 = 24.0;
/// Horizontal padding inside a tab.
const PAD: f32 = 10.0;
/// Gap after each tab.
const GAP: f32 = 2.0;
/// Width of the "+" button.
const PLUS_W: f32 = 26.0;
/// Titles longer than this many characters are cut with an ellipsis.
const MAX_TITLE: usize = 32;

/// The drag-and-drop payload of a dragged tab.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TabDrag {
    /// The tab's index in the bar.
    pub index: usize,
    /// The tab.
    pub tab: TabId,
}

/// What the tab bar reports for a frame.
pub struct TabBarResponse {
    /// The command the user gave the tab bar, if any.
    pub picked: Option<Command>,
}

/// Draws the tab bar. `tab_rects` is cleared and refilled with where each
/// tab was drawn, in index order; the caller keeps it between frames so its
/// capacity is reused.
pub fn tab_bar(
    ui: &mut Ui,
    tabs: &[TabView],
    active: usize,
    style: TabStyle,
    tab_rects: &mut Vec<Rect>,
) -> TabBarResponse {
    let font = TextStyle::Button.resolve(ui.style());
    let titles: Vec<String> = tabs.iter().map(|t| short_title(&t.title)).collect();
    let widths: Vec<f32> = titles
        .iter()
        .map(|t| text_width(ui, t, &font) + 2.0 * PAD + GAP)
        .collect();
    let available = (ui.available_width() - PLUS_W).max(1.0);
    let rows = tab_rows(&widths, available, style);
    let mut picked = None;
    tab_rects.clear();
    let mut draw_rows = |ui: &mut Ui| {
        for (r, row) in rows.iter().enumerate() {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                for &i in row {
                    let tab = TabInput {
                        index: i,
                        id: tabs[i].id,
                        title: &titles[i],
                        full_title: &tabs[i].title,
                        width: widths[i] - GAP,
                        active: i == active,
                        count: tabs.len(),
                    };
                    let (rect, c) = draw_tab(ui, &tab, &font);
                    tab_rects.push(rect);
                    if c.is_some() {
                        picked = c;
                    }
                    ui.add_space(GAP);
                }
                if r + 1 == rows.len() && plus_button(ui) {
                    picked = Some(Command::NewTab);
                }
            });
        }
        if rows.is_empty() && plus_button(ui) {
            picked = Some(Command::NewTab);
        }
    };
    if style == TabStyle::Scroll {
        egui::ScrollArea::horizontal()
            .auto_shrink([false, true])
            .show(ui, |ui| draw_rows(ui));
    } else {
        draw_rows(ui);
    }
    TabBarResponse { picked }
}

struct TabInput<'a> {
    index: usize,
    id: TabId,
    title: &'a str,
    full_title: &'a str,
    width: f32,
    active: bool,
    count: usize,
}

/// Draws one tab; returns its rect and the command given to it, if any.
fn draw_tab(ui: &mut Ui, tab: &TabInput<'_>, font: &FontId) -> (Rect, Option<Command>) {
    let (rect, resp) = ui.allocate_exact_size(vec2(tab.width, TAB_H), Sense::CLICK | Sense::DRAG);
    let visuals = ui.visuals();
    let fill = if tab.active {
        visuals.widgets.active.weak_bg_fill
    } else if resp.hovered() {
        visuals.widgets.hovered.weak_bg_fill
    } else {
        visuals.widgets.inactive.weak_bg_fill
    };
    let text_color = if tab.active {
        visuals.strong_text_color()
    } else {
        visuals.text_color()
    };
    let painter = ui.painter();
    painter.rect_filled(rect, CornerRadius::same(4), fill);
    if tab.active {
        let accent = visuals.selection.bg_fill;
        let bar = egui::Rect::from_min_max(
            egui::pos2(rect.left() + 4.0, rect.bottom() - 2.0),
            egui::pos2(rect.right() - 4.0, rect.bottom()),
        );
        painter.rect_filled(bar, CornerRadius::ZERO, accent);
    }
    painter.text(
        egui::pos2(rect.left() + PAD, rect.center().y),
        Align2::LEFT_CENTER,
        tab.title,
        font.clone(),
        text_color,
    );

    let mut picked = None;
    if resp.clicked() {
        picked = Some(Command::SelectTab(tab.index));
    }
    if resp.middle_clicked() {
        picked = Some(Command::CloseTab(tab.index));
    }
    resp.dnd_set_drag_payload(TabDrag {
        index: tab.index,
        tab: tab.id,
    });
    if let Some(drag) = resp.dnd_release_payload::<TabDrag>()
        && drag.index != tab.index
    {
        picked = Some(Command::MoveTab {
            from: drag.index,
            to: tab.index,
        });
    }
    if resp
        .dnd_hover_payload::<TabDrag>()
        .is_some_and(|d| d.index != tab.index)
    {
        ui.painter().rect_stroke(
            rect,
            CornerRadius::same(4),
            (1.0, ui.visuals().selection.stroke.color),
            egui::StrokeKind::Inside,
        );
    }
    if tab.title != tab.full_title {
        resp.clone().on_hover_text(tab.full_title);
    }
    resp.context_menu(|ui| {
        if let Some(c) = tab_menu(ui, tab.index, tab.count) {
            picked = Some(c);
        }
    });
    (rect, picked)
}

fn plus_button(ui: &mut Ui) -> bool {
    ui.add_sized(vec2(PLUS_W, TAB_H), egui::Button::new("+").frame(false))
        .on_hover_text("New Tab")
        .clicked()
}

fn text_width(ui: &Ui, text: &str, font: &FontId) -> f32 {
    ui.painter()
        .layout_no_wrap(text.to_owned(), font.clone(), Color32::WHITE)
        .size()
        .x
}

/// The title cut to [`MAX_TITLE`] characters; an empty title shows as "Terminal".
fn short_title(title: &str) -> String {
    if title.is_empty() {
        return "Terminal".to_owned();
    }
    match title.char_indices().nth(MAX_TITLE) {
        Some((cut, _)) => format!("{}…", &title[..cut]),
        None => title.to_owned(),
    }
}

/// Splits tabs of the given widths into rows for a bar `available` wide.
///
/// `Wrap` fills rows greedily, left to right; a tab wider than the bar gets
/// a row of its own. `Scroll` keeps every tab on one row (the bar scrolls).
/// No tabs gives no rows.
#[must_use]
pub fn tab_rows(widths: &[f32], available: f32, style: TabStyle) -> Vec<Vec<usize>> {
    if widths.is_empty() {
        return Vec::new();
    }
    if style == TabStyle::Scroll {
        return vec![(0..widths.len()).collect()];
    }
    let mut rows: Vec<Vec<usize>> = Vec::new();
    let mut row: Vec<usize> = Vec::new();
    let mut used = 0.0;
    for (i, &w) in widths.iter().enumerate() {
        if !row.is_empty() && used + w > available {
            rows.push(std::mem::take(&mut row));
            used = 0.0;
        }
        row.push(i);
        used += w;
    }
    rows.push(row);
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wrap_puts_overflow_on_next_row() {
        assert_eq!(
            tab_rows(&[50.0, 50.0, 50.0], 120.0, TabStyle::Wrap),
            vec![vec![0, 1], vec![2]]
        );
        // An exact fit stays on the row.
        assert_eq!(
            tab_rows(&[60.0, 60.0], 120.0, TabStyle::Wrap),
            vec![vec![0, 1]]
        );
        // A tab wider than the bar gets a row of its own.
        assert_eq!(
            tab_rows(&[50.0, 300.0, 50.0], 120.0, TabStyle::Wrap),
            vec![vec![0], vec![1], vec![2]]
        );
    }

    #[test]
    fn scroll_style_is_single_row() {
        assert_eq!(
            tab_rows(&[50.0; 5], 120.0, TabStyle::Scroll),
            vec![vec![0, 1, 2, 3, 4]]
        );
    }

    #[test]
    fn long_titles_are_cut_and_empty_ones_named() {
        assert_eq!(short_title(""), "Terminal");
        assert_eq!(short_title("zsh"), "zsh");
        let long = "é".repeat(40);
        let cut = short_title(&long);
        assert_eq!(cut.chars().count(), MAX_TITLE + 1);
        assert!(cut.ends_with('…'));
    }

    #[test]
    fn no_tabs_give_no_rows() {
        assert_eq!(
            tab_rows(&[], 100.0, TabStyle::Wrap),
            Vec::<Vec<usize>>::new()
        );
        assert_eq!(
            tab_rows(&[], 100.0, TabStyle::Scroll),
            Vec::<Vec<usize>>::new()
        );
    }
}
