//! The list side of the overlay: the toolbar, the rows, the footer and the
//! row menu, and the text they show (built with the rows, so drawing formats
//! nothing). Row tops are built with the texts and again when the line mode
//! changes, never per frame.

use std::ops::Range;

use egui::text::{LayoutJob, TextWrapping};
use egui::{
    Align, Align2, Color32, CornerRadius, FontId, Id, Layout, Order, Painter, Pos2, Rect, Sense,
    Shape, Stroke, StrokeKind, Ui, UiBuilder, pos2, vec2,
};
use jetty_config::RowLayout;
use jetty_protocol::{AttentionView, OverviewView, StatusView};

use super::actions::RowAction;
use super::card::{self, RowLook};
pub(super) use super::card::{CARD_GAP, CARD_PAD, CardPart};
use super::model::{GroupBy, Place, Row, StateFilter};
use super::overlay::{Effect, Focus, OverviewState, SHOW_FILTERS, ToolbarItem, key_of};
use crate::chrome::ChromeColors;
use crate::input_router::ClickCounter;
use crate::status::{Marker, marker};

/// A row's height, in points: every row but a status-view terminal's or a
/// workspace header's in two-line mode.
pub(super) const ROW_H: f32 = 24.0;
/// A status-view terminal row's or a workspace header's height in two-line
/// mode, in points.
pub(super) const ROW2_H: f32 = 38.0;
/// Indentation per depth level, in points.
const INDENT: f32 = 16.0;
/// Room for a fold triangle or a status marker, in points.
const ICON_W: f32 = 14.0;
/// A status marker's radius, in points.
const MARK_R: f32 = 4.0;
/// The list width from which `auto` rows take one line, in points.
const ONE_LINE_MIN: f32 = 520.0;
/// The longest folder a row shows, in characters (cut from the left).
const FOLDER_CHARS: usize = 32;
/// The one-line row's folder and branch columns, as shares of its width.
const FOLDER_SHARE: f32 = 0.35;
const BRANCH_SHARE: f32 = 0.20;
/// Space between a row's text columns, in points.
const COL_GAP: f32 = 12.0;
/// Space between a row's text and its right edge, in points.
const EDGE: f32 = 8.0;
/// The search box's height, in points.
const SEARCH_H: f32 = 28.0;
/// The search box's width range, in points.
const SEARCH_W: (f32, f32) = (160.0, 300.0);

/// What a row shows, built with the rows.
#[derive(Debug, Default)]
pub(super) struct RowText {
    /// Indentation level: sections 0, terminals 1, terminals in a group 2;
    /// the status view's headings and terminals 0.
    pub(super) depth: u8,
    /// The text on the left.
    pub(super) main: String,
    /// The muted text: on the right (place, branch and marks, a closed
    /// session's folder), or after a heading (its count).
    pub(super) detail: String,
    /// The preview's heading when this row is previewed.
    pub(super) heading: String,
    /// A terminal of the status view: one line with columns or two lines.
    pub(super) by_status: bool,
    /// The status view's dim `workspace ›` before the title.
    pub(super) prefix: String,
    /// The status view's folder (`~` for home, cut from the left).
    pub(super) folder: String,
    /// The status view's branch (empty without git context).
    pub(super) branch: String,
    /// The second line in two-line mode: a status-view terminal's
    /// workspace · folder · branch, a workspace header's repo line · place;
    /// the missing parts left out.
    pub(super) sub: String,
    /// A workspace header's repo line (see `model::repo_line`).
    pub(super) repo: String,
    /// Where the row sits in its workspace's card.
    pub(super) card: CardPart,
    /// A [`CARD_GAP`] goes above the row.
    pub(super) gap: bool,
    /// The workspace view's status word at the right (none when idle).
    pub(super) status_word: Option<&'static str>,
}

/// The heading of a status in the status grouping.
pub(super) fn status_heading(status: StatusView) -> &'static str {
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

/// Whether rows take one line: always or never when the user says so,
/// else (`auto`) when the list is at least 520 points wide.
pub(super) fn one_line(layout: RowLayout, list_w: f32) -> bool {
    match layout {
        RowLayout::OneLine => true,
        RowLayout::TwoLine => false,
        _ => list_w >= ONE_LINE_MIN,
    }
}

/// Which rows take two lines.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Lines {
    /// Status-view terminals: as the `[overview] rows` setting says.
    pub(super) status: bool,
    /// Workspace headers: whenever the list is narrow, whatever the setting
    /// (the header line would not fit).
    pub(super) header: bool,
}

/// Which rows take two lines in a list `list_w` points wide under the
/// `[overview] rows` setting `layout`: status-view terminals unless
/// [`one_line`]; workspace headers under 520 points, whatever `layout` says.
pub(super) fn lines(layout: RowLayout, list_w: f32) -> Lines {
    Lines {
        status: !one_line(layout, list_w),
        header: list_w < ONE_LINE_MIN,
    }
}

/// `cwd` for a row: under `home` it starts with `~`; longer than
/// `max_chars` characters it is `…` and its last `max_chars - 1`.
pub(super) fn short_folder(cwd: &str, home: Option<&str>, max_chars: usize) -> String {
    // `/home/u` matches `/home/u` and `/home/u/…`, never `/home/user2`; a
    // home of `/` would match everything, so it never shortens.
    let rest = home
        .map(|h| h.trim_end_matches('/'))
        .filter(|h| !h.is_empty())
        .and_then(|h| cwd.strip_prefix(h))
        .filter(|r| r.is_empty() || r.starts_with('/'));
    let path = rest.map_or_else(|| cwd.to_owned(), |r| format!("~{r}"));
    let n = path.chars().count();
    if n <= max_chars {
        return path;
    }
    let Some(keep) = max_chars.checked_sub(1) else {
        return String::new();
    };
    let mut out = String::from('\u{2026}');
    out.extend(path.chars().skip(n - keep));
    out
}

/// A workspace header's text: its name, its place (`this window`,
/// `window N`, `detached`), its repo line, and the two-line header's second
/// line, `repo line · place` (`branch · place` for a `· branch` line).
fn header_text(t: &mut RowText, name: &str, repo_line: &str, place: Place, here: bool) {
    name.clone_into(&mut t.main);
    t.detail = match place {
        Place::Window(_) if here => "this window".to_owned(),
        Place::Window(w) => format!("window {}", w.0),
        Place::Detached => "detached".to_owned(),
    };
    repo_line.clone_into(&mut t.repo);
    // On its own line, `· branch` loses its leading dot.
    let repo = repo_line.trim_start_matches('\u{b7}').trim_start();
    t.sub = if repo.is_empty() {
        t.detail.clone()
    } else {
        format!("{repo} \u{b7} {}", t.detail)
    };
}

/// Each row's text and card part, in row order; `home` is the user's home
/// folder.
pub(super) fn texts(rows: &[Row], home: Option<&str>) -> Vec<RowText> {
    // Terminals after a status heading are the status view's.
    let mut by_status = false;
    rows.iter()
        .zip(card::card_parts(rows))
        .map(|(r, (card, gap))| {
            let mut t = RowText::default();
            match r {
                Row::Notice { text } => t.main.clone_from(text),
                Row::Workspace {
                    name,
                    repo_line,
                    place,
                    here,
                    ..
                } => {
                    by_status = false;
                    header_text(&mut t, name, repo_line, *place, *here);
                }
                Row::Group { label } => {
                    t.depth = 1;
                    t.main.clone_from(label);
                }
                Row::StatusHeader { status, count } => {
                    by_status = true;
                    status_heading(*status).clone_into(&mut t.main);
                    t.detail = count.to_string();
                }
                Row::QuietHeader { count, .. } => {
                    by_status = true;
                    "Quiet".clone_into(&mut t.main);
                    t.detail = count.to_string();
                }
                Row::Terminal {
                    title,
                    ws_name,
                    folder,
                    status,
                    branch,
                    attention,
                    grouped,
                    ..
                } => {
                    t.main.clone_from(title);
                    if !ws_name.is_empty() {
                        t.heading = format!("{title} \u{2014} {ws_name}");
                    }
                    if by_status {
                        t.by_status = true;
                        t.prefix = format!("{ws_name} \u{203a}");
                        t.folder = folder
                            .as_deref()
                            .map_or_else(String::new, |f| short_folder(f, home, FOLDER_CHARS));
                        t.branch = branch.clone().unwrap_or_default();
                        let parts = [ws_name.as_str(), &t.folder, &t.branch];
                        t.sub = parts
                            .iter()
                            .filter(|p| !p.is_empty())
                            .copied()
                            .collect::<Vec<_>>()
                            .join(" \u{b7} ");
                    } else {
                        t.depth = if *grouped { 2 } else { 1 };
                        let mut parts: Vec<&str> = Vec::new();
                        if let Some(b) = branch {
                            parts.push(b);
                        }
                        match attention {
                            AttentionView::Muted => parts.push("muted"),
                            AttentionView::Watched => parts.push("watched"),
                            _ => {}
                        }
                        t.detail = parts.join("  ");
                        t.status_word = marker(*status).map(|m| m.label);
                    }
                }
                Row::ClosedHeader { count, .. } => {
                    by_status = false;
                    t.main = format!("Recently Closed ({count})");
                }
                Row::Closed { title, cwd, .. } => {
                    t.depth = 1;
                    t.main.clone_from(title);
                    t.detail = cwd
                        .as_deref()
                        .map_or_else(String::new, |f| short_folder(f, home, FOLDER_CHARS));
                }
            }
            if t.heading.is_empty() {
                t.heading.clone_from(&t.main);
            }
            t.card = card;
            t.gap = gap;
            t
        })
        .collect()
}

/// Whether a row takes two lines under `lines`.
fn two_lines(t: &RowText, lines: Lines) -> bool {
    (t.by_status && lines.status) || (t.card.is_header() && lines.header)
}

/// A row's height: [`ROW2_H`] when it takes two lines (see [`Lines`]),
/// else [`ROW_H`]; plus a [`CARD_GAP`] above the row when it has one, and
/// [`CARD_PAD`] under a card's last row.
fn row_height(t: &RowText, lines: Lines) -> f32 {
    let line = if two_lines(t, lines) { ROW2_H } else { ROW_H };
    let gap = if t.gap { CARD_GAP } else { 0.0 };
    let pad = if t.card == CardPart::Last {
        CARD_PAD
    } else {
        0.0
    };
    gap + line + pad
}

/// Each row's top in the list, in row order, then the list's height (one
/// more entry than rows), into `tops`.
pub(super) fn row_tops(texts: &[RowText], lines: Lines, tops: &mut Vec<f32>) {
    tops.clear();
    let mut y = 0.0;
    tops.push(y);
    for t in texts {
        y += row_height(t, lines);
        tops.push(y);
    }
}

/// The rows any part of which is between `top` and `bottom`, given their
/// `tops` (see [`row_tops`]).
fn rows_in_view(tops: &[f32], top: f32, bottom: f32) -> Range<usize> {
    let n = tops.len().saturating_sub(1);
    let bottoms = tops.get(1..).unwrap_or_default();
    let start = bottoms.partition_point(|&b| b <= top);
    let end = tops[..n].partition_point(|&t| t < bottom).max(start);
    start..end
}

/// A Show choice's name.
fn filter_name(f: StateFilter) -> &'static str {
    match f {
        StateFilter::All => "All",
        StateFilter::Only(s) => marker(s).map_or("Other", |m| m.label),
    }
}

/// The Show menu button's label for `filter`.
pub(super) fn show_label(filter: StateFilter) -> String {
    format!("Show: {} \u{25be}", filter_name(filter))
}

/// The Show menu's entries: each choice's name with how many terminals it
/// matches.
pub(super) fn show_labels(view: Option<&OverviewView>) -> Vec<String> {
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
    SHOW_FILTERS
        .iter()
        .map(|f| {
            let n = match f {
                StateFilter::All => statuses.len(),
                StateFilter::Only(s) => statuses.iter().filter(|x| *x == s).count(),
            };
            format!("{}  {n}", filter_name(*f))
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
        RowAction::MoveToNewWorkspace => "Move to New Workspace".to_owned(),
        RowAction::MoveToRepoWorkspace(term) => {
            let name = super::actions::repo_of(view, term).map_or("repo", |c| c.repo_name.as_str());
            crate::toast::toast_text(name).1
        }
        RowAction::EndWorkspace => "End Workspace".to_owned(),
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

/// The keyboard's outline around the toolbar item it is on.
fn focus_outline(ui: &Ui, r: Rect, radius: u8) {
    ui.painter().rect_stroke(
        r.expand(1.0),
        CornerRadius::same(radius),
        Stroke::new(1.0, ui.visuals().selection.stroke.color),
        StrokeKind::Outside,
    );
}

/// What the pointer did in the toolbar this frame.
#[derive(Clone, Copy, Default)]
struct ToolbarClicks {
    search: bool,
    group: Option<GroupBy>,
    filter: Option<StateFilter>,
    show: bool,
    close: bool,
}

/// The toolbar in `rect`: the search box, Group by, Show (the workspace
/// view only) and a Close button at the right (the mouse's way out of a
/// window that shows only the Overview). A click on an item moves the
/// keyboard there.
pub(super) fn toolbar(ui: &mut Ui, rect: Rect, s: &mut OverviewState, c: &ChromeColors) {
    let mut clicks = ToolbarClicks::default();
    let focus = (s.focus == Focus::Toolbar).then_some(s.toolbar);
    let builder = UiBuilder::new()
        .max_rect(rect)
        .layout(Layout::right_to_left(Align::Center));
    ui.scope_builder(builder, |ui| {
        // The Close button first; the rest fills what is left of it, so it
        // cannot push the button out of view.
        clicks.close = ui
            .button("Close")
            .on_hover_text("Close the Overview")
            .clicked();
        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            let w = (ui.available_width() * 0.4).clamp(SEARCH_W.0, SEARCH_W.1);
            clicks.search = search_box(ui, s, w, focus == Some(ToolbarItem::Search), c);
            ui.add_space(20.0);
            ui.colored_label(c.dim, "Group by");
            ui.add_space(4.0);
            for (g, name) in [
                (GroupBy::Status, "Status"),
                (GroupBy::Workspace, "Workspace"),
            ] {
                let on = s.list.group == g;
                let resp = ui.selectable_label(on, name);
                if on && focus == Some(ToolbarItem::GroupBy) {
                    focus_outline(ui, resp.rect, 3);
                }
                if resp.clicked() {
                    clicks.group = Some(g);
                }
            }
            if s.list.group == GroupBy::Workspace {
                ui.add_space(20.0);
                show_menu(ui, s, focus == Some(ToolbarItem::Show), c, &mut clicks);
            }
        });
    });
    if clicks.search {
        s.focus = Focus::Toolbar;
        s.toolbar = ToolbarItem::Search;
    }
    if let Some(g) = clicks.group {
        s.set_group(g);
        s.focus = Focus::Toolbar;
        s.toolbar = ToolbarItem::GroupBy;
    }
    if clicks.show {
        s.focus = Focus::Toolbar;
        s.toolbar = ToolbarItem::Show;
    }
    if let Some(f) = clicks.filter {
        s.set_filter(f);
    }
    if clicks.close {
        s.effects.push(Effect::Close);
    }
}

/// The painted search box, `width` wide: a magnifier, the query (or the
/// placeholder) and, with the keyboard in it, a caret. Returns whether it
/// was clicked.
fn search_box(ui: &mut Ui, s: &OverviewState, width: f32, focused: bool, c: &ChromeColors) -> bool {
    let (r, resp) = ui.allocate_exact_size(vec2(width, SEARCH_H), Sense::click());
    let painter = ui.painter_at(r.expand(2.0));
    painter.rect_filled(r, CornerRadius::same(6), c.hover);
    let glass = pos2(r.left() + 14.0, r.center().y - 1.0);
    let stroke = Stroke::new(1.5, c.text);
    painter.circle_stroke(glass, 4.5, stroke);
    painter.line_segment([glass + vec2(3.3, 3.3), glass + vec2(6.5, 6.5)], stroke);
    let text_left = r.left() + 28.0;
    let text_right = r.right() - 8.0;
    let font = egui::TextStyle::Body.resolve(ui.style());
    let text = painter.with_clip_rect(Rect::from_x_y_ranges(text_left..=text_right, r.y_range()));
    let caret_x = if s.list.query.is_empty() {
        text.text(
            pos2(text_left, r.center().y),
            Align2::LEFT_CENTER,
            "Search sessions",
            font.clone(),
            c.dim,
        );
        text_left
    } else {
        let galley = painter.layout_no_wrap(s.list.query.clone(), font.clone(), c.strong);
        // A query longer than the box shows its end, where the caret is.
        let start = text_left.min(text_right - galley.size().x - 2.0);
        let top = r.center().y - galley.size().y / 2.0;
        let right = start + galley.size().x;
        text.galley(pos2(start, top), galley, c.strong);
        right + 1.0
    };
    if focused {
        let half = font.size * 0.6;
        painter.line_segment(
            [
                pos2(caret_x, r.center().y - half),
                pos2(caret_x, r.center().y + half),
            ],
            Stroke::new(1.0, c.strong),
        );
        focus_outline(ui, r, 6);
    }
    resp.clicked()
}

/// The Show menu button and its menu: All, then the six statuses with
/// their markers and counts.
fn show_menu(
    ui: &mut Ui,
    s: &OverviewState,
    focused: bool,
    c: &ChromeColors,
    clicks: &mut ToolbarClicks,
) {
    let styles = crate::chrome::menu_styles(ui.ctx(), c);
    let (resp, _) = egui::containers::menu::MenuButton::new(s.show_label.as_str())
        .config(styles.config())
        .ui(ui, |ui| {
            ui.set_min_width(180.0);
            for (f, label) in SHOW_FILTERS.iter().zip(&s.show_labels) {
                let (r, resp) =
                    ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), Sense::click());
                let visuals = ui.visuals();
                if s.list.filter == *f {
                    ui.painter()
                        .rect_filled(r, CornerRadius::same(4), visuals.selection.bg_fill);
                } else if resp.hovered() {
                    ui.painter().rect_filled(
                        r,
                        CornerRadius::same(4),
                        visuals.widgets.hovered.weak_bg_fill,
                    );
                }
                let icon = pos2(r.left() + 6.0 + ICON_W / 2.0, r.center().y);
                if let StateFilter::Only(st) = f
                    && let Some(m) = marker(*st)
                {
                    paint_marker(ui.painter(), icon, m);
                }
                ui.painter().text(
                    pos2(r.left() + 6.0 + ICON_W + 6.0, r.center().y),
                    Align2::LEFT_CENTER,
                    label,
                    egui::TextStyle::Body.resolve(ui.style()),
                    c.strong,
                );
                if resp.clicked() {
                    clicks.filter = Some(*f);
                    ui.close();
                }
            }
        });
    if focused {
        focus_outline(ui, resp.rect, 3);
    }
    if resp.clicked() {
        clicks.show = true;
    }
}

/// The footer in `rect`: Clear all at the left when some terminal is
/// Done, Failed or New output. The row is there either way, so the list
/// never moves when it comes or goes.
pub(super) fn footer(ui: &mut Ui, rect: Rect, s: &mut OverviewState) {
    if !s.clearable() {
        return;
    }
    let mut clear = false;
    let builder = UiBuilder::new()
        .max_rect(rect)
        .layout(Layout::left_to_right(Align::Center));
    ui.scope_builder(builder, |ui| {
        clear = ui
            .button("Clear all")
            .on_hover_text("Mark every Done, Failed and New output terminal seen")
            .clicked();
    });
    if clear {
        s.clear_all();
    }
}

/// What the pointer did to the rows this frame.
#[derive(Clone, Copy, Default)]
struct RowClicks {
    /// The row a primary press landed on, and when (seconds).
    press: Option<(usize, f64)>,
    select: Option<usize>,
    /// The row a primary click (press and release) ended on.
    clicked: Option<usize>,
    menu_at: Option<Pos2>,
    fold: Option<usize>,
}

/// The rows in `rect`, scrolled to keep the selection in view. A click
/// selects, a double click opens, a right click opens the row menu, and a
/// click on a section's triangle (or Recently closed, or Quiet) folds it.
/// A double click is counted as in a terminal pane (`ClickCounter`): two
/// presses on one row within `MULTI_CLICK_SECS`, whatever came before. The
/// rows keep their order till a press could no longer count (see
/// `OverviewState::hold_rows`), so a click that drops a pin above a row
/// does not move the row from under the second press.
pub(super) fn rows(
    ui: &mut Ui,
    rect: Rect,
    s: &mut OverviewState,
    has_workspace: bool,
    c: &ChromeColors,
) {
    let mut clicks = RowClicks::default();
    let total = s.rows().len().min(s.tops.len().saturating_sub(1));
    let height = s.tops.get(total).copied().unwrap_or(0.0);
    let unit = if s.lines.status && s.list.group == GroupBy::Status {
        ROW2_H
    } else {
        ROW_H
    };
    // Truncation is intended: a count of whole rows.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    {
        s.page = (rect.height() / unit).floor().max(1.0) as usize;
    }
    let mut area = egui::ScrollArea::vertical()
        .id_salt("jetty-overview-rows")
        .auto_shrink([false, false]);
    if std::mem::take(&mut s.scroll_to_selected)
        && let Some(i) = s.selected
        && let (Some(&top), Some(&bottom)) = (s.tops.get(i), s.tops.get(i + 1))
    {
        let offset = s.list_offset;
        if top < offset {
            area = area.vertical_scroll_offset(top);
        } else if bottom > offset + rect.height() {
            area = area.vertical_scroll_offset(bottom - rect.height());
        }
    }
    let list_focus = s.focus == Focus::List;
    let out = ui.scope_builder(UiBuilder::new().max_rect(rect), |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        area.show_viewport(ui, |ui, viewport| {
            ui.set_height(height);
            let range = rows_in_view(&s.tops[..=total], viewport.min.y, viewport.max.y);
            let origin = ui.max_rect().top();
            let first = s.tops.get(range.start).copied().unwrap_or(0.0);
            let shown =
                Rect::from_x_y_ranges(ui.max_rect().x_range(), origin + first..=origin + height);
            ui.scope_builder(UiBuilder::new().max_rect(shown), |ui| {
                // The same ids for a row however far it is scrolled.
                ui.skip_ahead_auto_ids(range.start);
                for i in range {
                    // A gap above a card is bare space, not part of the
                    // row: it never hovers, selects, opens or folds.
                    let gap = row_gap(s, i);
                    if gap > 0.0 {
                        ui.add_space(gap);
                    }
                    let h = s.tops[i + 1] - s.tops[i] - gap;
                    let (r, resp) =
                        ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::click());
                    paint_row(ui, r, s, i, list_focus, resp.hovered(), c);
                    row_clicks(s, i, r, &resp, &mut clicks);
                    if s.selected == Some(i) {
                        s.selected_rect = Some(r);
                    }
                }
            });
        })
    });
    s.list_offset = out.inner.state.clamped_offset().y;
    // A press anywhere but on a row ends a row's count, as a press
    // elsewhere in a pane does.
    if clicks.press.is_none() && ui.input(|i| i.pointer.primary_pressed()) {
        s.row_press = None;
        s.row_presses = ClickCounter::default();
        s.release_rows();
    }
    apply_clicks(s, clicks, has_workspace);
}

fn row_clicks(s: &OverviewState, i: usize, r: Rect, resp: &egui::Response, clicks: &mut RowClicks) {
    // A press on this row this frame (with its release, for a click within
    // one frame).
    let (pressed, now) = resp
        .ctx
        .input(|inp| (inp.pointer.primary_pressed(), inp.time));
    if pressed && (resp.is_pointer_button_down_on() || resp.clicked()) {
        clicks.press = Some((i, now));
    }
    if resp.clicked() {
        clicks.select = Some(i);
        clicks.clicked = Some(i);
        let icon = Rect::from_min_size(
            pos2(r.left() + indent(s, i), r.top()),
            vec2(ICON_W, r.height()),
        );
        let on_icon = resp
            .interact_pointer_pos()
            .is_some_and(|p| icon.contains(p));
        match s.rows()[i] {
            Row::ClosedHeader { .. } | Row::QuietHeader { .. } => clicks.fold = Some(i),
            Row::Workspace { .. } if on_icon => clicks.fold = Some(i),
            _ => {}
        }
    }
    if resp.secondary_clicked() {
        clicks.select = Some(i);
        clicks.menu_at = resp.interact_pointer_pos().or(Some(r.left_bottom()));
    }
}

fn apply_clicks(s: &mut OverviewState, clicks: RowClicks, has_workspace: bool) {
    if let Some((i, now)) = clicks.press {
        s.row_press = key_of(&s.rows()[i]).map(|k| (k, s.row_presses.press(now, k)));
        // A row that does nothing (a heading, a notice) ends a row's count,
        // as a press off the rows does.
        if s.row_press.is_none() {
            s.row_presses = ClickCounter::default();
            s.release_rows();
        } else {
            s.hold_rows(now);
        }
    }
    // The click ends the second press of a double click on its row.
    let open = clicks
        .clicked
        .is_some_and(|i| key_of(&s.rows()[i]).is_some_and(|k| s.row_press == Some((k, 2))));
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
        // A fold shows at once.
        s.release_rows();
        s.focus = Focus::List;
        return;
    }
    if let Some(i) = clicks.select {
        s.focus = Focus::List;
        s.select(i);
    }
    if clicks.menu_at.is_some() {
        s.open_menu(clicks.menu_at);
    } else if open && let Some(a) = s.primary_action() {
        s.choose(a, has_workspace);
    }
}

/// The gap above row `i`, in points: [`CARD_GAP`] or nothing.
fn row_gap(s: &OverviewState, i: usize) -> f32 {
    if s.texts.get(i).is_some_and(|t| t.gap) {
        CARD_GAP
    } else {
        0.0
    }
}

fn indent(s: &OverviewState, i: usize) -> f32 {
    6.0 + f32::from(s.texts.get(i).map_or(0, |t| t.depth)) * INDENT
}

/// A status marker centred on `c`: a dot, a ring or a small dot.
fn paint_marker(painter: &Painter, c: Pos2, m: Marker) {
    if m.small {
        painter.circle_filled(c, MARK_R * 0.5, m.color);
    } else if m.filled {
        painter.circle_filled(c, MARK_R, m.color);
    } else {
        painter.circle_stroke(c, MARK_R - 0.75, (1.5, m.color));
    }
}

/// Painting one row's text: the painter (clipped to the row), the row's
/// rect, where its text starts and ends, its first line's centre, the body
/// font and the chrome's colours. Text too long for its room is elided
/// with `…`, never cut mid-letter.
struct RowPaint<'a> {
    painter: Painter,
    rect: Rect,
    left: f32,
    right: f32,
    y: f32,
    font: FontId,
    colors: &'a ChromeColors,
    /// De-emphasised text: `card_dim` inside a card, else `dim`.
    dim: Color32,
}

/// Which end of a right-aligned text gives way when it is too wide.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Cut {
    /// Its start (a folder: the end is what tells folders apart).
    Start,
    /// Its end.
    End,
}

impl RowPaint<'_> {
    /// `text` from `x` on line `y`, its end elided to stop at `end`;
    /// returns the rect it took.
    fn fit(&self, text: &str, x: f32, end: f32, y: f32, (font, color): (&FontId, Color32)) -> Rect {
        let mut job = LayoutJob::simple_singleline(text.to_owned(), font.clone(), color);
        job.wrap = TextWrapping::truncate_at_width((end - x).max(0.0));
        let galley = self.painter.layout_job(job);
        let rect = Rect::from_min_size(pos2(x, y - galley.size().y / 2.0), galley.size());
        self.painter.galley(rect.min, galley, color);
        rect
    }

    /// `text` ending at `end`; wider than `end - start`, it gives way at its
    /// `cut` end (`…` and as much of its tail as fits, or its head elided
    /// from `start`).
    fn fit_right(&self, text: &str, start: f32, end: f32, cut: Cut, color: Color32) -> Rect {
        let room = (end - start).max(0.0);
        let galley = self
            .painter
            .layout_no_wrap(text.to_owned(), self.font.clone(), color);
        let (w, h) = (galley.size().x, galley.size().y);
        let top = self.y - h / 2.0;
        if w <= room {
            let rect = Rect::from_min_size(pos2(end - w, top), galley.size());
            self.painter.galley(rect.min, galley, color);
            return rect;
        }
        if cut == Cut::End {
            return self.fit(text, start, end, self.y, (&self.font, color));
        }
        let dots = self
            .painter
            .layout_no_wrap("\u{2026}".to_owned(), self.font.clone(), color);
        let keep = room - dots.size().x;
        // The first glyph from which the rest fits after the `…`.
        let from = galley
            .rows
            .first()
            .and_then(|r| r.glyphs.iter().map(|g| g.pos.x).find(|x| w - x <= keep))
            .unwrap_or(w);
        let tail_left = end - (w - from);
        let clip = Rect::from_x_y_ranges(tail_left..=end, self.rect.y_range());
        self.painter
            .with_clip_rect(clip.intersect(self.painter.clip_rect()))
            .galley(pos2(end - w, top), galley, color);
        let dots_left = tail_left - dots.size().x;
        self.painter.galley(pos2(dots_left, top), dots, color);
        Rect::from_min_max(pos2(dots_left, top), pos2(end, top + h))
    }

    /// The row's main text on the left, in `color`, elided at `end`.
    fn main(&self, text: &str, end: f32, color: Color32) -> Rect {
        self.fit(text, self.left, end, self.y, (&self.font, color))
    }

    /// A status-view heading: its name in `color` (Medium), then its count,
    /// dim.
    fn heading(&self, text: &RowText, color: Color32) {
        let medium = crate::chrome::medium(self.font.size);
        let name = self.fit(&text.main, self.left, self.right, self.y, (&medium, color));
        let style = (&self.font, self.dim);
        self.fit(&text.detail, name.right() + 8.0, self.right, self.y, style);
    }

    /// A status-view terminal on two lines: the title, then `sub`, dim and
    /// a point smaller.
    fn two_lines(&self, text: &RowText) {
        self.main(&text.main, self.right, self.colors.text);
        let sub = FontId::proportional(self.font.size - 1.0);
        let y = self.rect.bottom() - ROW_H / 2.0 + 1.0;
        self.fit(&text.sub, self.left, self.right, y, (&sub, self.dim));
    }

    /// A status-view terminal on one line: the dim `workspace ›` and the
    /// title on the left, elided before two right-aligned columns, the
    /// folder (a long one loses its start) and the branch (its end).
    fn one_line(&self, text: &RowText) {
        let w = self.rect.width();
        let branch_left = self.right - w * BRANCH_SHARE;
        let folder_right = branch_left - COL_GAP;
        let folder_left = folder_right - w * FOLDER_SHARE + COL_GAP;
        let title_end = folder_left - COL_GAP;
        let prefix = self.main(&text.prefix, title_end, self.dim);
        let style = (&self.font, self.colors.text);
        self.fit(&text.main, prefix.right() + 6.0, title_end, self.y, style);
        let dim = self.dim;
        self.fit_right(&text.folder, folder_left, folder_right, Cut::Start, dim);
        self.fit_right(&text.branch, branch_left, self.right, Cut::End, dim);
    }

    /// A workspace-view terminal: the title, then at the right its status
    /// word in the status's colour with the branch and marks before it.
    fn workspace_terminal(&self, text: &RowText, status: StatusView) {
        let mut end = self.right;
        if let (Some(word), Some(m)) = (text.status_word, marker(status)) {
            end = self
                .fit_right(word, self.left, self.right, Cut::End, m.color)
                .left()
                - COL_GAP;
        }
        let detail_left = if text.detail.is_empty() {
            end
        } else {
            (end - self.rect.width() * 0.3).max(self.left)
        };
        self.main(&text.main, detail_left - COL_GAP, self.colors.text);
        self.fit_right(&text.detail, detail_left, end, Cut::End, self.dim);
    }

    /// A workspace header on one line, all on the band: the name (strong),
    /// its repo line, and its place at the right. The repo line gives way
    /// first, then the name; `dim` is not readable on the band, so the repo
    /// line and place are `text`.
    fn header(&self, text: &RowText) {
        let color = self.colors.text;
        let place = self.fit_right(&text.detail, self.left, self.right, Cut::End, color);
        let end = place.left() - COL_GAP;
        let name = self.main(&text.main, end, self.colors.strong);
        // `· branch` (the workspace's own repo) reads as part of the name.
        let gap = if text.repo.starts_with('\u{b7}') {
            COL_GAP / 2.0
        } else {
            COL_GAP
        };
        let repo_left = name.right() + gap;
        if !text.repo.is_empty() && repo_left < end {
            self.fit(&text.repo, repo_left, end, self.y, (&self.font, color));
        }
    }

    /// A workspace header on two lines, in the same band: the name, then
    /// under it `repo line · place`, a point smaller.
    fn header_two_lines(&self, text: &RowText) {
        self.main(&text.main, self.right, self.colors.strong);
        let sub = FontId::proportional(self.font.size - 1.0);
        let y = self.rect.bottom() - ROW_H / 2.0 + 1.0;
        self.fit(
            &text.sub,
            self.left,
            self.right,
            y,
            (&sub, self.colors.text),
        );
    }

    /// Any other row: its text on the left in `color` and its detail at the
    /// right, dim.
    fn plain(&self, text: &RowText, color: Color32) {
        let detail_left = if text.detail.is_empty() {
            self.right
        } else {
            (self.right - self.rect.width() * 0.4).max(self.left)
        };
        self.main(&text.main, detail_left - COL_GAP, color);
        self.fit_right(&text.detail, detail_left, self.right, Cut::Start, self.dim);
    }
}

/// Paints row `i` in `rect` (the row less any gap above it): its share of
/// its workspace's card, the selection or hover fill, a fold triangle or
/// status marker, and the row's text.
fn paint_row(
    ui: &Ui,
    rect: Rect,
    s: &OverviewState,
    i: usize,
    focused: bool,
    hovered: bool,
    colors: &ChromeColors,
) {
    let (Some(row), Some(text)) = (s.rows().get(i), s.texts.get(i)) else {
        return;
    };
    let painter = ui.painter_at(rect);
    let visuals = ui.visuals();
    let look = match (s.selected == Some(i), hovered) {
        (true, _) => RowLook::Selected { focused },
        (false, true) => RowLook::Hovered,
        (false, false) => RowLook::Rest,
    };
    let content = if text.card == CardPart::None {
        let fill = match look {
            RowLook::Selected { focused: true } => Some(visuals.selection.bg_fill),
            RowLook::Selected { focused: false } => {
                Some(visuals.selection.bg_fill.gamma_multiply(0.5))
            }
            RowLook::Hovered => Some(colors.hover),
            RowLook::Rest => None,
        };
        if let Some(fill) = fill {
            painter.rect_filled(rect, CornerRadius::same(6), fill);
        }
        rect
    } else {
        card::paint(&painter, rect, text.card, look, colors)
    };
    // The icon keeps the row's own indent, where a click folds.
    let start = rect.left() + indent(s, i);
    let two = two_lines(text, s.lines);
    let y = if two {
        content.top() + ROW_H / 2.0
    } else {
        content.center().y
    };
    let icon = pos2(start + ICON_W / 2.0, y);
    let p = RowPaint {
        painter,
        rect: content,
        left: start + ICON_W + 4.0,
        right: content.right() - EDGE,
        y,
        font: egui::TextStyle::Body.resolve(ui.style()),
        colors,
        dim: card::dim(text.card, colors),
    };
    match row {
        Row::StatusHeader { status, .. } => {
            p.heading(text, marker(*status).map_or(colors.strong, |m| m.color));
        }
        Row::QuietHeader { collapsed, .. } => {
            fold_triangle(&p.painter, icon, *collapsed, colors.text);
            p.heading(text, colors.strong);
        }
        Row::Terminal { status, .. } => {
            if let Some(m) = marker(*status) {
                paint_marker(&p.painter, icon, m);
            }
            if two {
                p.two_lines(text);
            } else if text.by_status {
                p.one_line(text);
            } else {
                p.workspace_terminal(text, *status);
            }
        }
        Row::Workspace { collapsed, .. } => {
            fold_triangle(&p.painter, icon, *collapsed, colors.text);
            if two {
                p.header_two_lines(text);
            } else {
                p.header(text);
            }
        }
        Row::ClosedHeader { collapsed, .. } => {
            fold_triangle(&p.painter, icon, *collapsed, colors.text);
            p.plain(text, colors.strong);
        }
        Row::Notice { .. } => p.plain(text, visuals.warn_fg_color),
        Row::Group { .. } => p.plain(text, p.dim),
        Row::Closed { .. } => p.plain(text, colors.text),
    }
}

fn fold_triangle(painter: &Painter, c: Pos2, collapsed: bool, color: Color32) {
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

#[cfg(test)]
mod tests {
    use jetty_protocol::{TabId, TerminalId, WindowId, WorkspaceId};

    use super::*;

    #[test]
    fn one_line_breakpoint() {
        assert!(!one_line(RowLayout::Auto, 519.9));
        assert!(one_line(RowLayout::Auto, 520.0));
        assert!(one_line(RowLayout::Auto, 900.0));
        assert!(one_line(RowLayout::OneLine, 200.0));
        assert!(one_line(RowLayout::OneLine, 900.0));
        assert!(!one_line(RowLayout::TwoLine, 200.0));
        assert!(!one_line(RowLayout::TwoLine, 900.0));
    }

    #[test]
    fn short_folder_home_and_cut() {
        let home = Some("/home/u");
        assert_eq!(short_folder("/home/u/src/jetty", home, 40), "~/src/jetty");
        assert_eq!(short_folder("/home/u", home, 40), "~");
        // Only at a folder boundary, and only with a home.
        assert_eq!(short_folder("/home/user2/x", home, 40), "/home/user2/x");
        assert_eq!(short_folder("/home/u/x", None, 40), "/home/u/x");
        assert_eq!(short_folder("/srv/x", Some("/"), 40), "/srv/x");
        // Cut from the left: `…` and the last 19 characters, 20 in all.
        let long = format!("/{}", "abcdefghij".repeat(6));
        let long = &long[..60];
        let cut = short_folder(long, None, 20);
        assert!(cut.starts_with('\u{2026}'), "{cut}");
        assert_eq!(cut.chars().count(), 20);
        assert!(cut.ends_with(&long[60 - 19..]), "{cut}");
        // Characters, not bytes: a multibyte path is cut between them.
        let wide = "/données/ŝtatoj/ĉiuj/projektoj/ĵetaĵo";
        let cut = short_folder(wide, None, 10);
        assert_eq!(cut.chars().count(), 10);
        let tail: String = wide.chars().skip(wide.chars().count() - 9).collect();
        assert_eq!(cut, format!("\u{2026}{tail}"));
        // Short enough: unchanged.
        assert_eq!(short_folder("/srv", None, 4), "/srv");
    }

    fn terminal(id: u64, ws: &str, folder: Option<&str>, branch: Option<&str>) -> Row {
        Row::Terminal {
            id: TerminalId::from(id),
            ws: WorkspaceId::from(1),
            tab: Some(TabId::from(id)),
            title: format!("t{id}"),
            ws_name: ws.to_owned(),
            folder: folder.map(str::to_owned),
            status: StatusView::Done,
            branch: branch.map(str::to_owned),
            attention: AttentionView::default(),
            busy: false,
            here: false,
            grouped: false,
        }
    }

    #[test]
    fn texts_status_view_parts() {
        let rows = [
            Row::StatusHeader {
                status: StatusView::Done,
                count: 2,
            },
            terminal(1, "jetty", Some("/home/u/src/jetty"), Some("main")),
            terminal(2, "notes", None, None),
        ];
        let t = texts(&rows, Some("/home/u"));
        assert_eq!(t[0].main, "Done");
        assert_eq!(t[0].detail, "2");
        assert!(!t[0].by_status);

        let git = &t[1];
        assert!(git.by_status);
        assert_eq!(git.main, "t1");
        assert_eq!(git.prefix, "jetty \u{203a}");
        assert_eq!(git.folder, "~/src/jetty");
        assert_eq!(git.branch, "main");
        assert_eq!(git.sub, "jetty \u{b7} ~/src/jetty \u{b7} main");
        assert_eq!(git.status_word, None);
        assert_eq!(git.heading, "t1 \u{2014} jetty");

        let bare = &t[2];
        assert!(bare.by_status);
        assert_eq!(bare.prefix, "notes \u{203a}");
        assert_eq!(bare.folder, "");
        assert_eq!(bare.branch, "");
        assert_eq!(bare.sub, "notes");

        // The workspace view: no status-view parts, a status word instead.
        let rows = [
            Row::Workspace {
                id: WorkspaceId::from(1),
                name: "jetty".to_owned(),
                repo_line: String::new(),
                place: Place::Detached,
                here: false,
                collapsed: false,
            },
            terminal(1, "jetty", Some("/home/u/src/jetty"), Some("main")),
        ];
        let t = texts(&rows, Some("/home/u"));
        assert!(!t[1].by_status);
        assert_eq!(t[1].prefix, "");
        assert_eq!(t[1].sub, "");
        assert_eq!(t[1].detail, "main");
        assert_eq!(t[1].status_word, Some("Done"));
    }

    fn header(repo_line: &str, place: Place, here: bool) -> Row {
        Row::Workspace {
            id: WorkspaceId::from(1),
            name: "notes".to_owned(),
            repo_line: repo_line.to_owned(),
            place,
            here,
            collapsed: false,
        }
    }

    #[test]
    fn workspace_header_texts() {
        let rows = [
            header("jetty \u{b7} main", Place::Window(WindowId::from(1)), true),
            header("\u{b7} main", Place::Window(WindowId::from(2)), false),
            header("", Place::Detached, false),
        ];
        let t = texts(&rows, None);
        let parts: Vec<(&str, &str, &str, &str)> = t
            .iter()
            .map(|t| {
                (
                    t.main.as_str(),
                    t.repo.as_str(),
                    t.detail.as_str(),
                    t.sub.as_str(),
                )
            })
            .collect();
        assert_eq!(
            parts,
            [
                (
                    "notes",
                    "jetty \u{b7} main",
                    "this window",
                    "jetty \u{b7} main \u{b7} this window"
                ),
                ("notes", "\u{b7} main", "window 2", "main \u{b7} window 2"),
                ("notes", "", "detached", "detached"),
            ]
        );
    }

    #[test]
    fn row_tops_follow_line_mode() {
        let rows = [
            Row::StatusHeader {
                status: StatusView::Done,
                count: 2,
            },
            terminal(1, "a", None, None),
            terminal(2, "a", None, None),
            Row::QuietHeader {
                count: 1,
                collapsed: false,
            },
            terminal(3, "b", None, None),
        ];
        let t = texts(&rows, None);
        let mut tops = Vec::new();
        row_tops(&t, lines(RowLayout::TwoLine, 900.0), &mut tops);
        let (h, h2) = (ROW_H, ROW2_H);
        let want = [
            0.0,
            h,
            h + h2,
            h + 2.0 * h2,
            2.0 * h + 2.0 * h2,
            2.0 * h + 3.0 * h2,
        ];
        assert_eq!(tops, want);
        row_tops(&t, lines(RowLayout::OneLine, 300.0), &mut tops);
        let want: Vec<f32> = (0..=5u8).map(|n| f32::from(n) * h).collect();
        assert_eq!(tops, want);
    }

    #[test]
    fn rows_in_view_cover_the_viewport() {
        let tops = [0.0, 10.0, 30.0, 40.0, 60.0];
        assert_eq!(rows_in_view(&tops, 0.0, 100.0), 0..4);
        assert_eq!(rows_in_view(&tops, 10.0, 30.0), 1..2);
        assert_eq!(rows_in_view(&tops, 15.0, 35.0), 1..3);
        assert_eq!(rows_in_view(&tops, 70.0, 90.0), 4..4);
        assert_eq!(rows_in_view(&[0.0], 0.0, 10.0), 0..0);
    }
}
