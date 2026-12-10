//! The tab bar: row layout (pure, tested) and the egui widget.
//!
//! Click selects a tab, middle-click closes it, a tab dropped on the bar
//! goes before or after the tab under the pointer by the half hit, or last
//! when dropped beside every row (see [`crate::tab_drag::insert_index`]),
//! right-click opens the tab menu, "+ New" opens a new tab with the default
//! profile, and "▾" beside it lists the profiles (see
//! [`crate::new_button`]).
//! A tab dragged out of the window carries a [`TabDrag`] payload; the app
//! decides what its release means (see [`crate::tab_drag`]).

use std::collections::HashMap;
use std::hash::BuildHasher;

use egui::{Align2, Color32, CornerRadius, FontId, Rect, Sense, TextStyle, Ui, pos2, vec2};
use jetty_config::{TabStyle, WindowMode};
use jetty_protocol::{LayoutNode, TabId, TabView, TerminalId, TerminalView};

use crate::chrome::{self, ChromeColors};
use crate::context::TabDeco;
use crate::menus::{Command, PanelItem, tab_menu};
use crate::new_button::{NewShortcuts, button_width, new_button};
use crate::profiles::ProfileLabel;
use crate::status::{Marker, marker};
use crate::tab_drag::{gap_beside, insert_index};
use crate::workspaces::SwitcherEntry;

/// Tab height, in points.
pub(crate) const TAB_H: f32 = 32.0;
/// Horizontal padding inside a tab.
const PAD: f32 = 14.0;
/// Gap after each tab.
const GAP: f32 = 4.0;
/// Corner radius of a filled tab.
pub(crate) const RADIUS: u8 = 7;
/// Diameter of the repo tint dot.
const TINT_D: f32 = 6.0;
/// Width reserved before the title for the tint dot, on every tab.
const TINT_W: f32 = TINT_D + 6.0;
/// Width reserved after the title for a status marker, on every tab.
const MARK_W: f32 = 14.0;
/// Radius of a status marker's circle (a small one is smaller).
const MARK_R: f32 = 4.0;
/// Titles longer than this many characters are cut with an ellipsis.
const MAX_TITLE: usize = 32;

/// The drag-and-drop payload of a dragged tab. It names the tab, not its
/// index: the tab list can change before the release (see [`drop_command`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TabDrag {
    /// The tab.
    pub tab: TabId,
}

/// What the tab bar reports for a frame.
pub struct TabBarResponse {
    /// The command the user gave the tab bar, if any.
    pub picked: Option<Command>,
}

/// Caller-owned buffers reused across frames: short titles and widths are
/// recomputed only when the tabs' titles, the font or the pixel density
/// change ([`TabBarCache::refresh`] compares a cheap key: tab ids, title
/// lengths and hashes, and the font's size, family and pixels per point).
/// The rows are refilled every frame (they depend on the bar's width) into
/// the same buffers.
#[derive(Default)]
pub struct TabBarCache {
    titles: Vec<String>,
    widths: Vec<f32>,
    rows: Vec<std::ops::Range<usize>>,
    order: Vec<usize>,
    /// Per tab: id, title length, hash of the title and branch label.
    key: Vec<(TabId, usize, u64)>,
    /// Hash of everything besides the titles that a width depends on.
    font_key: u64,
    /// The active tab as of the last frame: a tab is scrolled into view
    /// only in the frame it becomes active.
    shown_active: Option<TabId>,
}

impl TabBarCache {
    /// Brings the titles and widths up to date with `tabs` and their branch
    /// labels in `decos` (one per tab; a missing one has no label).
    /// `font_key` is a hash of what a measurement depends on besides the
    /// text; `measure` gives a text's width and runs only when something
    /// changed. Returns whether anything was recomputed.
    pub fn refresh(
        &mut self,
        tabs: &[TabView],
        decos: &[TabDeco],
        font_key: u64,
        mut measure: impl FnMut(&str) -> f32,
    ) -> bool {
        let same = self.font_key == font_key
            && self.key.len() == tabs.len()
            && self
                .key
                .iter()
                .zip(tabs)
                .enumerate()
                .all(|(i, (k, t))| *k == tab_key(t, branch_of(decos, i)));
        if same {
            return false;
        }
        self.font_key = font_key;
        self.key.clear();
        self.key.extend(
            tabs.iter()
                .enumerate()
                .map(|(i, t)| tab_key(t, branch_of(decos, i))),
        );
        self.titles.resize_with(tabs.len(), String::new);
        self.widths.clear();
        for (i, (slot, t)) in self.titles.iter_mut().zip(tabs).enumerate() {
            short_title_into(&t.title, slot);
            let label = branch_of(decos, i).map_or(0.0, |b| PAD / 2.0 + measure(b));
            self.widths.push(tab_width(measure(slot) + label));
        }
        true
    }
}

fn branch_of(decos: &[TabDeco], i: usize) -> Option<&str> {
    decos.get(i).and_then(|d| d.branch.as_deref())
}

/// What a tab's cached title and width depend on: not its status, since
/// every tab reserves the marker's width (see [`tab_width`]).
fn tab_key(tab: &TabView, branch: Option<&str>) -> (TabId, usize, u64) {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    tab.title.hash(&mut h);
    branch.hash(&mut h);
    (tab.id, tab.title.len(), h.finish())
}

fn font_hash(font: &FontId, pixels_per_point: f32) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    font.size.to_bits().hash(&mut h);
    font.family.hash(&mut h);
    pixels_per_point.to_bits().hash(&mut h);
    h.finish()
}

/// What the tab bar draws this frame.
pub struct TabBarModel<'a> {
    /// The workspace's tabs, in order.
    pub tabs: &'a [TabView],
    /// One [`TabDeco`] per tab; a missing one draws no decoration.
    pub decos: &'a [TabDeco],
    /// The active tab's index.
    pub active: usize,
    /// How tabs that do not fit are laid out.
    pub style: TabStyle,
    /// The most height `Wrap` style's rows take; past it they scroll.
    pub max_height: f32,
    /// The rows of the "▾" list, one per profile, in order.
    pub profiles: &'a [ProfileLabel],
    /// The shortcuts of the list's New Window and split rows.
    pub shortcuts: &'a NewShortcuts,
    /// The active tab's focused terminal, which the list's splits act on.
    pub focused: Option<TerminalId>,
    /// The destinations the tab menu's Move to Workspace offers.
    pub workspaces: &'a [SwitcherEntry],
    /// Each terminal's status, for each tab's status message (see
    /// [`tab_message`]).
    pub terminals: &'a HashMap<TerminalId, TerminalView>,
    /// A terminal's activity panel item (for the tab menu).
    pub panel: &'a dyn Fn(TerminalId) -> PanelItem,
    /// The chrome's colours.
    pub colors: &'a ChromeColors,
    /// The window mode: single window mode leaves New Window out of the
    /// "▾" list and Move to New Window out of the tab menu.
    pub window_mode: WindowMode,
}

/// The font every title is measured in: Inter Medium at the `Button` size.
/// Measuring in the widest weight keeps a tab's width the same whether it is
/// selected (drawn medium) or not.
fn measure_font(style: &egui::Style) -> FontId {
    chrome::medium(TextStyle::Button.resolve(style).size)
}

/// The rect the status marker and the hover close button share: the
/// right end of `tab`, inside [`PAD`].
fn marker_slot(tab: Rect) -> Rect {
    Rect::from_center_size(
        pos2(tab.right() - PAD - MARK_W / 2.0, tab.center().y),
        vec2(MARK_W, MARK_W),
    )
}

/// Draws the tab bar for `model`. `cache` holds the titles, widths and rows
/// between frames. `tab_rects` is cleared and refilled with the part of each
/// tab in view, in index order ([`Rect::NOTHING`] for a tab scrolled out of
/// sight; the "+" and "▾" buttons are not in it), so a drop placed by
/// [`insert_index`] lands beside a tab the user can see; the caller keeps
/// both between frames so their capacity is reused.
pub fn tab_bar(
    ui: &mut Ui,
    model: &TabBarModel<'_>,
    cache: &mut TabBarCache,
    tab_rects: &mut Vec<Rect>,
) -> TabBarResponse {
    let &TabBarModel {
        tabs,
        decos,
        active,
        style,
        max_height,
        profiles,
        shortcuts,
        focused,
        workspaces,
        terminals,
        panel,
        colors,
        window_mode,
    } = model;
    forget_lost_drag(ui.ctx());
    let font = TextStyle::Button.resolve(ui.style());
    let measure = measure_font(ui.style());
    let font_key = font_hash(&measure, ui.ctx().pixels_per_point());
    cache.refresh(tabs, decos, font_key, |t| text_width(ui, t, &measure));
    let none = TabDeco::default();
    let available = (ui.available_width() - button_width(ui)).max(1.0);
    tab_rows_into(
        &cache.widths,
        available,
        style,
        &mut cache.order,
        &mut cache.rows,
    );
    // Scrolled into view only in the frame it becomes active: a user who
    // scrolls away from the active tab is not pulled back.
    let active_id = tabs.get(active).map(|t| t.id);
    let reveal = cache.shown_active != active_id;
    cache.shown_active = active_id;
    let TabBarCache {
        titles,
        widths,
        rows,
        order,
        ..
    } = &*cache;
    tab_rects.clear();
    // Draws the tabs of one row; returns the command given to one.
    let mut draw_tabs = |ui: &mut Ui, row: &std::ops::Range<usize>| {
        let mut picked = None;
        for &i in &order[row.clone()] {
            let tab = TabInput {
                index: i,
                id: tabs[i].id,
                title: &titles[i],
                full_title: &tabs[i].title,
                width: widths[i] - GAP,
                active: i == active,
                reveal: reveal && i == active,
                tabs,
                deco: decos.get(i).unwrap_or(&none),
                marker: marker(tabs[i].status),
                message: tab_message(&tabs[i], terminals),
                focused: tabs[i].focused,
                panel: panel(tabs[i].focused),
                window_mode,
            };
            let (rect, c) = draw_tab(ui, &tab, &font, colors, workspaces);
            tab_rects.push(rect);
            if c.is_some() {
                picked = c;
            }
            ui.add_space(GAP);
        }
        picked
    };
    let new = |ui: &mut Ui| new_button(ui, profiles, shortcuts, focused, window_mode, colors);
    let mut picked = if style == TabStyle::Scroll {
        scroll_row(ui, rows, available, &mut draw_tabs, &new)
    } else {
        wrap_rows(ui, rows, max_height, &mut draw_tabs, &new)
    };
    // The bar: its full width, the height its rows took.
    let area = Rect::from_x_y_ranges(ui.max_rect().x_range(), ui.min_rect().y_range());
    if let Some(c) = released_drop(ui.ctx(), tabs, tab_rects, area) {
        picked = Some(c);
    }
    TabBarResponse { picked }
}

/// Draws the tabs of one row (`tabs`) and returns the command given to one.
type RowFn<'a> = dyn FnMut(&mut Ui, &std::ops::Range<usize>) -> Option<Command> + 'a;

/// Scroll style's one row: the tabs scroll, at most `width` wide, and
/// "+ New" (`new`) stays outside them, right after the tabs. Returns the
/// command given, if any.
fn scroll_row(
    ui: &mut Ui,
    rows: &[std::ops::Range<usize>],
    width: f32,
    tabs: &mut RowFn<'_>,
    new: &dyn Fn(&mut Ui) -> Option<Command>,
) -> Option<Command> {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        let mut picked = None;
        if let Some(row) = rows.first() {
            picked = egui::ScrollArea::horizontal()
                .max_width(width)
                .auto_shrink([true, true])
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 0.0;
                        tabs(ui, row)
                    })
                    .inner
                })
                .inner;
        }
        new(ui).or(picked)
    })
    .inner
}

/// Wrap style's rows: they take at most `max_height` and scroll beyond;
/// "+ New" (`new`) ends the last row. Returns the command given, if any.
fn wrap_rows(
    ui: &mut Ui,
    rows: &[std::ops::Range<usize>],
    max_height: f32,
    tabs: &mut RowFn<'_>,
    new: &dyn Fn(&mut Ui) -> Option<Command>,
) -> Option<Command> {
    // The panel around the bar offers only the height it had: the least
    // height when scrolling is the most too, or the rows would stop short.
    let max_height = max_height.max(0.0);
    egui::ScrollArea::vertical()
        .max_height(max_height)
        .min_scrolled_height(max_height)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            let mut picked = None;
            for (r, row) in rows.iter().enumerate() {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    if let Some(c) = tabs(ui, row) {
                        picked = Some(c);
                    }
                    if r + 1 == rows.len()
                        && let Some(c) = new(ui)
                    {
                        picked = Some(c);
                    }
                });
            }
            if rows.is_empty()
                && let Some(c) = ui.horizontal(|ui| new(ui)).inner
            {
                picked = Some(c);
            }
            picked
        })
        .inner
}

/// In the frame a dragged tab is released on the tab bar (`area`), takes
/// the drag payload and says where the tab goes: by
/// [`insert_index`] among this frame's `tab_rects`, the rule a tab dropped
/// from another window follows (see [`drop_command`]). A release elsewhere
/// leaves the payload to the app (see [`crate::tab_drag`]).
fn released_drop(
    ctx: &egui::Context,
    tabs: &[TabView],
    tab_rects: &[Rect],
    area: Rect,
) -> Option<Command> {
    let pos = ctx.input(|i| {
        i.pointer
            .any_released()
            .then(|| i.pointer.latest_pos())
            .flatten()
    })?;
    if !area.contains(pos) {
        return None;
    }
    let drag = egui::DragAndDrop::payload::<TabDrag>(ctx)?;
    egui::DragAndDrop::clear_payload(ctx);
    drop_command(tabs, drag.tab, insert_index(tab_rects, pos))
}

/// Forgets a tab drag whose release was lost. egui ends a drag only on a
/// release or Escape, so a release that never arrives (the window lost
/// focus, or the pointer left it, with the button down) leaves the payload
/// set, and the next click's release would drop it. A press while a tab is
/// still being dragged proves the release was lost: the payload goes before
/// any tab reads it this frame (a drag that starts this frame sets it after).
/// Only a frame whose first button event is a press: a release then a press
/// in one frame is a drop, then a new click.
/// Focus loss and the pointer leaving do not clear it themselves: a tab
/// dragged out to another window leaves this one with the button down.
fn forget_lost_drag(ctx: &egui::Context) {
    let pressed_first = ctx.input(|i| {
        i.events.iter().find_map(|e| match e {
            egui::Event::PointerButton { pressed, .. } => Some(*pressed),
            _ => None,
        }) == Some(true)
    });
    if pressed_first && egui::DragAndDrop::has_payload_of_type::<TabDrag>(ctx) {
        egui::DragAndDrop::clear_payload(ctx);
    }
}

/// A tab's width, gap included, for a title `text_w` wide. Every tab
/// reserves room for the tint dot and a status marker (or the hover close
/// button) whether they show or not (R25), so none appearing, and no change
/// of state, alters a tab's width: a wrapped row never gains or loses a tab,
/// which would resize every terminal.
fn tab_width(text_w: f32) -> f32 {
    text_w + 2.0 * PAD + GAP + MARK_W + TINT_W
}

struct TabInput<'a> {
    index: usize,
    id: TabId,
    title: &'a str,
    full_title: &'a str,
    width: f32,
    active: bool,
    /// Scroll the tab into view: it became active this frame.
    reveal: bool,
    /// This frame's tab list (the tab is `tabs[index]`).
    tabs: &'a [TabView],
    deco: &'a TabDeco,
    marker: Option<Marker>,
    message: Option<&'a str>,
    /// The tab's focused terminal.
    focused: TerminalId,
    /// That terminal's activity panel item.
    panel: PanelItem,
    /// The window mode, for the tab menu.
    window_mode: WindowMode,
}

/// A tab's accessibility label and tooltip: its full title, then its
/// status and status message. Built only when asked for: the tooltip while
/// hovered, the label when an accessibility tree is being produced.
fn describe_tab(resp: &egui::Response, tab: &TabInput<'_>) {
    let marker = tab.marker;
    resp.widget_info(|| {
        let label = match marker {
            Some(m) => match tab.message {
                Some(msg) => format!("{}, {}: {msg}", tab.full_title, m.label),
                None => format!("{}, {}", tab.full_title, m.label),
            },
            None => tab.full_title.to_owned(),
        };
        egui::WidgetInfo::labeled(egui::Role::Button, true, label)
    });
    if tab.title != tab.full_title || marker.is_some() {
        resp.clone().on_hover_ui(|ui| {
            if tab.title != tab.full_title {
                ui.label(tab.full_title);
            }
            if let Some(m) = marker {
                match tab.message {
                    Some(msg) => ui.label(format!("{}: {msg}", m.label)),
                    None => ui.label(m.label),
                };
            }
        });
    }
}

/// The font of a tab's title, and of the hover `×` beside it, so the glyph
/// has the title's weight: Inter Medium on the active tab, `font` (regular)
/// on the others.
fn title_font(active: bool, font: &FontId) -> FontId {
    if active {
        chrome::medium(font.size)
    } else {
        font.clone()
    }
}

/// Paints a tab's fill, tint dot, title and branch label.
fn paint_tab_face(
    painter: &egui::Painter,
    rect: Rect,
    tab: &TabInput<'_>,
    hovered: bool,
    font: &FontId,
    colors: &ChromeColors,
) {
    // Every tab is a pill: rest, hover and selected each have their own fill,
    // and the text is guarded against it (`tab_text` on the first two).
    let fill = if tab.active {
        colors.tab_active
    } else if hovered {
        colors.tab_hover
    } else {
        colors.tab
    };
    let (title_color, second_color) = if tab.active {
        (colors.strong, colors.text)
    } else {
        (colors.tab_text, colors.tab_text)
    };
    let title_font = title_font(tab.active, font);
    painter.rect_filled(rect, CornerRadius::same(RADIUS), fill);
    if let Some(t) = tab.deco.tint {
        painter.circle_filled(
            pos2(rect.left() + PAD + TINT_D / 2.0, rect.center().y),
            TINT_D / 2.0,
            chrome::color32(t),
        );
    }
    let title_rect = painter.text(
        pos2(rect.left() + PAD + TINT_W, rect.center().y),
        Align2::LEFT_CENTER,
        tab.title,
        title_font.clone(),
        title_color,
    );
    if let Some(branch) = &tab.deco.branch {
        painter.text(
            pos2(title_rect.right() + PAD / 2.0, rect.center().y),
            Align2::LEFT_CENTER,
            branch,
            font.clone(),
            second_color,
        );
    }
}

/// Whether the pointer at `pos` (if there is one) is on the marker `slot`:
/// the hover close button's highlight and its click share this test.
fn on_slot(slot: Rect, pos: Option<egui::Pos2>) -> bool {
    pos.is_some_and(|p| slot.contains(p))
}

/// What a click at `pos` on tab `index` does: close it if the pointer is on
/// the marker `slot` (the hover close button), otherwise select it.
fn click_command(index: usize, slot: Rect, pos: Option<egui::Pos2>) -> Command {
    if on_slot(slot, pos) {
        Command::CloseTab(index)
    } else {
        Command::SelectTab(index)
    }
}

/// A tab widget's id: from its [`TabId`], not its position, so its hover,
/// drag and open menu follow the tab when the list changes.
fn tab_widget_id(tab: TabId) -> egui::Id {
    egui::Id::unique(("jetty-tab", tab))
}

/// What dropping the dragged tab `dragged` in the gap `gap` of `tabs`
/// (this frame's list, counted before the tab leaves it, as
/// [`insert_index`] counts) does: it moves the tab from its index in
/// `tabs`. The server's `MoveTab` removes the tab at `from`, then inserts it
/// at `to`, so a gap past the tab is one less; no gap (beside every row)
/// is the end. A drop in either gap beside the tab, or of a tab no longer in
/// the list, moves nothing.
fn drop_command(tabs: &[TabView], dragged: TabId, gap: Option<usize>) -> Option<Command> {
    let from = tabs.iter().position(|t| t.id == dragged)?;
    let to = match gap {
        Some(g) if g > from => g - 1,
        Some(g) => g,
        None => tabs.len() - 1,
    };
    (from != to).then_some(Command::MoveTab { from, to })
}

/// The part of `rect` inside `clip`: [`Rect::NOTHING`], which no point is
/// on, when none of it is.
fn visible_part(rect: Rect, clip: Rect) -> Rect {
    let part = rect.intersect(clip);
    if part.is_positive() {
        part
    } else {
        Rect::NOTHING
    }
}

/// Draws one tab; returns the part of it in view (see [`visible_part`])
/// and the command given to it, if any.
fn draw_tab(
    ui: &mut Ui,
    tab: &TabInput<'_>,
    font: &FontId,
    colors: &ChromeColors,
    workspaces: &[SwitcherEntry],
) -> (Rect, Option<Command>) {
    let (_, rect) = ui.allocate_space(vec2(tab.width, TAB_H));
    // A drop and its outline see only the part of the tab in view: none of
    // a tab scrolled out of sight (behind "+ New", or a row scrolled away).
    let visible = visible_part(rect, ui.clip_rect());
    if tab.reveal {
        ui.scroll_to_rect(rect, None);
    }
    let resp = ui.interact(rect, tab_widget_id(tab.id), Sense::CLICK | Sense::DRAG);
    let hovered = resp.hovered();
    paint_tab_face(ui.painter(), rect, tab, hovered, font, colors);
    let painter = ui.painter();
    let slot = marker_slot(rect);
    if hovered {
        let over = on_slot(slot, ui.input(|i| i.pointer.hover_pos()));
        let color = if over { colors.strong } else { colors.text };
        painter.text(
            slot.center(),
            Align2::CENTER_CENTER,
            "×",
            title_font(tab.active, font),
            color,
        );
    } else if let Some(m) = &tab.marker {
        draw_marker(painter, slot, m);
    }

    let mut picked = None;
    if resp.clicked() {
        picked = Some(click_command(tab.index, slot, resp.interact_pointer_pos()));
    }
    if resp.middle_clicked() {
        picked = Some(Command::CloseTab(tab.index));
    }
    resp.dnd_set_drag_payload(TabDrag { tab: tab.id });
    // Outlined only where a drop would move the dragged tab: not on itself,
    // nor on the near half of a neighbour (see [`drop_command`]).
    if let Some(d) = resp.dnd_hover_payload::<TabDrag>()
        && let Some(pos) = ui.ctx().pointer_latest_pos()
        && drop_command(tab.tabs, d.tab, Some(gap_beside(tab.index, visible, pos))).is_some()
    {
        ui.painter().rect_stroke(
            rect,
            CornerRadius::same(RADIUS),
            (1.0, ui.visuals().selection.stroke.color),
            egui::StrokeKind::Inside,
        );
    }
    describe_tab(&resp, tab);
    let styles = chrome::menu_styles(ui.ctx(), colors);
    egui::Popup::context_menu(&resp)
        .style(styles.popup.clone())
        .show(|ui| {
            let (index, count) = (tab.index, tab.tabs.len());
            if let Some(c) = tab_menu(
                ui,
                index,
                count,
                workspaces,
                tab.focused,
                tab.panel,
                tab.window_mode,
                &styles,
            ) {
                picked = Some(c);
            }
        });
    (visible, picked)
}

/// The status message of a tab's loudest terminal: the first terminal of
/// the tab whose status equals the tab's and that has a message.
#[must_use]
pub fn tab_message<'a, S: BuildHasher>(
    tab: &TabView,
    terminals: &'a HashMap<TerminalId, TerminalView, S>,
) -> Option<&'a str> {
    tab.layout.nodes.iter().find_map(|n| match n {
        LayoutNode::Leaf(t) => terminals
            .get(t)
            .filter(|v| v.status == tab.status)
            .and_then(|v| v.status_msg.as_deref()),
        _ => None,
    })
}

/// Draws a status marker centred in `slot` (see [`marker_slot`]): a filled
/// circle or a ring, smaller for New output. Painter shapes only, never
/// animated.
fn draw_marker(painter: &egui::Painter, slot: Rect, m: &Marker) {
    let center = slot.center();
    if m.small {
        painter.circle_filled(center, MARK_R * 0.5, m.color);
    } else if m.filled {
        painter.circle_filled(center, MARK_R, m.color);
    } else {
        painter.circle_stroke(center, MARK_R - 0.75, (1.5, m.color));
    }
}

fn text_width(ui: &Ui, text: &str, font: &FontId) -> f32 {
    ui.painter()
        .layout_no_wrap(text.to_owned(), font.clone(), Color32::WHITE)
        .size()
        .x
}

/// The title cut to [`MAX_TITLE`] characters; an empty title shows as "Terminal".
/// Written into `out`, which keeps its capacity.
fn short_title_into(title: &str, out: &mut String) {
    out.clear();
    if title.is_empty() {
        out.push_str("Terminal");
        return;
    }
    match title.char_indices().nth(MAX_TITLE) {
        Some((cut, _)) => {
            out.push_str(&title[..cut]);
            out.push('…');
        }
        None => out.push_str(title),
    }
}

/// Splits tabs of the given widths into rows for a bar `available` wide:
/// `order` gets the tab indices, `rows` the ranges of `order` that make each
/// row. Both are cleared first and keep their capacity.
///
/// `Wrap` fills rows greedily, left to right; a tab wider than the bar gets
/// a row of its own. `Scroll` keeps every tab on one row (the bar scrolls).
/// No tabs gives no rows.
pub fn tab_rows_into(
    widths: &[f32],
    available: f32,
    style: TabStyle,
    order: &mut Vec<usize>,
    rows: &mut Vec<std::ops::Range<usize>>,
) {
    order.clear();
    rows.clear();
    if widths.is_empty() {
        return;
    }
    order.extend(0..widths.len());
    if style == TabStyle::Scroll {
        rows.push(0..widths.len());
        return;
    }
    let mut start = 0;
    let mut used = 0.0;
    for (i, &w) in widths.iter().enumerate() {
        if i > start && used + w > available {
            rows.push(start..i);
            start = i;
            used = 0.0;
        }
        used += w;
    }
    rows.push(start..widths.len());
}

#[cfg(test)]
mod tests {
    use super::*;
    use jetty_protocol::StatusView;

    #[test]
    fn every_tab_reserves_the_marker_and_tint_width() {
        assert_eq!(tab_width(50.0), 50.0 + 2.0 * PAD + GAP + MARK_W + TINT_W);
    }

    #[test]
    fn titles_are_measured_in_the_active_tabs_font() {
        let mut style = egui::Style::default();
        chrome::apply_style_to(
            &mut style,
            &chrome::chrome_colors(&jetty_config::ColorScheme::default()),
        );
        let f = measure_font(&style);
        assert_eq!(f.family, egui::FontFamily::Name(chrome::MEDIUM.into()));
        assert_eq!(f.size, TextStyle::Button.resolve(&style).size);
    }

    #[test]
    fn the_close_button_has_the_titles_font() {
        let regular = FontId::proportional(13.5);
        assert_eq!(title_font(false, &regular), regular);
        let active = title_font(true, &regular);
        assert_eq!(active, chrome::medium(13.5));
        assert_ne!(active, regular);
    }

    #[test]
    fn a_click_on_the_slot_closes_elsewhere_selects() {
        let tab = Rect::from_min_size(pos2(10.0, 0.0), vec2(120.0, TAB_H));
        let slot = marker_slot(tab);
        assert_eq!(
            click_command(2, slot, Some(slot.center())),
            Command::CloseTab(2)
        );
        assert_eq!(
            click_command(2, slot, Some(pos2(tab.left() + 5.0, tab.center().y))),
            Command::SelectTab(2)
        );
        assert_eq!(click_command(2, slot, None), Command::SelectTab(2));
    }

    #[test]
    fn the_close_button_shares_the_marker_slot() {
        let tab = Rect::from_min_size(pos2(10.0, 0.0), vec2(120.0, TAB_H));
        let slot = marker_slot(tab);
        assert!(tab.contains_rect(slot));
        assert_eq!(slot.right(), tab.right() - PAD);
        assert_eq!(slot.width(), MARK_W);
    }

    /// A bar drawn in real frames (Inter installed) in a window (600 × 400
    /// unless set), with what the tests look at.
    struct Bar {
        ctx: egui::Context,
        cache: TabBarCache,
        style: TabStyle,
        decos: Vec<TabDeco>,
        /// The window's size, in points.
        window: egui::Vec2,
        /// The active tab of every [`Bar::step`] frame.
        active: usize,
        /// Where each tab was drawn in the last frame, in index order.
        rects: Vec<Rect>,
        /// The shapes of the last frame.
        shapes: Vec<egui::epaint::ClippedShape>,
        /// egui's clock at the last frame, in seconds.
        time: f64,
    }

    /// One frame of a [`Bar`]: the tab list it draws, the active tab,
    /// egui's clock and the input events.
    struct BarFrame<'a> {
        tabs: &'a [TabView],
        active: usize,
        time: f64,
        events: Vec<egui::Event>,
    }

    /// The time between two [`Bar::step`] frames.
    const STEP: f64 = 1.0 / 60.0;

    impl Bar {
        fn new(style: TabStyle, decos: &[TabDeco]) -> Self {
            let ctx = egui::Context::default();
            ctx.set_fonts(chrome::fonts());
            Self {
                ctx,
                cache: TabBarCache::default(),
                style,
                decos: decos.to_vec(),
                window: vec2(600.0, 400.0),
                active: 0,
                rects: Vec::new(),
                shapes: Vec::new(),
                time: 0.0,
            }
        }

        /// Runs `tab_bar` for one frame; returns what it picked.
        fn frame(&mut self, f: BarFrame<'_>) -> Option<Command> {
            let colors = chrome::chrome_colors(&jetty_config::ColorScheme::default());
            let terminals = HashMap::new();
            let panel = |_| PanelItem::default();
            let mut picked = None;
            let mut out = self.ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), self.window)),
                    time: Some(f.time),
                    events: f.events,
                    ..Default::default()
                },
                |ui| {
                    let model = TabBarModel {
                        tabs: f.tabs,
                        decos: &self.decos,
                        active: f.active,
                        style: self.style,
                        max_height: self.window.y / 3.0,
                        profiles: &[],
                        shortcuts: &NewShortcuts::default(),
                        focused: None,
                        workspaces: &[],
                        terminals: &terminals,
                        panel: &panel,
                        colors: &colors,
                        window_mode: WindowMode::Window,
                    };
                    picked = tab_bar(ui, &model, &mut self.cache, &mut self.rects).picked;
                },
            );
            out.textures_delta.clear();
            self.shapes = out.shapes;
            self.time = f.time;
            picked
        }

        /// Runs a frame [`STEP`] after the last one, with tab
        /// [`Bar::active`] active (tab 0 unless set).
        fn step(&mut self, tabs: &[TabView], events: Vec<egui::Event>) -> Option<Command> {
            let time = self.time + STEP;
            self.frame(BarFrame {
                tabs,
                active: self.active,
                time,
                events,
            })
        }

        /// The rect of the text `text` the last frame drew, anywhere.
        fn text_rect(&self, text: &str) -> Option<Rect> {
            self.shapes.iter().find_map(|cs| match &cs.shape {
                egui::Shape::Text(t) if t.galley.text() == text => {
                    Some(Rect::from_min_size(t.pos, t.galley.size()))
                }
                _ => None,
            })
        }

        /// The tabs the last frame outlined as a drop target, in index order.
        fn outlined(&self) -> Vec<usize> {
            (0..self.rects.len())
                .filter(|&i| {
                    self.shapes.iter().any(|cs| match &cs.shape {
                        egui::Shape::Rect(r) => r.rect == self.rects[i] && r.stroke.width > 0.0,
                        _ => false,
                    })
                })
                .collect()
        }

        fn rows(&self) -> Vec<Vec<usize>> {
            self.cache
                .rows
                .iter()
                .map(|r| self.cache.order[r.clone()].to_vec())
                .collect()
        }

        /// The rect of the text `text` the last frame drew inside `tab`.
        fn text_in(&self, tab: Rect, text: &str) -> Rect {
            self.shapes
                .iter()
                .find_map(|cs| match &cs.shape {
                    egui::Shape::Text(t) if t.galley.text() == text && tab.contains(t.pos) => {
                        Some(Rect::from_min_size(t.pos, t.galley.size()))
                    }
                    _ => None,
                })
                .unwrap_or_else(|| panic!("no text {text:?} drawn in {tab:?}"))
        }

        /// The width of `text` in `font`, measured as the bar measures.
        fn width(&self, text: &str, font: FontId) -> f32 {
            self.ctx.fonts_mut(|f| {
                f.layout_no_wrap(text.to_owned(), font, Color32::WHITE)
                    .size()
                    .x
            })
        }
    }

    const TITLES: [&str; 10] = [
        "zsh",
        "vim",
        "cargo watch",
        "ssh prod",
        "htop",
        "a",
        "bb",
        "ccc",
        "dddd",
        "eeeee",
    ];

    /// Runs `tab_bar` in a real frame (Inter installed) for the ten
    /// `TITLES` in a bar 600 wide, in a window tall enough that every row is
    /// in view (a third of it is more than ten rows).
    fn draw_bar(active: usize, status: Option<StatusView>, decos: &[TabDeco]) -> Bar {
        let mut all = tabs(&TITLES);
        if let Some(s) = status {
            all[3].status = s;
        }
        let mut bar = Bar::new(TabStyle::Wrap, decos);
        bar.window = vec2(600.0, 1600.0);
        for _ in 0..2 {
            // The first frame installs the fonts.
            bar.frame(BarFrame {
                tabs: &all,
                active,
                time: 0.0,
                events: Vec::new(),
            });
        }
        bar
    }

    /// Five tabs, ids 0 to 4. Tabs 3 and 4 share a title: the tab that
    /// slides into position 3 looks like the one that left it.
    fn five_tabs() -> Vec<TabView> {
        tabs(&["zsh", "vim", "htop", "zsh", "zsh"])
    }

    /// A bar of `list`, after the frames that install the fonts.
    fn bar_of(list: &[TabView]) -> Bar {
        let mut bar = Bar::new(TabStyle::Wrap, &[]);
        bar.step(list, Vec::new());
        bar.step(list, Vec::new());
        bar
    }

    fn button(pos: egui::Pos2, button: egui::PointerButton, pressed: bool) -> egui::Event {
        egui::Event::PointerButton {
            pos,
            button,
            pressed,
            modifiers: egui::Modifiers::NONE,
        }
    }

    /// Presses on tab `from` of `list` and drags it onto `onto` (a point);
    /// returns what each frame picked.
    fn start_drag(
        bar: &mut Bar,
        list: &[TabView],
        from: usize,
        onto: egui::Pos2,
    ) -> Vec<Option<Command>> {
        let at = bar.rects[from].center();
        let picked = vec![
            bar.step(list, vec![egui::Event::PointerMoved(at)]),
            bar.step(list, vec![button(at, egui::PointerButton::Primary, true)]),
            bar.step(list, vec![egui::Event::PointerMoved(at + vec2(10.0, 0.0))]),
            bar.step(list, vec![egui::Event::PointerMoved(onto)]),
            bar.step(list, Vec::new()),
        ];
        assert_eq!(
            dragged(bar),
            Some(list[from].id),
            "the drag of tab {from} started"
        );
        picked
    }

    /// The tab the drag-and-drop payload names, if a tab is being dragged.
    fn dragged(bar: &Bar) -> Option<TabId> {
        egui::DragAndDrop::payload::<TabDrag>(&bar.ctx).map(|d| d.tab)
    }

    /// Clicks the primary button at `at`, after moving there; returns what
    /// each frame picked.
    fn click(bar: &mut Bar, list: &[TabView], at: egui::Pos2) -> Vec<Option<Command>> {
        vec![
            bar.step(list, vec![egui::Event::PointerMoved(at)]),
            bar.step(list, vec![button(at, egui::PointerButton::Primary, true)]),
            bar.step(list, vec![button(at, egui::PointerButton::Primary, false)]),
        ]
    }

    /// Releases the primary button at `at`, after moving there, over two
    /// frames of `list`; returns what each frame picked.
    fn release(bar: &mut Bar, list: &[TabView], at: egui::Pos2) -> Vec<Option<Command>> {
        vec![
            bar.step(list, vec![egui::Event::PointerMoved(at)]),
            bar.step(list, vec![button(at, egui::PointerButton::Primary, false)]),
        ]
    }

    /// The commands among `picked`.
    fn commands(picked: Vec<Option<Command>>) -> Vec<Command> {
        picked.into_iter().flatten().collect()
    }

    /// A point on the left half of `tab`, a quarter of its width in.
    fn front(tab: Rect) -> egui::Pos2 {
        tab.left_center() + vec2(tab.width() / 4.0, 0.0)
    }

    /// A point on the right half of `tab`, a quarter of its width in.
    fn back(tab: Rect) -> egui::Pos2 {
        tab.right_center() - vec2(tab.width() / 4.0, 0.0)
    }

    /// Drags tab `from` of `list` and drops it at `at`; returns the
    /// commands given.
    fn drop_at(bar: &mut Bar, list: &[TabView], from: usize, at: egui::Pos2) -> Vec<Command> {
        let mut picked = start_drag(bar, list, from, at);
        picked.extend(release(bar, list, at));
        commands(picked)
    }

    #[test]
    fn a_drop_moves_the_dragged_tab_after_an_earlier_tab_closes() {
        let all = five_tabs();
        let mut bar = bar_of(&all);
        let first = front(bar.rects[0]);
        let mut picked = start_drag(&mut bar, &all, 3, first);
        // Tab 1's shell exits before the release: the dragged tab (id 3)
        // is now at index 2, and the other "zsh" (id 4) at index 3.
        let mut closed = all.clone();
        closed.remove(1);
        picked.push(bar.step(&closed, Vec::new()));
        picked.extend(release(&mut bar, &closed, first));
        assert_eq!(commands(picked), vec![Command::MoveTab { from: 2, to: 0 }]);
    }

    #[test]
    fn a_drop_moves_the_dragged_tab_after_a_tab_is_inserted_before_it() {
        let all = five_tabs();
        let mut bar = bar_of(&all);
        let first = front(bar.rects[0]);
        let mut picked = start_drag(&mut bar, &all, 3, first);
        // Promote Pane to Tab inserts a "zsh" tab (id 9) first: the dragged
        // tab is now at index 4, and the drop lands on the new tab.
        let mut inserted = all.clone();
        inserted.insert(0, tabs(&["zsh"]).remove(0));
        inserted[0].id = TabId::from(9);
        picked.push(bar.step(&inserted, Vec::new()));
        let onto = front(bar.rects[0]);
        picked.extend(release(&mut bar, &inserted, onto));
        assert_eq!(commands(picked), vec![Command::MoveTab { from: 4, to: 0 }]);
    }

    #[test]
    fn a_drag_whose_tab_is_gone_drops_nothing() {
        let all = five_tabs();
        let mut bar = bar_of(&all);
        let first = bar.rects[0].center();
        let mut picked = start_drag(&mut bar, &all, 3, first);
        // The dragged tab's own shell exits before the release.
        let mut closed = all.clone();
        closed.remove(3);
        picked.push(bar.step(&closed, Vec::new()));
        picked.extend(release(&mut bar, &closed, first));
        assert_eq!(commands(picked), Vec::<Command>::new());
    }

    #[test]
    fn a_click_after_a_lost_tab_release_selects() {
        let all = five_tabs();
        // The drag's release never arrives: the window loses focus with the
        // button still down, or the pointer leaves the window.
        let lost: [(&str, Vec<egui::Event>); 2] = [
            ("focus lost", vec![egui::Event::WindowFocused(false)]),
            ("pointer gone", vec![egui::Event::PointerGone]),
        ];
        for (how, events) in lost {
            let mut bar = bar_of(&all);
            let first = bar.rects[0].center();
            let mut picked = start_drag(&mut bar, &all, 3, first);
            picked.push(bar.step(&all, events));
            picked.push(bar.step(&all, Vec::new()));
            // Leaving the window with the button down may be a drag out to
            // another window: the drag is kept until the next press.
            assert_eq!(dragged(&bar), Some(TabId::from(3)), "{how}: drag kept");
            picked.push(bar.step(&all, vec![egui::Event::WindowFocused(true)]));
            assert_eq!(commands(picked), Vec::<Command>::new(), "{how}: no drop");
            let second = bar.rects[1].center();
            let picked = click(&mut bar, &all, second);
            assert_eq!(
                commands(picked),
                vec![Command::SelectTab(1)],
                "{how}: the click selects"
            );
            assert_eq!(dragged(&bar), None, "{how}: no drag is left");
        }
        // After a lost release, a click whose press and release arrive in one
        // frame still selects.
        let mut bar = bar_of(&all);
        let first = bar.rects[0].center();
        let mut picked = start_drag(&mut bar, &all, 3, first);
        picked.push(bar.step(&all, vec![egui::Event::WindowFocused(false)]));
        picked.push(bar.step(&all, vec![egui::Event::WindowFocused(true)]));
        let second = bar.rects[1].center();
        picked.push(bar.step(&all, vec![egui::Event::PointerMoved(second)]));
        picked.push(bar.step(
            &all,
            vec![
                button(second, egui::PointerButton::Primary, true),
                button(second, egui::PointerButton::Primary, false),
            ],
        ));
        assert_eq!(commands(picked), vec![Command::SelectTab(1)], "one frame");
        assert_eq!(dragged(&bar), None, "one frame: no drag is left");
        // A release that does arrive, with the next press in the same frame,
        // is still a drop.
        let mut bar = bar_of(&all);
        let at = front(bar.rects[0]);
        let mut picked = start_drag(&mut bar, &all, 3, at);
        picked.push(bar.step(
            &all,
            vec![
                button(at, egui::PointerButton::Primary, false),
                button(at, egui::PointerButton::Primary, true),
            ],
        ));
        assert_eq!(commands(picked), vec![Command::MoveTab { from: 3, to: 0 }]);
    }

    #[test]
    fn a_same_window_drop_lands_by_the_half_hit() {
        // The server's MoveTab removes the tab at `from`, then inserts it at
        // `to`: the gap a drop hits counts one less past the dragged tab.
        let all = five_tabs();
        let mut bar = bar_of(&all);
        assert_eq!(bar.rows().len(), 1, "five tabs fit one row");
        let r = bar.rects.clone();
        let mv = |from, to| vec![Command::MoveTab { from, to }];
        let none = Vec::<Command>::new();
        // Before or after a tab by the half hit.
        assert_eq!(drop_at(&mut bar, &all, 3, back(r[0])), mv(3, 1));
        assert_eq!(drop_at(&mut bar, &all, 3, front(r[0])), mv(3, 0));
        assert_eq!(drop_at(&mut bar, &all, 1, front(r[3])), mv(1, 2));
        assert_eq!(drop_at(&mut bar, &all, 1, back(r[3])), mv(1, 3));
        // On the dragged tab itself, either half: no move.
        assert_eq!(drop_at(&mut bar, &all, 2, front(r[2])), none, "own front");
        assert_eq!(drop_at(&mut bar, &all, 2, back(r[2])), none, "own back");
        // On a neighbour's near half: the gap beside the dragged tab.
        assert_eq!(drop_at(&mut bar, &all, 2, back(r[1])), none, "left near");
        assert_eq!(drop_at(&mut bar, &all, 2, front(r[3])), none, "right near");
        // The bar's empty space, past the last tab: to the end.
        let past = pos2(r[4].right() + 150.0, r[4].center().y);
        assert_eq!(drop_at(&mut bar, &all, 1, past), mv(1, 4), "past the end");
        assert_eq!(drop_at(&mut bar, &all, 4, past), none, "already last");
        // Off the bar, the release is the app's (a drag out, or a cancel):
        // beside the window at a row's height, and over the panes.
        let beside = pos2(-5.0, r[0].center().y);
        assert_eq!(drop_at(&mut bar, &all, 3, beside), none, "outside");
        let below = pos2(r[0].center().x, 300.0);
        assert_eq!(drop_at(&mut bar, &all, 3, below), none, "over the panes");

        // Wrapped rows (Wrap style): the ten titles take more than one row.
        let ten = tabs(&TITLES);
        let mut bar = bar_of(&ten);
        let rows = bar.rows();
        assert!(
            rows.len() > 1,
            "the bar must wrap for this to mean anything"
        );
        let r = bar.rects.clone();
        let (end0, start1) = (rows[0][rows[0].len() - 1], rows[1][0]);
        assert_eq!(start1, end0 + 1);
        // The second row's first tab, front half: before it.
        assert_eq!(
            drop_at(&mut bar, &ten, 0, front(r[start1])),
            mv(0, start1 - 1)
        );
        assert_eq!(drop_at(&mut bar, &ten, 9, front(r[start1])), mv(9, start1));
        // The first row's last tab, back half: the same gap.
        assert_eq!(drop_at(&mut bar, &ten, 0, back(r[end0])), mv(0, end0));
        // Between the rows, on no row of tabs: to the end.
        let (above, below) = (r[end0].bottom(), r[start1].top());
        assert!(
            above < below,
            "the rows must have a gap for this to mean anything"
        );
        let between = pos2(r[start1].center().x, f32::midpoint(above, below));
        assert_eq!(
            drop_at(&mut bar, &ten, 0, between),
            mv(0, 9),
            "between rows"
        );
    }

    #[test]
    fn a_tab_is_outlined_only_where_a_drop_would_move_the_dragged_tab() {
        let all = five_tabs();
        let mut bar = bar_of(&all);
        let r = bar.rects.clone();
        // Dragging tab 2: each point, and the tabs outlined there.
        let mut picked = start_drag(&mut bar, &all, 2, back(r[1]));
        let mut seen = vec![("left near", bar.outlined())];
        for (name, at) in [
            ("left far", front(r[1])),
            ("own front", front(r[2])),
            ("own back", back(r[2])),
            ("right near", front(r[3])),
            ("right far", back(r[3])),
        ] {
            picked.push(bar.step(&all, vec![egui::Event::PointerMoved(at)]));
            seen.push((name, bar.outlined()));
        }
        assert_eq!(
            seen,
            vec![
                ("left near", vec![]),
                ("left far", vec![1]),
                ("own front", vec![]),
                ("own back", vec![]),
                ("right near", vec![]),
                ("right far", vec![3]),
            ]
        );
        assert_eq!(commands(picked), Vec::<Command>::new());
    }

    /// Right-clicks tab `index` of `list` and draws its menu; returns what
    /// each frame picked.
    fn open_menu(bar: &mut Bar, list: &[TabView], index: usize) -> Vec<Option<Command>> {
        let at = bar.rects[index].center();
        let picked = vec![
            bar.step(list, vec![egui::Event::PointerMoved(at)]),
            bar.step(list, vec![button(at, egui::PointerButton::Secondary, true)]),
            bar.step(
                list,
                vec![button(at, egui::PointerButton::Secondary, false)],
            ),
            bar.step(list, Vec::new()),
        ];
        assert!(bar.text_rect("Close").is_some(), "the tab menu is open");
        picked
    }

    /// Clicks the menu entry `entry` of the last frame; returns what each
    /// frame picked.
    fn click_entry(bar: &mut Bar, list: &[TabView], entry: &str) -> Vec<Option<Command>> {
        let at = bar
            .text_rect(entry)
            .unwrap_or_else(|| panic!("no menu entry {entry:?}"))
            .center();
        vec![
            bar.step(list, vec![egui::Event::PointerMoved(at)]),
            bar.step(list, vec![button(at, egui::PointerButton::Primary, true)]),
            bar.step(list, vec![button(at, egui::PointerButton::Primary, false)]),
        ]
    }

    #[test]
    fn an_open_tab_menu_stays_on_its_tab() {
        let all = five_tabs();
        let mut bar = bar_of(&all);
        let mut picked = open_menu(&mut bar, &all, 3);
        // Tab 1 closes while the menu is open: its tab (id 3) is now at
        // index 2, and the other "zsh" (id 4) slides into index 3.
        let mut closed = all.clone();
        closed.remove(1);
        picked.push(bar.step(&closed, Vec::new()));
        assert!(bar.text_rect("Close").is_some(), "the menu is still open");
        picked.extend(click_entry(&mut bar, &closed, "Close"));
        assert_eq!(commands(picked), vec![Command::CloseTab(2)]);
    }

    #[test]
    fn a_tab_menu_whose_tab_closes_closes() {
        let all = five_tabs();
        let mut bar = bar_of(&all);
        let mut picked = open_menu(&mut bar, &all, 3);
        // The menu's own tab closes; the other "zsh" slides into its place.
        let mut closed = all.clone();
        closed.remove(3);
        picked.push(bar.step(&closed, Vec::new()));
        picked.push(bar.step(&closed, Vec::new()));
        assert!(!egui::Popup::is_any_open(&bar.ctx), "the menu closed");
        assert_eq!(bar.text_rect("Close"), None, "no menu is drawn");
        assert_eq!(commands(picked), Vec::<Command>::new());
    }

    /// The cached widths and the wrapped rows of a bar.
    fn laid_out(
        active: usize,
        status: Option<StatusView>,
        decos: &[TabDeco],
    ) -> (Vec<f32>, Vec<Vec<usize>>) {
        let bar = draw_bar(active, status, decos);
        (bar.cache.widths.clone(), bar.rows())
    }

    #[test]
    fn every_title_is_measured_in_the_medium_font() {
        let bar = draw_bar(0, None, &[]);
        let style = egui::Style::default();
        let size = TextStyle::Button.resolve(&style).size;
        // The medium weight must be wider than the regular one for this to
        // tell the two apart.
        let regular = FontId::proportional(size);
        let wider = TITLES
            .iter()
            .filter(|t| bar.width(t, chrome::medium(size)) > bar.width(t, regular.clone()))
            .count();
        assert!(wider > 0, "Inter Medium must measure wider than Regular");
        for (title, w) in TITLES.iter().zip(&bar.cache.widths) {
            assert_eq!(*w, tab_width(bar.width(title, chrome::medium(size))));
        }
    }

    #[test]
    fn a_branch_label_beside_a_medium_title_neither_overlaps_nor_widens() {
        let branch = "feature/long-branch-name";
        let decos: Vec<TabDeco> = (0..TITLES.len())
            .map(|_| TabDeco {
                branch: Some(branch.to_owned()),
                tint: Some(jetty_config::Rgb(200, 80, 80)),
            })
            .collect();
        let on_first = draw_bar(0, None, &decos);
        let on_third = draw_bar(2, None, &decos);
        assert_eq!(on_first.cache.widths, on_third.cache.widths, "width");
        for (active, bar) in [(0, &on_first), (2, &on_third)] {
            for (i, title) in TITLES.iter().enumerate() {
                let tab = bar.rects[i];
                let (t, b) = (bar.text_in(tab, title), bar.text_in(tab, branch));
                assert!(
                    t.right() <= b.left(),
                    "tab {i} (active {active}): title ends at {}, label starts at {}",
                    t.right(),
                    b.left()
                );
                assert!(
                    b.right() <= marker_slot(tab).left(),
                    "tab {i} (active {active}): the label ends at {}, the marker slot starts at {}",
                    b.right(),
                    marker_slot(tab).left()
                );
            }
        }
    }

    #[test]
    fn a_tabs_state_never_changes_the_row_split() {
        let plain = laid_out(0, None, &[]);
        assert!(
            plain.1.len() > 1,
            "the bar must wrap for this to mean anything"
        );
        let tinted: Vec<TabDeco> = (0..10)
            .map(|_| TabDeco {
                branch: None,
                tint: Some(jetty_config::Rgb(200, 80, 80)),
            })
            .collect();
        assert_eq!(laid_out(4, None, &[]), plain, "another tab active");
        assert_eq!(
            laid_out(0, Some(StatusView::NeedsYou), &[]),
            plain,
            "a marker"
        );
        assert_eq!(laid_out(0, None, &tinted), plain, "tints arrive");
    }

    #[test]
    fn tab_message_comes_from_the_loudest_terminal() {
        let t = TerminalId::from;
        let mut tab = TabView::default();
        tab.layout.nodes = vec![
            LayoutNode::Leaf(t(1)),
            LayoutNode::Leaf(t(2)),
            LayoutNode::Leaf(t(3)),
        ];
        tab.status = StatusView::NeedsYou;
        let view = |n: u64, status, msg: Option<&str>| {
            let mut v = TerminalView::default();
            v.id = t(n);
            v.status = status;
            v.status_msg = msg.map(str::to_owned);
            (t(n), v)
        };
        let terms: HashMap<_, _> = [
            view(1, StatusView::Working, Some("thinking")),
            view(2, StatusView::NeedsYou, None),
            view(3, StatusView::NeedsYou, Some("allow rm?")),
        ]
        .into();
        assert_eq!(tab_message(&tab, &terms), Some("allow rm?"));
        tab.status = StatusView::Done;
        assert_eq!(tab_message(&tab, &terms), None);
    }

    fn tab_rows(widths: &[f32], available: f32, style: TabStyle) -> Vec<Vec<usize>> {
        let (mut order, mut rows) = (Vec::new(), Vec::new());
        tab_rows_into(widths, available, style, &mut order, &mut rows);
        rows.iter().map(|r| order[r.clone()].to_vec()).collect()
    }

    fn short_title(title: &str) -> String {
        let mut s = String::new();
        short_title_into(title, &mut s);
        s
    }

    fn tabs(titles: &[&str]) -> Vec<TabView> {
        titles
            .iter()
            .enumerate()
            .map(|(i, t)| {
                let mut v = TabView::default();
                v.id = TabId::from(u64::try_from(i).unwrap());
                v.title = (*t).to_owned();
                v
            })
            .collect()
    }

    /// `n` tabs titled "tab 0", "tab 1", …, ids 0 to `n - 1`.
    fn numbered(n: usize) -> Vec<TabView> {
        let titles: Vec<String> = (0..n).map(|i| format!("tab {i}")).collect();
        tabs(&titles.iter().map(String::as_str).collect::<Vec<_>>())
    }

    /// Steps `bar` over `list` for half a second of egui's clock, long
    /// enough for a scroll's animation to end.
    fn settle(bar: &mut Bar, list: &[TabView]) {
        for _ in 0..30 {
            bar.step(list, Vec::new());
        }
    }

    /// Whether the last frame drew tab `i` wholly inside the window and
    /// left of "+ New": none of it scrolled out of sight.
    fn shown_before_new(bar: &Bar, i: usize) -> bool {
        let new = bar.text_rect("+ New").expect("\"+ New\" is drawn");
        let tab = bar.rects[i];
        tab.is_positive()
            && tab.width() >= bar.cache.widths[i] - GAP - 0.5
            && tab.left() >= 0.0
            && tab.right() <= new.left().min(bar.window.x)
    }

    /// A mouse wheel turn that moves the content by `delta` points.
    fn wheel(delta: egui::Vec2) -> egui::Event {
        egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta,
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Wheel,
            modifiers: egui::Modifiers::NONE,
        }
    }

    #[test]
    fn scroll_style_shows_the_active_tab_and_the_new_button() {
        let all = numbered(40);
        let mut bar = Bar::new(TabStyle::Scroll, &[]);
        bar.active = 35;
        settle(&mut bar, &all);
        assert!(
            shown_before_new(&bar, 35),
            "the active tab is shown: {:?}",
            bar.rects[35]
        );
        let new = bar.text_rect("+ New").expect("\"+ New\" is drawn");
        assert!(
            new.right() <= bar.window.x,
            "\"+ New\" is in the window: {new:?}"
        );

        // The user scrolls back to the first tabs: the active tab, which did
        // not change, is not pulled back into view.
        bar.step(
            &all,
            vec![egui::Event::PointerMoved(pos2(100.0, TAB_H / 2.0))],
        );
        for _ in 0..10 {
            bar.step(&all, vec![wheel(vec2(1000.0, 0.0))]);
        }
        settle(&mut bar, &all);
        assert!(shown_before_new(&bar, 0), "scrolled back to the first tab");
        let new = bar.text_rect("+ New").expect("\"+ New\" is drawn");
        assert!(
            new.right() <= bar.window.x,
            "\"+ New\" is in the window at the first tabs: {new:?}"
        );
        assert!(
            !shown_before_new(&bar, 35),
            "the active tab is scrolled away"
        );
        settle(&mut bar, &all);
        assert!(!shown_before_new(&bar, 35), "and stays away");

        // Another tab becoming active is brought into view.
        bar.active = 39;
        settle(&mut bar, &all);
        assert!(
            shown_before_new(&bar, 39),
            "the new active tab is shown: {:?}",
            bar.rects[39]
        );
        let new = bar.text_rect("+ New").expect("\"+ New\" is drawn");
        assert!(new.right() <= bar.window.x, "\"+ New\" stays in the window");
    }

    #[test]
    fn a_drop_on_the_new_button_lands_beside_a_tab_in_view() {
        // Scroll style with more tabs than fit: tabs are scrolled out of
        // sight behind "+ New". A drop on it goes after the last tab the
        // user can see, as a drop past a row's last tab does.
        let all = numbered(40);
        let mut bar = Bar::new(TabStyle::Scroll, &[]);
        settle(&mut bar, &all);
        let new = bar.text_rect("+ New").expect("\"+ New\" is drawn");
        let seen = (0..all.len())
            .filter(|&i| bar.rects[i].is_positive() && bar.rects[i].right() <= new.left())
            .max()
            .expect("a tab is in view");
        assert!(
            seen < 20,
            "tabs are scrolled out of sight: tab {seen} is the last in view"
        );
        // The right end of the button, over tabs hidden behind it.
        let at = pos2(bar.window.x - 2.0, new.center().y);
        let moved = drop_at(&mut bar, &all, 1, at);
        assert_eq!(moved, vec![Command::MoveTab { from: 1, to: seen }]);
    }

    #[test]
    fn tab_rows_into_reuses_capacity() {
        let (mut order, mut rows) = (Vec::new(), Vec::new());
        let w = [50.0; 6];
        tab_rows_into(&w, 120.0, TabStyle::Wrap, &mut order, &mut rows);
        let (o, r) = (order.as_ptr(), rows.as_ptr());
        tab_rows_into(&w, 120.0, TabStyle::Wrap, &mut order, &mut rows);
        assert_eq!((order.as_ptr(), rows.as_ptr()), (o, r));
        assert_eq!(rows, vec![0..2, 2..4, 4..6]);
    }

    #[test]
    #[allow(clippy::cast_precision_loss)] // test: char counts stand in for pixel widths
    fn cache_refreshes_only_on_change() {
        let mut cache = TabBarCache::default();
        let mut t = tabs(&["zsh", "vim"]);
        assert!(cache.refresh(&t, &[], 1, |s| s.chars().count() as f32));
        let p = cache.titles[0].as_ptr();
        assert!(!cache.refresh(&t, &[], 1, |_| panic!("measured when unchanged")));
        assert_eq!(cache.titles[0].as_ptr(), p);
        t[1].title = "nvim".into();
        assert!(cache.refresh(&t, &[], 1, |s| s.chars().count() as f32));
        assert_eq!(cache.titles[1], "nvim");
        assert!(
            cache.refresh(&t, &[], 2, |s| s.chars().count() as f32),
            "font change"
        );
        t.pop();
        assert!(cache.refresh(&t, &[], 2, |s| s.chars().count() as f32));
        assert_eq!(cache.titles.len(), 1);
    }

    #[test]
    #[allow(clippy::cast_precision_loss)] // test: char counts stand in for pixel widths
    fn cache_remeasures_when_a_branch_label_changes() {
        let measure = |s: &str| s.chars().count() as f32;
        let mut cache = TabBarCache::default();
        let t = tabs(&["zsh"]);
        let deco = |b: Option<&str>| TabDeco {
            branch: b.map(str::to_owned),
            tint: None,
        };
        assert!(cache.refresh(&t, &[deco(None)], 1, measure));
        let bare = cache.widths[0];
        assert!(cache.refresh(&t, &[deco(Some("main"))], 1, measure));
        assert_eq!(cache.widths[0], bare + PAD / 2.0 + 4.0, "label measured");
        assert!(!cache.refresh(&t, &[deco(Some("main"))], 1, |_| panic!("unchanged")));
        assert!(cache.refresh(&t, &[deco(Some("feature"))], 1, measure));
        assert_eq!(cache.widths[0], bare + PAD / 2.0 + 7.0);
        assert!(cache.refresh(&t, &[], 1, measure), "decoration gone");
        assert_eq!(cache.widths[0], bare);
    }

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
