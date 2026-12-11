//! The tab bar: row layout (pure, tested) and the egui widget.
//!
//! Click selects a tab, middle-click closes it, a tab dropped on the bar
//! goes before or after the tab under the pointer on the nearest row by the
//! half hit, or last when dropped beside every row (see
//! [`crate::tab_drag::insert_index`]), right-click opens the tab menu,
//! "+ New" opens a new tab with the default profile, and "▾" beside it
//! lists the profiles (see [`crate::new_button`]; Wrap style draws a "+"
//! and a "▾" after the last tab instead, on the bottom row, the only row
//! that leaves room for them).
//! While a tab is dragged over the bar, it follows the pointer and the bar
//! opens an empty slot at the gap a drop would put it in (see
//! [`crate::tab_drag::flow`] and the `drag` module); over the bar's empty
//! space the slot opens last and the space is outlined.
//! A tab dragged out of the window carries a [`TabDrag`] payload; the app
//! decides what its release means (see [`crate::tab_drag`]).

use std::collections::HashMap;
use std::hash::BuildHasher;

use egui::{
    Align2, Color32, CornerRadius, FontId, Painter, Pos2, Rect, Sense, TextStyle, Ui, pos2, vec2,
};
use jetty_config::{TabStyle, WindowMode};
use jetty_protocol::{LayoutNode, TabId, TabView, TerminalId, TerminalView};

use crate::chrome::{self, ChromeColors};
use crate::context::TabDeco;
use crate::menus::{Command, PanelItem, tab_menu};
use crate::new_button::{NewShortcuts, PINNED_W, button_width, new_button, pinned_new_buttons};
use crate::profiles::ProfileLabel;
use crate::status::{Marker, marker};
use crate::tab_drag::Bounds;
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
    /// Where each tab was placed this frame, by index.
    placed: Vec<Placed>,
    /// What a tab drag keeps between frames.
    drag: drag::DragState,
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
    /// titles and widths, and the rows in the room the new-tab buttons
    /// leave (Scroll style's beside the row, Wrap style's at the end of the
    /// bottom row). Returns that room, and whether to scroll the active tab
    /// into view: only in the frame it becomes active, so a user who
    /// scrolls away from it is not pulled back.
    fn prepare(&mut self, ui: &Ui, model: &TabBarModel<'_>) -> (Bounds, bool) {
        let measure = measure_font(ui.style());
        let font_key = font_hash(&measure, ui.ctx().pixels_per_point());
        self.refresh(model.tabs, model.decos, font_key, |t| {
            text_width(ui, t, &measure)
        });
        let full = ui.available_width().max(1.0);
        let wrap = model.style != TabStyle::Scroll;
        let (width, last_width) = if wrap {
            (full, (full - PINNED_W).max(1.0))
        } else {
            let w = (full - button_width(ui)).max(1.0);
            (w, w)
        };
        tab_rows_into(
            &self.widths,
            width,
            last_width,
            model.style,
            &mut self.order,
            &mut self.rows,
        );
        let active_id = model.tabs.get(model.active).map(|t| t.id);
        let reveal = self.shown_active != active_id;
        self.shown_active = active_id;
        let bounds = Bounds {
            width,
            last_width,
            wrap,
            max_rows: self.rows.len().max(1),
        };
        (bounds, reveal)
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
/// sight or under the new-tab buttons; the buttons are not in it), so a drop
/// placed by [`crate::tab_drag::insert_index`] lands beside a tab the user can see; the
/// caller keeps both between frames so their capacity is reused. They are
/// where the tabs rest: while a slot is open the tabs are drawn elsewhere,
/// but a drop is placed by these.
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
        workspaces,
        terminals,
        panel,
        colors,
        window_mode,
        ..
    } = model;
    forget_lost_drag(ui.ctx());
    let font = TextStyle::Button.resolve(ui.style());
    let (bounds, reveal) = cache.prepare(ui, model);
    let none = TabDeco::default();
    let dragging = drag::dragged_tab(ui.ctx(), tabs);
    let hover = ui.input(|i| i.pointer.hover_pos());
    let TabBarCache {
        titles,
        widths,
        rows,
        order,
        placed,
        drag,
        ..
    } = cache;
    drag.begin();
    let scroll_to = drag.scroll_to.take();
    tab_rects.clear();
    tab_rects.resize(tabs.len(), Rect::NOTHING);
    placed.clear();
    placed.resize(tabs.len(), Placed::default());
    let face = |i: usize| TabFace {
        title: &titles[i],
        active: i == active,
        deco: decos.get(i).unwrap_or(&none),
        marker: marker(tabs[i].status),
    };
    let last = order.last().copied();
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
            let (p, c) = place_tab(ui, &tab, hover, &font, colors, workspaces);
            (tab_rects[i], placed[i]) = (p.visible, p);
            rows_painter.get_or_insert_with(|| ui.painter().clone());
            if Some(i) == last
                && let Some(d) = dragging
            {
                drag.reserve(ui.painter(), vec2(widths[d] - GAP, TAB_H));
            }
            picked = c.or(picked);
            ui.add_space(GAP);
        }
        picked
    };
    let drawn = draw_rows(ui, model, &bounds, rows, scroll_to, &mut place_tabs);
    if bounds.wrap {
        uncover(tab_rects, drawn.new.expand2(vec2(GAP, 0.0)));
    }
    // The bar: its full width, the height its rows took.
    let area = Rect::from_x_y_ranges(ui.max_rect().x_range(), ui.min_rect().y_range());
    let over = drag::drag_over(ui.ctx(), tab_rects, area);
    let (dropped, slot) = drag::drop_or_slot(ui.ctx(), tabs, over);
    if let Some(painter) = rows_painter {
        let bar = drag::Bar {
            painter,
            tabs,
            placed,
            rows,
            order,
            widths,
            bounds,
            dragging,
            space: empty_space(tab_rects.last().copied(), &drawn, area, bounds.wrap),
            view: drawn.rows,
            scroll_x: drawn.scroll_x,
            face: &face,
            font: &font,
            colors,
        };
        drag.finish(ui, &bar, slot.zip(over), dropped);
    }
    TabBarResponse {
        picked: dropped.or(drawn.picked),
    }
}

/// Draws `model`'s rows, by its style, with the new-tab button or buttons;
/// `place` places the tabs of a row.
fn draw_rows(
    ui: &mut Ui,
    model: &TabBarModel<'_>,
    bounds: &Bounds,
    rows: &[std::ops::Range<usize>],
    scroll_to: Option<f32>,
    place: &mut RowFn<'_>,
) -> Drawn {
    let m = model;
    if bounds.wrap {
        let pinned = |ui: &mut Ui| {
            pinned_new_buttons(
                ui,
                m.profiles,
                m.shortcuts,
                m.focused,
                m.window_mode,
                m.colors,
            )
        };
        let rows = WrapRows {
            rows,
            max_height: m.max_height,
            // Wrap style's buttons wait at the bar's right end while a tab
            // is dragged.
            follow: drag::dragged_tab(ui.ctx(), m.tabs).is_none(),
            fill: m.colors.bg,
        };
        wrap_rows(ui, &rows, place, &pinned)
    } else {
        let new = |ui: &mut Ui| {
            new_button(
                ui,
                m.profiles,
                m.shortcuts,
                m.focused,
                m.window_mode,
                m.colors,
            )
        };
        scroll_row(ui, rows, bounds.width, scroll_to, place, &new)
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
    /// Where the new-tab button or buttons are.
    new: Rect,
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
            new: Rect::NOTHING,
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
        let left = ui.cursor().left();
        drawn.picked = new(ui).or(drawn.picked);
        drawn.new = Rect::from_x_y_ranges(left..=ui.min_rect().right(), ui.min_rect().y_range());
        drawn
    })
    .inner
}

/// What Wrap style's rows are drawn with, besides the tabs.
struct WrapRows<'a> {
    /// The rows: ranges of the tab order.
    rows: &'a [std::ops::Range<usize>],
    /// The most height the rows take; they scroll beyond.
    max_height: f32,
    /// The new-tab buttons follow the last tab (else they sit at the bar's
    /// right end: while a tab is dragged, the reflowed rows keep room for
    /// them there, see [`crate::tab_drag::flow`]).
    follow: bool,
    /// The bar's colour, painted under the buttons.
    fill: Color32,
}

/// Wrap style's rows (`w`): they take at most `w.max_height` and scroll
/// beyond. The "+" and "▾" buttons (`pinned`) stay outside the scrolling
/// part. With the bottom row in view they follow its last tab (with
/// `w.follow`) or sit at the bar's right end on its line; with the rows
/// scrolled away from it, at the bar's right end on the bottom line in
/// view, where the bar's `w.fill` under them hides any tab that runs there.
fn wrap_rows(
    ui: &mut Ui,
    w: &WrapRows<'_>,
    tabs: &mut RowFn<'_>,
    pinned: &dyn Fn(&mut Ui) -> Option<Command>,
) -> Drawn {
    // The panel around the bar offers only the height it had: the least
    // height when scrolling is the most too, or the rows would stop short.
    let max_height = w.max_height.max(0.0);
    let out = egui::ScrollArea::vertical()
        .max_height(max_height)
        .min_scrolled_height(max_height)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            let mut picked = None;
            let mut bottom = None;
            for row in w.rows {
                let r = ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    tabs(ui, row)
                });
                picked = r.inner.or(picked);
                bottom = Some(r.response.rect);
            }
            (picked, bottom)
        });
    let (picked, bottom) = out.inner;
    let view = out.inner_rect;
    let top = bottom
        .map_or(view.top(), |b| b.top().min(view.bottom() - TAB_H))
        .max(view.top());
    let right_end = ui.max_rect().right() - PINNED_W;
    // The bottom row is in view when the buttons sit on its line; it ends
    // with its last tab's gap.
    let left = match bottom {
        Some(b) if w.follow && b.top() <= view.bottom() - TAB_H && b.top() >= view.top() => {
            b.right().min(right_end)
        }
        _ => right_end,
    };
    let at = Rect::from_min_size(pos2(left, top), vec2(PINNED_W, TAB_H));
    let picked = ui
        .scope_builder(egui::UiBuilder::new().max_rect(at), |ui| {
            ui.painter()
                .rect_filled(at.expand2(vec2(GAP, 0.0)), 0.0, w.fill);
            pinned(ui)
        })
        .inner
        .or(picked);
    Drawn {
        picked,
        rows: view,
        scroll_x: 0.0,
        new: at,
    }
}

/// Takes the part of each tab rect under `cover` (the new-tab buttons) out
/// of it: a drop does not land beside a tab it cannot see.
fn uncover(tab_rects: &mut [Rect], cover: Rect) {
    for r in tab_rects.iter_mut().filter(|r| r.intersects(cover)) {
        *r = if r.left() < cover.left() {
            Rect::from_min_max(r.min, pos2(cover.left(), r.bottom()))
        } else {
            Rect::NOTHING
        };
    }
}

/// The bar's empty space, where a drop goes last: right of the last tab
/// (at `last`, the part in view) to the new-tab buttons in Wrap style
/// (`wrap`), right of "+ New ▾" to the end of the bar (`area`) in Scroll
/// style; the last tab's height. [`Rect::NOTHING`] when there is none.
fn empty_space(last: Option<Rect>, drawn: &Drawn, area: Rect, wrap: bool) -> Rect {
    let Some(last) = last.filter(Rect::is_positive) else {
        return Rect::NOTHING;
    };
    let (left, right) = if wrap {
        (last.right() + GAP, drawn.new.left() - GAP)
    } else {
        (drawn.new.right(), area.right())
    };
    let space = Rect::from_x_y_ranges(left..=right, last.y_range());
    if space.is_positive() {
        space
    } else {
        Rect::NOTHING
    }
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
/// button) whether they show or not, so none appearing, and no change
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
/// [`crate::tab_drag::insert_index`] counts) does: it moves the tab from its index in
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
    /// Its shapes in the rows' paint list: the first, and one past the last.
    shapes: (usize, usize),
}

impl Default for Placed {
    fn default() -> Self {
        Self {
            rect: Rect::NOTHING,
            visible: Rect::NOTHING,
            shapes: (0, 0),
        }
    }
}

/// The index the next shape painted on `ui`'s layer gets.
fn next_shape(ui: &Ui) -> usize {
    let layer = ui.layer_id();
    ui.ctx().graphics_mut(|g| g.entry(layer).next_idx().0)
}

/// Places one tab and paints it where it rests (see [`drag`] for moving
/// it): takes its space, clicks, drag, menu and accessibility label.
/// `hover` is the pointer, for the hover close button. Returns where it
/// went and the command given to it, if any.
fn place_tab(
    ui: &mut Ui,
    tab: &TabInput<'_>,
    hover: Option<Pos2>,
    font: &FontId,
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
    let start = next_shape(ui);
    paint_tab(
        ui.painter(),
        rect,
        &tab.face,
        resp.hovered(),
        hover,
        font,
        colors,
    );
    let shapes = (start, next_shape(ui));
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
        shapes,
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

/// Splits tabs of the given widths into rows for a bar `available` wide
/// whose bottom row is `last` wide: `order` gets the tab indices, `rows`
/// the ranges of `order` that make each row. Both are cleared first and
/// keep their capacity.
///
/// `Wrap` fills rows greedily, left to right; a tab wider than the bar gets
/// a row of its own. If the bottom row is then wider than `last` (Wrap
/// style's new-tab buttons sit at its end), its last tab moves to a row of
/// its own. `Scroll` keeps every tab on one row (the bar scrolls). No tabs
/// gives no rows. [`crate::tab_drag::flow`] lays out the same rows.
pub fn tab_rows_into(
    widths: &[f32],
    available: f32,
    last: f32,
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
    let end = widths.len();
    if end - start > 1 && used > last {
        rows.push(start..end - 1);
        start = end - 1;
    }
    rows.push(start..end);
}

mod drag;
#[cfg(test)]
mod tests;
