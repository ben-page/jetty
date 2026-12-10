//! The tab bar: row layout (pure, tested) and the egui widget.
//!
//! Click selects a tab, middle-click closes it, a tab dropped on the bar
//! goes before or after the tab under the pointer by the half hit, or last
//! when dropped beside every row (see [`crate::tab_drag::insert_index`]),
//! right-click opens the tab menu, "+ New" opens a new tab with the default
//! profile, and "▾" beside it lists the profiles (see
//! [`crate::new_button`]; Wrap style pins a "+" and a "▾" at the bar's right
//! end instead).
//! While a tab is dragged over the bar, it follows the pointer and the bar
//! opens an empty slot at the gap a drop would put it in (see
//! [`crate::tab_drag::flow`]); over the bar's empty space the slot opens
//! last and the space is outlined.
//! A tab dragged out of the window carries a [`TabDrag`] payload; the app
//! decides what its release means (see [`crate::tab_drag`]).

use std::collections::HashMap;
use std::f32::consts::{FRAC_PI_2, PI};
use std::hash::BuildHasher;

use egui::{
    Align2, Color32, CornerRadius, FontId, Painter, Pos2, Rect, Sense, Shape, Stroke, TextStyle,
    Ui, pos2, vec2,
};
use jetty_config::{TabStyle, WindowMode};
use jetty_protocol::{LayoutNode, TabId, TabView, TerminalId, TerminalView};

use crate::chrome::{self, ChromeColors};
use crate::context::TabDeco;
use crate::menus::{Command, PanelItem, tab_menu};
use crate::new_button::{NewShortcuts, PINNED_W, button_width, new_button, pinned_new_buttons};
use crate::profiles::ProfileLabel;
use crate::status::{Marker, marker};
use crate::tab_drag::{Place, Slot, flow, insert_index};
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
    /// Where each tab was placed this frame, in index order: the tabs are
    /// painted after every tab is placed (see [`tab_bar`]).
    placed: Vec<Placed>,
    /// Where each tab is drawn while a slot is open (see [`flow`]).
    display: Vec<Place>,
    /// The open slot's outline and its dashes.
    outline: Vec<Pos2>,
    dashes: Vec<Shape>,
    /// Scroll style's scroll offset that brings the open slot into view,
    /// for the next frame.
    scroll_to: Option<f32>,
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

impl TabBarCache {
    /// Brings the cache up to date for a frame of `model` in `ui`: the
    /// titles and widths, and the rows in the width the new-tab buttons
    /// leave. Returns that width, and whether to scroll the active tab into
    /// view: only in the frame it becomes active, so a user who scrolls
    /// away from it is not pulled back.
    fn prepare(&mut self, ui: &Ui, model: &TabBarModel<'_>) -> (f32, bool) {
        let measure = measure_font(ui.style());
        let font_key = font_hash(&measure, ui.ctx().pixels_per_point());
        self.refresh(model.tabs, model.decos, font_key, |t| {
            text_width(ui, t, &measure)
        });
        let reserved = if model.style == TabStyle::Scroll {
            button_width(ui)
        } else {
            PINNED_W
        };
        let available = (ui.available_width() - reserved).max(1.0);
        tab_rows_into(
            &self.widths,
            available,
            model.style,
            &mut self.order,
            &mut self.rows,
        );
        let active_id = model.tabs.get(model.active).map(|t| t.id);
        let reveal = self.shown_active != active_id;
        self.shown_active = active_id;
        (available, reveal)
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
/// both between frames so their capacity is reused. They are where the tabs
/// rest: while a slot is open the tabs are drawn elsewhere, but a drop is
/// placed by these.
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
    let (available, reveal) = cache.prepare(ui, model);
    let none = TabDeco::default();
    let wrap = style != TabStyle::Scroll;
    let TabBarCache {
        titles,
        widths,
        rows,
        order,
        placed,
        display,
        outline,
        dashes,
        scroll_to,
        ..
    } = cache;
    tab_rects.clear();
    placed.clear();
    let face = |i: usize| TabFace {
        title: &titles[i],
        active: i == active,
        deco: decos.get(i).unwrap_or(&none),
        marker: marker(tabs[i].status),
    };
    // The painter of the rows (clipped to their scrolling part).
    let mut rows_painter = None;
    // Places the tabs of one row; returns the command given to one.
    let mut place_tabs = |ui: &mut Ui, row: &std::ops::Range<usize>| {
        let mut picked = None;
        for &i in &order[row.clone()] {
            let tab = TabInput {
                face: face(i),
                index: i,
                id: tabs[i].id,
                full_title: &tabs[i].title,
                width: widths[i] - GAP,
                reveal: reveal && i == active,
                tabs,
                message: tab_message(&tabs[i], terminals),
                focused: tabs[i].focused,
                panel: panel(tabs[i].focused),
                window_mode,
            };
            let (p, c) = place_tab(ui, &tab, colors, workspaces);
            tab_rects.push(p.visible);
            placed.push(p);
            rows_painter.get_or_insert_with(|| ui.painter().clone());
            if c.is_some() {
                picked = c;
            }
            ui.add_space(GAP);
        }
        picked
    };
    let drawn = if wrap {
        let pinned =
            |ui: &mut Ui| pinned_new_buttons(ui, profiles, shortcuts, focused, window_mode, colors);
        wrap_rows(ui, rows, max_height, available, &mut place_tabs, &pinned)
    } else {
        let new = |ui: &mut Ui| new_button(ui, profiles, shortcuts, focused, window_mode, colors);
        scroll_row(ui, rows, available, scroll_to.take(), &mut place_tabs, &new)
    };
    // The bar: its full width, the height its rows took.
    let area = Rect::from_x_y_ranges(ui.max_rect().x_range(), ui.min_rect().y_range());
    let over = drag_over(ui.ctx(), tab_rects, area);
    let (dropped, slot) = drop_or_slot(ui.ctx(), tabs, over);
    if let Some(painter) = rows_painter {
        let bar = PaintBar {
            painter,
            face: &face,
            placed,
            rows,
            widths,
            available,
            wrap,
            slot: slot.zip(over),
            space: empty_space(tab_rects.last().copied(), &drawn, area, wrap),
            drawn: &drawn,
            font: &font,
            colors,
        };
        *scroll_to = paint_bar(ui, &bar, display, outline, dashes);
    }
    TabBarResponse {
        picked: dropped.or(drawn.picked),
    }
}

/// In the frame a tab dragged over the bar (`over` it) is released, takes
/// the drag payload and says where the tab goes: the gap the slot showed,
/// the rule a tab dropped from another window follows (see
/// [`drop_command`]). While it is held there, the slot it opens. A release
/// elsewhere leaves the payload to the app (see [`crate::tab_drag`]).
fn drop_or_slot(
    ctx: &egui::Context,
    tabs: &[TabView],
    over: Option<Over>,
) -> (Option<Command>, Option<Slot>) {
    let Some(o) = over else {
        return (None, None);
    };
    let (released, down) = ctx.input(|i| (i.pointer.any_released(), i.pointer.primary_down()));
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

/// What the bar's paint pass draws: the tabs as placed this frame, and the
/// drag over the bar.
struct PaintBar<'a> {
    /// The rows' painter (clipped to their scrolling part).
    painter: Painter,
    /// What tab `i`'s face shows.
    face: &'a dyn Fn(usize) -> TabFace<'a>,
    /// Where each tab was placed, in index order.
    placed: &'a [Placed],
    /// The rows of tab indices.
    rows: &'a [std::ops::Range<usize>],
    /// The tabs' widths, each with its gap.
    widths: &'a [f32],
    /// The rows' width.
    available: f32,
    /// Wrap style.
    wrap: bool,
    /// The open slot, and the drag that opened it.
    slot: Option<(Slot, Over)>,
    /// The bar's empty space (see [`empty_space`]).
    space: Rect,
    /// What the rows reported.
    drawn: &'a Drawn,
    font: &'a FontId,
    colors: &'a ChromeColors,
}

/// The bar's paint pass: every tab where it is drawn; with a slot open, the
/// tabs in the rows reflowed around it (into `display`), the slot (its
/// outline built in `outline` and `dashes`), the empty space's outline when
/// the pointer is on it, and the dragged tab floating at the pointer.
/// Returns Scroll style's scroll offset that brings the slot into view, if
/// it is out of view.
fn paint_bar(
    ui: &Ui,
    bar: &PaintBar<'_>,
    display: &mut Vec<Place>,
    outline: &mut Vec<Pos2>,
    dashes: &mut Vec<Shape>,
) -> Option<f32> {
    let PaintBar {
        painter,
        face,
        placed,
        rows,
        colors,
        font,
        ..
    } = bar;
    if let Some((s, _)) = bar.slot {
        flow(
            bar.widths,
            Some(s),
            bar.available,
            bar.wrap,
            rows.len(),
            display,
        );
    }
    // Where tab `i` is drawn: where it was placed, or with a slot open, its
    // place in the reflowed rows (each row starts where it did).
    let row_start = |r: usize| {
        rows.get(r)
            .and_then(|range| placed.get(range.start))
            .map(|p| p.rect.min)
    };
    let drawn_at = |i: usize| match (bar.slot, display.get(i)) {
        (Some(_), Some(p)) => row_start(p.row).map_or(placed[i].rect, |o| {
            Rect::from_min_size(o + vec2(p.x, 0.0), placed[i].rect.size())
        }),
        _ => placed[i].rect,
    };
    let (hover, press) = ui.input(|i| (i.pointer.hover_pos(), i.pointer.press_origin()));
    for (i, p) in placed.iter().enumerate() {
        if bar.slot.is_none_or(|(s, _)| s.dragged != i) {
            let at = drawn_at(i);
            paint_tab(painter, at, &face(i), p.hovered, hover, font, colors);
        }
    }
    let (s, over) = bar.slot?;
    let at = drawn_at(s.dragged);
    paint_slot(painter, at, slot_color(colors), outline, dashes);
    if bar.space.contains(over.pos) {
        // Right of the slot, which ends the reflowed rows (Wrap), or of
        // "+ New ▾" (Scroll), to the end of the space.
        let left = if bar.wrap {
            at.right() + GAP
        } else {
            bar.space.left()
        };
        let empty = Rect::from_x_y_ranges(left..=bar.space.right(), at.y_range());
        if empty.is_positive() {
            let p = if bar.wrap { painter } else { ui.painter() };
            p.rect_stroke(
                empty,
                CornerRadius::same(RADIUS),
                (1.0, ui.visuals().selection.stroke.color),
                egui::StrokeKind::Inside,
            );
        }
    }
    let home = placed[s.dragged].rect;
    let grab = press.unwrap_or_else(|| home.center());
    let floating = home.translate(over.pos - grab);
    paint_floating(ui.ctx(), floating, &face(s.dragged), font, colors);
    if bar.wrap {
        None
    } else {
        offset_to_show(at, bar.drawn.rows, bar.drawn.scroll_x)
    }
}

/// What a style's rows report for a frame.
struct Drawn {
    /// The command given, if any.
    picked: Option<Command>,
    /// Where the rows' scrolling part is on the screen.
    rows: Rect,
    /// Scroll style's scroll offset.
    scroll_x: f32,
    /// The right end of what was drawn: of "+ New ▾" in Scroll style.
    new_right: f32,
}

/// Places the tabs of one row (`tabs`) and returns the command given to one.
type RowFn<'a> = dyn FnMut(&mut Ui, &std::ops::Range<usize>) -> Option<Command> + 'a;

/// Scroll style's one row: the tabs scroll, at most `width` wide (to
/// `scroll_to` this frame, if set), and "+ New" (`new`) stays outside them,
/// right after the tabs.
fn scroll_row(
    ui: &mut Ui,
    rows: &[std::ops::Range<usize>],
    width: f32,
    scroll_to: Option<f32>,
    tabs: &mut RowFn<'_>,
    new: &dyn Fn(&mut Ui) -> Option<Command>,
) -> Drawn {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        let mut drawn = Drawn {
            picked: None,
            rows: Rect::NOTHING,
            scroll_x: 0.0,
            new_right: 0.0,
        };
        if let Some(row) = rows.first() {
            let mut area = egui::ScrollArea::horizontal()
                .max_width(width)
                .auto_shrink([true, true]);
            if let Some(x) = scroll_to {
                area = area.horizontal_scroll_offset(x);
            }
            let out = area.show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    tabs(ui, row)
                })
                .inner
            });
            drawn.picked = out.inner;
            drawn.rows = out.inner_rect;
            drawn.scroll_x = out.state.clamped_offset().x;
        }
        drawn.picked = new(ui).or(drawn.picked);
        drawn.new_right = ui.min_rect().right();
        drawn
    })
    .inner
}

/// Wrap style's rows, `width` wide: they take at most `max_height` and
/// scroll beyond; the "+" and "▾" buttons (`pinned`) stay outside them, at
/// the bar's right end, level with the first row.
fn wrap_rows(
    ui: &mut Ui,
    rows: &[std::ops::Range<usize>],
    max_height: f32,
    width: f32,
    tabs: &mut RowFn<'_>,
    pinned: &dyn Fn(&mut Ui) -> Option<Command>,
) -> Drawn {
    // The panel around the bar offers only the height it had: the least
    // height when scrolling is the most too, or the rows would stop short.
    let max_height = max_height.max(0.0);
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        let out = egui::ScrollArea::vertical()
            .max_width(width)
            .max_height(max_height)
            .min_scrolled_height(max_height)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                // A row under the last: the scroll area takes the
                // horizontal layout around it.
                ui.vertical(|ui| {
                    let mut picked = None;
                    for row in rows {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 0.0;
                            if let Some(c) = tabs(ui, row) {
                                picked = Some(c);
                            }
                        });
                    }
                    picked
                })
                .inner
            });
        let picked = pinned(ui).or(out.inner);
        Drawn {
            picked,
            rows: out.inner_rect,
            scroll_x: 0.0,
            new_right: ui.min_rect().right(),
        }
    })
    .inner
}

/// The bar's empty space, where a drop goes last: right of the last tab
/// (at `last`, the part in view) to the end of the rows in Wrap style
/// (`wrap`), right of "+ New ▾" to the end of the bar (`area`) in Scroll
/// style; the last tab's height. [`Rect::NOTHING`] when there is none.
fn empty_space(last: Option<Rect>, drawn: &Drawn, area: Rect, wrap: bool) -> Rect {
    let Some(last) = last.filter(Rect::is_positive) else {
        return Rect::NOTHING;
    };
    let (left, right) = if wrap {
        (last.right() + GAP, drawn.rows.right())
    } else {
        (drawn.new_right, area.right())
    };
    let space = Rect::from_x_y_ranges(left..=right, last.y_range());
    if space.is_positive() {
        space
    } else {
        Rect::NOTHING
    }
}

/// A tab drag over the tab bar this frame.
#[derive(Clone, Copy)]
struct Over {
    /// The dragged tab.
    tab: TabId,
    /// The pointer.
    pos: Pos2,
    /// The gap a drop there hits: by [`insert_index`] among this frame's
    /// tab rects, `None` (the end) on no row of tabs.
    gap: Option<usize>,
}

/// The tab being dragged over the tab bar (`area`) this frame, if any.
fn drag_over(ctx: &egui::Context, tab_rects: &[Rect], area: Rect) -> Option<Over> {
    let pos = ctx.pointer_latest_pos().filter(|p| area.contains(*p))?;
    let drag = egui::DragAndDrop::payload::<TabDrag>(ctx)?;
    Some(Over {
        tab: drag.tab,
        pos,
        gap: insert_index(tab_rects, pos),
    })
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

/// What a tab's face shows.
struct TabFace<'a> {
    /// The title, cut short (see [`short_title_into`]).
    title: &'a str,
    active: bool,
    deco: &'a TabDeco,
    marker: Option<Marker>,
}

struct TabInput<'a> {
    face: TabFace<'a>,
    index: usize,
    id: TabId,
    full_title: &'a str,
    width: f32,
    /// Scroll the tab into view: it became active this frame.
    reveal: bool,
    /// This frame's tab list (the tab is `tabs[index]`).
    tabs: &'a [TabView],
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
    let marker = tab.face.marker;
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
    if tab.face.title != tab.full_title || marker.is_some() {
        resp.clone().on_hover_ui(|ui| {
            if tab.face.title != tab.full_title {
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
    painter: &Painter,
    rect: Rect,
    tab: &TabFace<'_>,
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

/// Where a tab was placed this frame.
#[derive(Clone, Copy, Debug)]
struct Placed {
    /// Its rect, where it rests.
    rect: Rect,
    /// The part of it in view (see [`visible_part`]).
    visible: Rect,
    /// Whether the pointer is over it.
    hovered: bool,
}

/// Places one tab: takes its space, clicks, drag, menu and accessibility
/// label. Returns where it went and the command given to it, if any. It is
/// painted after every tab is placed (see [`paint_tab`]).
fn place_tab(
    ui: &mut Ui,
    tab: &TabInput<'_>,
    colors: &ChromeColors,
    workspaces: &[SwitcherEntry],
) -> (Placed, Option<Command>) {
    let (_, rect) = ui.allocate_space(vec2(tab.width, TAB_H));
    // A drop sees only the part of the tab in view: none of a tab scrolled
    // out of sight (behind "+ New", or a row scrolled away).
    let visible = visible_part(rect, ui.clip_rect());
    if tab.reveal {
        ui.scroll_to_rect(rect, None);
    }
    let resp = ui.interact(rect, tab_widget_id(tab.id), Sense::CLICK | Sense::DRAG);
    let slot = marker_slot(rect);
    let mut picked = None;
    if resp.clicked() {
        picked = Some(click_command(tab.index, slot, resp.interact_pointer_pos()));
    }
    if resp.middle_clicked() {
        picked = Some(Command::CloseTab(tab.index));
    }
    resp.dnd_set_drag_payload(TabDrag { tab: tab.id });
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
    let placed = Placed {
        rect,
        visible,
        hovered: resp.hovered(),
    };
    (placed, picked)
}

/// Paints a tab at `rect`: its face, then the hover close button when
/// `hovered` (highlighted with the pointer, at `hover_pos`, on it) or its
/// status marker.
fn paint_tab(
    painter: &Painter,
    rect: Rect,
    face: &TabFace<'_>,
    hovered: bool,
    hover_pos: Option<Pos2>,
    font: &FontId,
    colors: &ChromeColors,
) {
    paint_tab_face(painter, rect, face, hovered, font, colors);
    let slot = marker_slot(rect);
    if hovered {
        let color = if on_slot(slot, hover_pos) {
            colors.strong
        } else {
            colors.text
        };
        painter.text(
            slot.center(),
            Align2::CENTER_CENTER,
            "×",
            title_font(face.active, font),
            color,
        );
    } else if let Some(m) = &face.marker {
        draw_marker(painter, slot, m);
    }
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
fn slot_color(colors: &ChromeColors) -> Color32 {
    colors.dim.lerp_to_gamma(colors.bg, SLOT_FADE)
}

/// Paints the open slot at `rect`: a dashed rounded outline, 1 pt wide,
/// inside it, in `color`. `path` and `dashes` are buffers reused across
/// frames.
fn paint_slot(
    painter: &Painter,
    rect: Rect,
    color: Color32,
    path: &mut Vec<Pos2>,
    dashes: &mut Vec<Shape>,
) {
    rounded_outline(rect.shrink(0.5), f32::from(RADIUS), path);
    Shape::dashed_line_many(path, Stroke::new(1.0, color), DASH, DASH_GAP, dashes);
    painter.extend(dashes.drain(..));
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
mod tests;
