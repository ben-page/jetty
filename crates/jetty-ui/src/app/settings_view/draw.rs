//! Drawing the settings dialog: a sidebar of categories under the search
//! box, and a right pane listing the selected category's settings (or the
//! search's matches from every category), each a row with its label, hint
//! and control.
//!
//! Showing a frame never edits the draft: a control's value reaches the
//! draft only when the user changed it.

use egui::{
    Align, Button, Color32, ComboBox, Context, DragValue, Frame, Key, Label, Layout, Margin, Popup,
    Response, RichText, Role, ScrollArea, Sense, TextEdit, Ui, WidgetInfo, pos2, vec2,
};
use jetty_config::{Applies, Category, Entry, Kind, Profile, SettingValue, entries, parse_chord};
use jetty_render::FontFamilies;

use super::{SettingsDialog, prompt};
use crate::app::dialog_frame;
use crate::chrome::{ChromeColors, menu_styles};
use crate::menus::chord_text;
use crate::settings_dialog::draft::Draft;

/// What the user did in the settings dialog this frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) enum SettingsOutcome {
    /// Nothing that needs the window: still open.
    Open,
    /// An edit to the draft: the window previews it.
    Changed,
    /// Save.
    Save,
    /// Cancel, or Escape.
    Cancel,
    /// Discard on the "Discard changes?" prompt.
    Discard,
    /// Open config.toml.
    OpenConfig,
}

/// The dialog's size cap, in points (never more than 90% of the window).
const CAP: egui::Vec2 = egui::vec2(760.0, 520.0);
/// Width of a free-text setting's field, in points.
const TEXT_FIELD_WIDTH: f32 = 180.0;
/// The sidebar's width, in points.
pub(super) const SIDEBAR_W: f32 = 190.0;
/// The space between the sidebar's pills and the right pane, in points.
pub(super) const SIDEBAR_GAP: f32 = 16.0;
/// A category pill's height, in points.
const PILL_H: f32 = 28.0;
/// The corner radius of pills and segmented controls, in points.
const RADIUS: u8 = 6;
/// The space above and below each row, in points.
const ROW_PAD: f32 = 9.0;
/// The widest a row's control column gets, in points.
const CONTROL_W: f32 = 230.0;
/// The space between a row's label column and its control, in points.
const ROW_GAP: f32 = 16.0;
/// The width kept before each label for the changed dot, in points.
const DOT_W: f32 = 8.0;
/// The changed dot's radius, in points.
const DOT_R: f32 = 3.0;
/// A drop-down's width, in points.
const DROP_W: f32 = 190.0;
/// Hint, heading and note text size, in points.
const SMALL_PT: f32 = 12.0;
/// The scope pill's text size, in points.
const PILL_PT: f32 = 11.0;
/// A page title's size, in points.
pub(super) const TITLE_PT: f32 = 17.0;
/// The scope pill's amber on a dark chrome (the status colours' amber); the
/// chrome palette has none.
const AMBER_ON_DARK: Color32 = Color32::from_rgb(0xe5, 0xa5, 0x0a);
/// The scope pill's amber on a light chrome: darker, so small text reads.
const AMBER_ON_LIGHT: Color32 = Color32::from_rgb(0x9a, 0x67, 0x00);
/// The empty font name's entry in a font drop-down.
const SYSTEM_DEFAULT: &str = "System default";
/// The empty profile name's entry in a profile drop-down.
const FIRST_PROFILE: &str = "First profile";

/// Shows the settings dialog for one frame and says what the user did.
/// Escape is Cancel, unless it closes an open drop-down; on the "Discard
/// changes?" prompt it is Keep editing. `save_pending` disables Save (any
/// Save of the window's, this dialog's or an earlier one's); the pages are
/// read-only while this dialog's own Save is pending. `reload_errors` are the
/// config file's errors at the last load, listed above the pages.
pub(in crate::app) fn show_settings(
    ctx: &Context,
    d: &mut SettingsDialog,
    save_pending: bool,
    profiles: &[Profile],
    chrome: &ChromeColors,
    reload_errors: &[String],
) -> SettingsOutcome {
    // Escape that closes a drop-down is the drop-down's.
    let popup_open = Popup::is_any_open(ctx);
    let asking = d.confirm_discard;
    let mut changed = false;
    let mut open_config = false;
    let body = |ui: &mut Ui| {
        if asking {
            prompt::discard_question(ui, chrome);
        } else {
            changed = body(ui, d, profiles, chrome, reload_errors);
        }
    };
    let left = |ui: &mut Ui| {
        if !asking {
            open_config = ui.button("Open config.toml").clicked();
        }
    };
    let (first, second) = dialog_frame::sized(ctx, CAP, body, left, |ui| {
        if asking {
            let keep = ui.button("Keep editing").clicked();
            (keep, ui.button("Discard").clicked())
        } else {
            let cancel = ui.button("Cancel").clicked();
            let save = ui.add_enabled(!save_pending, Button::new("Save")).clicked();
            (cancel, save)
        }
    });
    let escape = !popup_open && ctx.input(|i| i.key_pressed(Key::Escape));
    if asking {
        if second {
            return SettingsOutcome::Discard;
        }
        if first || escape {
            d.confirm_discard = false;
        }
        return SettingsOutcome::Open;
    }
    if second {
        SettingsOutcome::Save
    } else if first || escape {
        SettingsOutcome::Cancel
    } else if open_config {
        SettingsOutcome::OpenConfig
    } else if changed {
        SettingsOutcome::Changed
    } else {
        SettingsOutcome::Open
    }
}

/// The sidebar and the right pane, side by side. Returns whether an edit
/// happened.
fn body(
    ui: &mut Ui,
    d: &mut SettingsDialog,
    profiles: &[Profile],
    chrome: &ChromeColors,
    reload_errors: &[String],
) -> bool {
    let height = ui.available_height();
    let mut changed = false;
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        let side = vec2(SIDEBAR_W, height);
        ui.allocate_ui_with_layout(side, Layout::top_down(Align::Min), |ui| {
            ui.set_min_size(vec2(SIDEBAR_W - SIDEBAR_GAP, height));
            ui.set_max_width(SIDEBAR_W - SIDEBAR_GAP);
            sidebar(ui, d, chrome);
        });
        ui.add_space(SIDEBAR_GAP);
        let rest = vec2(ui.available_width(), height);
        ui.allocate_ui_with_layout(rest, Layout::top_down(Align::Min), |ui| {
            ui.set_min_size(rest);
            prompt::notices(ui, reload_errors, d.error.as_deref(), chrome);
            // The pages are read-only while a Save is pending.
            ui.add_enabled_ui(!d.saving, |ui| {
                changed = pane(ui, d, profiles, chrome);
            });
        });
    });
    changed
}

/// The search box, then a pill per category. While the search has text,
/// a category with no match is dimmed and none is filled; picking one
/// clears the search.
fn sidebar(ui: &mut Ui, d: &mut SettingsDialog, chrome: &ChromeColors) {
    ui.add(
        TextEdit::singleline(&mut d.query)
            .hint_text("Search settings")
            .desired_width(f32::INFINITY),
    );
    ui.add_space(12.0);
    ui.spacing_mut().item_spacing.y = 2.0;
    let searching = !d.query.trim().is_empty();
    for &c in Category::ALL {
        let look = if !searching {
            if c == d.category {
                PillLook::Selected
            } else {
                PillLook::Quiet
            }
        } else if d.results().iter().any(|(m, _)| *m == c) {
            PillLook::Match
        } else {
            PillLook::NoMatch
        };
        if pill(ui, c.label(), look, chrome).clicked() {
            d.category = c;
            d.query.clear();
        }
    }
}

/// How a category pill is drawn.
#[derive(Clone, Copy, PartialEq, Eq)]
enum PillLook {
    /// The page shown: filled.
    Selected,
    /// Another page: dim text.
    Quiet,
    /// Searching, and the category has a match.
    Match,
    /// Searching, and the category has none: dimmer still.
    NoMatch,
}

/// A category pill: the sidebar's width, its label left-aligned.
fn pill(ui: &mut Ui, label: &str, look: PillLook, chrome: &ChromeColors) -> Response {
    let size = vec2(ui.available_width(), PILL_H);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let selected = look == PillLook::Selected;
    resp.widget_info(|| WidgetInfo::selected(Role::Tab, true, selected, label));
    if ui.is_rect_visible(rect) {
        let lit = resp.hovered() || resp.has_focus();
        let fill = if selected {
            chrome.button
        } else if lit {
            chrome.popup_hover
        } else {
            Color32::TRANSPARENT
        };
        ui.painter().rect_filled(rect, RADIUS, fill);
        // `dim` reads on the dialog only, not on a hover fill.
        let color = match look {
            PillLook::Selected => chrome.strong,
            _ if lit => chrome.text,
            PillLook::Match => chrome.text,
            PillLook::Quiet => chrome.dim,
            PillLook::NoMatch => chrome.dim.gamma_multiply(0.55),
        };
        let font = egui::TextStyle::Body.resolve(ui.style());
        ui.painter().text(
            pos2(rect.left() + 10.0, rect.center().y),
            egui::Align2::LEFT_CENTER,
            label,
            font,
            color,
        );
    }
    resp
}

/// The right pane, scrolling: the selected category's page, or the search's
/// matches under their category headings. Returns whether an edit happened.
fn pane(ui: &mut Ui, d: &mut SettingsDialog, profiles: &[Profile], chrome: &ChromeColors) -> bool {
    let searching = !d.query.trim().is_empty();
    // Each page keeps its own scroll position.
    let salt = ("jetty-settings-pane", d.category, searching);
    let mut changed = false;
    ScrollArea::vertical()
        .id_salt(salt)
        .auto_shrink(false)
        .show(ui, |ui| {
            // Clear of the scroll bar.
            ui.set_max_width((ui.available_width() - 12.0).max(0.0));
            if searching {
                d.results();
                let SettingsDialog {
                    results,
                    draft,
                    fonts,
                    ..
                } = d;
                if results.is_empty() {
                    ui.label(RichText::new("No settings match.").color(chrome.dim));
                }
                for (i, (c, es)) in results.iter().enumerate() {
                    if i > 0 {
                        ui.add_space(ROW_PAD);
                    }
                    ui.label(RichText::new(c.label()).size(SMALL_PT).color(chrome.dim));
                    for e in es {
                        changed |= row(ui, e, draft, fonts, profiles, chrome);
                    }
                }
            } else {
                let c = d.category;
                // In line with the row labels, after the dot column.
                ui.horizontal(|ui| {
                    ui.add_space(DOT_W + 6.0);
                    ui.label(RichText::new(c.label()).size(TITLE_PT).color(chrome.strong));
                });
                ui.add_space(4.0);
                if c == Category::Profiles {
                    profiles_page(ui, profiles, chrome);
                }
                for e in entries().iter().filter(|e| e.category == c) {
                    changed |= row(ui, e, &mut d.draft, &d.fonts, profiles, chrome);
                }
                if let Some(note) = page_note(c) {
                    ui.add_space(ROW_PAD);
                    ui.label(RichText::new(note).size(SMALL_PT).color(chrome.dim));
                }
            }
        });
    changed
}

/// The note at the foot of a page, pointing to config.toml for what the
/// dialog does not edit.
fn page_note(c: Category) -> Option<&'static str> {
    match c {
        Category::Appearance => Some("Font fallbacks are in config.toml."),
        Category::Terminal => Some("The shell command is in config.toml."),
        Category::Keyboard => Some("Shortcuts are in config.toml under [keys]."),
        Category::Profiles => Some("Profiles are edited in config.toml."),
        _ => None,
    }
}

/// The scope pill's text for an entry that does not apply at once.
fn scope_text(a: Applies) -> Option<&'static str> {
    match a {
        Applies::NewTerminals => Some("new terminals"),
        Applies::NewWindows => Some("new windows"),
        Applies::Restart => Some("after restart"),
        _ => None,
    }
}

/// One setting: the changed dot, the label (with its scope pill) and the
/// hint under it on the left, the control on the right. Returns whether
/// the user edited it.
fn row(
    ui: &mut Ui,
    e: &'static Entry,
    draft: &mut Draft,
    fonts: &FontFamilies,
    profiles: &[Profile],
    chrome: &ChromeColors,
) -> bool {
    let width = ui.available_width();
    let control_w = CONTROL_W.min(width * 0.45);
    let label_w = (width - control_w - ROW_GAP).max(0.0);
    let line = ui.text_style_height(&egui::TextStyle::Body);
    ui.add_space(ROW_PAD);
    let changed = ui
        .horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            let (dot, _) = ui.allocate_exact_size(vec2(DOT_W, line), Sense::hover());
            if draft.is_changed(e) {
                ui.painter()
                    .circle_filled(dot.center(), DOT_R, chrome.strong);
            }
            let left = vec2((label_w - DOT_W - 6.0).max(0.0), 0.0);
            ui.allocate_ui_with_layout(left, Layout::top_down(Align::Min), |ui| {
                ui.set_width(left.x);
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.horizontal(|ui| {
                    ui.label(RichText::new(e.label).color(chrome.strong));
                    if let Some(scope) = scope_text(e.applies) {
                        scope_pill(ui, scope, chrome);
                    }
                });
                if let Some(hint) = e.hint {
                    ui.add(Label::new(RichText::new(hint).size(SMALL_PT).color(chrome.dim)).wrap());
                }
            });
            let size = vec2(ui.available_width(), ui.spacing().interact_size.y);
            ui.allocate_ui_with_layout(size, Layout::right_to_left(Align::Center), |ui| {
                control(ui, e, draft, fonts, profiles, chrome)
            })
            .inner
        })
        .inner;
    ui.add_space(ROW_PAD);
    changed
}

/// The small amber pill after a label: when a change applies.
fn scope_pill(ui: &mut Ui, text: &str, chrome: &ChromeColors) {
    let amber = if chrome.dark {
        AMBER_ON_DARK
    } else {
        AMBER_ON_LIGHT
    };
    Frame::new()
        .fill(amber.gamma_multiply(0.16))
        .corner_radius(8)
        .inner_margin(Margin::symmetric(6, 1))
        .show(ui, |ui| {
            ui.label(RichText::new(text).size(PILL_PT).color(amber));
        });
}

/// The control for `e`'s kind, showing the draft's value. A value the user
/// picked goes into the draft; returns whether that changed it.
fn control(
    ui: &mut Ui,
    e: &'static Entry,
    draft: &mut Draft,
    fonts: &FontFamilies,
    profiles: &[Profile],
    chrome: &ChromeColors,
) -> bool {
    let value = draft.value(e);
    let picked = match (e.kind, &value) {
        (Kind::Switch, SettingValue::Bool(on)) => {
            let mut on = *on;
            toggle(ui, &mut on, chrome)
                .changed()
                .then_some(SettingValue::Bool(on))
        }
        (Kind::Choice(choices), SettingValue::Str(now)) if choices.len() <= 3 => {
            segmented(ui, choices, now, chrome)
        }
        (Kind::Choice(choices), SettingValue::Str(now)) => {
            let shown = choices
                .iter()
                .find(|(v, _)| v == now)
                .map_or(now.as_str(), |(_, name)| name);
            drop_down(ui, e.key, shown, chrome, |ui| {
                let mut picked = None;
                for (v, name) in choices {
                    if ui.selectable_label(v == now, *name).clicked() {
                        picked = Some(SettingValue::Str((*v).to_owned()));
                    }
                }
                picked
            })
        }
        (
            Kind::Int {
                min,
                max,
                step,
                unit,
            },
            SettingValue::Int(n),
        ) => int_value(ui, *n, (min, max, step), unit),
        (
            Kind::Float {
                min,
                max,
                step,
                percent,
            },
            SettingValue::Float(v),
        ) => float_value(ui, *v, (min, max, step), percent),
        (Kind::Font { monospace }, SettingValue::Str(now)) => {
            let list = if monospace {
                &fonts.monospace
            } else {
                &fonts.all
            };
            names(
                ui,
                e.key,
                now,
                SYSTEM_DEFAULT,
                list.iter().map(String::as_str),
                chrome,
            )
        }
        (Kind::Profile, SettingValue::Str(now)) => {
            let list = profiles.iter().map(|p| p.name.as_str());
            names(ui, e.key, now, FIRST_PROFILE, list, chrome)
        }
        (Kind::Text { max_bytes }, SettingValue::Str(now)) => text_value(ui, now, max_bytes),
        _ => None,
    };
    match picked {
        Some(v) if v != value => {
            draft.set(e, v);
            true
        }
        _ => false,
    }
}

/// A one-line monospace text field showing `now`; the edited text when it
/// changed. The field stops at `max_bytes` characters; the loader checks
/// the byte length on Save.
fn text_value(ui: &mut Ui, now: &str, max_bytes: usize) -> Option<SettingValue> {
    let mut text = now.to_owned();
    let edit = TextEdit::singleline(&mut text)
        .font(egui::TextStyle::Monospace)
        .char_limit(max_bytes)
        .desired_width(TEXT_FIELD_WIDTH);
    ui.add(edit).changed().then_some(SettingValue::Str(text))
}

/// An on/off switch: a rounded track with a knob, the knob right when on.
fn toggle(ui: &mut Ui, on: &mut bool, chrome: &ChromeColors) -> Response {
    let height = ui.spacing().interact_size.y;
    let size = vec2(height * 1.8, height);
    let (rect, mut resp) = ui.allocate_exact_size(size, Sense::click());
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    let now = *on;
    resp.widget_info(|| WidgetInfo::selected(Role::Switch, true, now, ""));
    if ui.is_rect_visible(rect) {
        let how_on = ui.ctx().animate_bool_responsive(resp.id, now);
        let radius = rect.height() / 2.0;
        let lit = resp.hovered() || resp.has_focus();
        let (track, knob) = if now {
            (chrome.strong, chrome.popup)
        } else if lit {
            (chrome.button_hover, chrome.text)
        } else {
            (chrome.button, chrome.dim)
        };
        let painter = ui.painter();
        painter.rect_filled(rect, radius, track);
        let knob_x = egui::lerp((rect.left() + radius)..=(rect.right() - radius), how_on);
        painter.circle_filled(pos2(knob_x, rect.center().y), radius * 0.7, knob);
    }
    resp
}

/// A segmented control: each choice's display name, the current one filled.
fn segmented(
    ui: &mut Ui,
    choices: &[(&'static str, &'static str)],
    now: &str,
    chrome: &ChromeColors,
) -> Option<SettingValue> {
    let mut picked = None;
    Frame::new()
        .fill(chrome.bg)
        .corner_radius(RADIUS)
        .inner_margin(Margin::same(2))
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            let v = ui.visuals_mut();
            v.selection.bg_fill = chrome.button;
            v.selection.stroke.color = chrome.strong;
            v.widgets.hovered.weak_bg_fill = chrome.hover;
            // The control column is right to left: the last choice is
            // added first, so they read left to right.
            for &(value, name) in choices.iter().rev() {
                if ui.selectable_label(value == now, name).clicked() {
                    picked = Some(SettingValue::Str(value.to_owned()));
                }
            }
        });
    picked
}

/// A drop-down showing `shown`; `add` fills its list and returns a pick.
fn drop_down(
    ui: &mut Ui,
    key: &'static str,
    shown: &str,
    chrome: &ChromeColors,
    add: impl FnOnce(&mut Ui) -> Option<SettingValue>,
) -> Option<SettingValue> {
    let popup = menu_styles(ui.ctx(), chrome).popup;
    ComboBox::from_id_salt(("jetty-settings", key))
        .selected_text(shown)
        .width(DROP_W)
        .truncate()
        .popup_style(popup)
        .show_ui(ui, add)
        .inner
        .flatten()
}

/// A drop-down of names: `empty` (the empty value) first, then the current
/// name when `list` lacks it (shown as it is, still selectable), then
/// `list`.
fn names<'a>(
    ui: &mut Ui,
    key: &'static str,
    now: &str,
    empty: &str,
    list: impl Iterator<Item = &'a str> + Clone,
    chrome: &ChromeColors,
) -> Option<SettingValue> {
    let shown = if now.is_empty() { empty } else { now };
    let unknown = !now.is_empty() && !list.clone().any(|n| n == now);
    drop_down(ui, key, shown, chrome, |ui| {
        let mut picked = None;
        if ui.selectable_label(now.is_empty(), empty).clicked() {
            picked = Some(String::new());
        }
        if unknown && ui.selectable_label(true, now).clicked() {
            picked = Some(now.to_owned());
        }
        for n in list {
            if ui.selectable_label(n == now, n).clicked() {
                picked = Some(n.to_owned());
            }
        }
        picked.map(SettingValue::Str)
    })
}

/// A whole number: a drag value (or typed) and its unit, snapped to the
/// step within the range. A value outside the range is shown as it is
/// until the user changes it.
fn int_value(
    ui: &mut Ui,
    n: i64,
    (min, max, step): (i64, i64, i64),
    unit: &str,
) -> Option<SettingValue> {
    if !unit.is_empty() {
        ui.label(unit);
    }
    let mut v = n;
    #[allow(clippy::cast_precision_loss)] // a drag speed: precision is irrelevant
    let speed = step as f64 / 4.0;
    let resp = ui.add(
        DragValue::new(&mut v)
            .range(min..=max)
            .clamp_existing_to_range(false)
            .update_while_editing(false)
            .speed(speed),
    );
    resp.changed()
        .then(|| SettingValue::Int(snap_int(v, min, max, step)))
}

/// A number: a drag value (or typed), a percentage ×100 with "%" when
/// `percent`, snapped to the step within the range. A value outside the
/// range is shown as it is until the user changes it.
fn float_value(
    ui: &mut Ui,
    v: f64,
    (min, max, step): (f64, f64, f64),
    percent: bool,
) -> Option<SettingValue> {
    let k = if percent { 100.0 } else { 1.0 };
    let mut shown = v * k;
    let mut drag = DragValue::new(&mut shown)
        .range(min * k..=max * k)
        .clamp_existing_to_range(false)
        .update_while_editing(false)
        .speed(step * k / 4.0)
        .max_decimals(decimals(step * k));
    if percent {
        drag = drag.suffix("%");
    }
    let resp = ui.add(drag);
    resp.changed()
        .then(|| SettingValue::Float(snap_float(shown / k, min, max, step)))
}

/// The decimal places `step` needs: 0 for 10, 1 for 0.5, 2 for 0.05 (at
/// most 6).
fn decimals(step: f64) -> usize {
    (0..=6)
        .find(|&d| {
            let s = step * 10f64.powi(d);
            (s - s.round()).abs() < 1e-9
        })
        .and_then(|d| usize::try_from(d).ok())
        .unwrap_or(6)
}

/// `v` rounded to a whole number of `step`s, within `min..=max`. The result
/// is rounded to the step's decimal places, so a value dragged back to the
/// file's (0.9) is exactly that, not 0.9000000000000001, and its edit
/// clears.
pub(super) fn snap_float(v: f64, min: f64, max: f64, step: f64) -> f64 {
    let snapped = if step > 0.0 && v.is_finite() {
        let places = i32::try_from(decimals(step)).unwrap_or(6);
        let scale = 10f64.powi(places);
        ((v / step).round() * step * scale).round() / scale
    } else {
        v
    };
    snapped.max(min).min(max)
}

/// `v` rounded to the nearest multiple of `step`, within `min..=max`.
pub(super) fn snap_int(v: i64, min: i64, max: i64, step: i64) -> i64 {
    let snapped = if step > 1 {
        let down = v - v.rem_euclid(step);
        if v.rem_euclid(step) * 2 >= step {
            down.saturating_add(step)
        } else {
            down
        }
    } else {
        v
    };
    snapped.max(min).min(max)
}

/// The Profiles page: each profile's icon, name, command (or "Your shell")
/// and shortcut, read-only.
fn profiles_page(ui: &mut Ui, profiles: &[Profile], chrome: &ChromeColors) {
    for p in profiles {
        ui.add_space(ROW_PAD);
        ui.horizontal_top(|ui| {
            let icon = p.icon.as_deref().unwrap_or("");
            ui.add_sized(
                vec2(28.0, ui.spacing().interact_size.y),
                Label::new(RichText::new(icon).monospace().color(chrome.text)),
            );
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.label(RichText::new(p.name.as_str()).color(chrome.strong));
                let command = p
                    .command
                    .as_ref()
                    .map_or_else(|| "Your shell".to_owned(), |c| c.join(" "));
                ui.add(Label::new(RichText::new(command).size(SMALL_PT).color(chrome.dim)).wrap());
            });
            if let Some(chord) = p.shortcut.as_deref().and_then(|s| parse_chord(s).ok()) {
                ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                    ui.label(RichText::new(chord_text(&chord)).color(chrome.text));
                });
            }
        });
        ui.add_space(ROW_PAD);
    }
}
