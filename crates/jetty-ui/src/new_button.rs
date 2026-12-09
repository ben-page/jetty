//! The tab bar's split "New" button: `+ New` opens a tab with the default
//! profile, `▾` lists the profiles, New Window and the splits.
//!
//! One unit after the last tab. It has no frame until the pointer is over
//! either half, then one rounded fill under both with a faint divider
//! between them (a hover affordance, not a line in the chrome).

use egui::{Align2, CornerRadius, Id, Rect, Sense, Stroke, TextStyle, Ui, pos2, vec2};
use jetty_config::{Action, Chord};
use jetty_protocol::{SplitDir, TerminalId};

use crate::chrome::ChromeColors;
use crate::menus::{Command, chord_label};
use crate::profiles::ProfileLabel;
use crate::tabs::{RADIUS, TAB_H};

/// The label of the main half.
const LABEL: &str = "+ New";
/// The label of the list half.
const ARROW: &str = "▾";
/// The main half's name (tooltip and accessibility label).
const MAIN_NAME: &str = "New Tab";
/// The list half's name (tooltip and accessibility label).
const LIST_NAME: &str = "New…";
/// Horizontal padding inside the main half.
const LABEL_PAD: f32 = 10.0;
/// Horizontal padding inside the list half.
const ARROW_PAD: f32 = 7.0;
/// Space kept above and below the divider.
const DIVIDER_INSET: f32 = 8.0;

/// A row of the "▾" list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NewItem {
    /// A tab with the profile at this index.
    Profile(usize),
    /// A line between the profiles and the rest.
    Separator,
    /// A new window.
    NewWindow,
    /// Split the focused terminal.
    Split(SplitDir),
}

/// The list's rows for `profiles` profiles: each profile in order, a
/// separator, New Window, Split Right and Split Down.
#[must_use]
pub fn new_menu_items(profiles: usize) -> Vec<NewItem> {
    let mut v: Vec<NewItem> = (0..profiles).map(NewItem::Profile).collect();
    v.extend([
        NewItem::Separator,
        NewItem::NewWindow,
        NewItem::Split(SplitDir::Right),
        NewItem::Split(SplitDir::Down),
    ]);
    v
}

/// What choosing `item` does. `None` for the separator and for a split with
/// no focused terminal: that row is drawn disabled, so a split is never sent
/// for a terminal that is not there.
#[must_use]
pub fn item_command(item: &NewItem, focused: Option<TerminalId>) -> Option<Command> {
    match *item {
        NewItem::Profile(i) => Some(Command::NewTabWith(i)),
        NewItem::Separator => None,
        NewItem::NewWindow => Some(Command::NewWindow),
        NewItem::Split(dir) => focused.map(|t| Command::Split(t, dir)),
    }
}

/// The shortcut text of the list's built-in rows, as the menu bar shows it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NewShortcuts {
    /// New Window.
    pub new_window: Option<String>,
    /// Split Right.
    pub split_right: Option<String>,
    /// Split Down.
    pub split_down: Option<String>,
}

impl NewShortcuts {
    /// The shortcuts `bindings` give the three actions. Built when the
    /// settings load, not every frame.
    #[must_use]
    pub fn new(bindings: &[(Chord, Action)]) -> Self {
        Self {
            new_window: chord_label(bindings, Action::NewWindow),
            split_right: chord_label(bindings, Action::SplitRight),
            split_down: chord_label(bindings, Action::SplitDown),
        }
    }

    fn of(&self, item: &NewItem) -> Option<&str> {
        match item {
            NewItem::NewWindow => self.new_window.as_deref(),
            NewItem::Split(SplitDir::Right) => self.split_right.as_deref(),
            NewItem::Split(_) => self.split_down.as_deref(),
            NewItem::Profile(_) | NewItem::Separator => None,
        }
    }
}

/// Widths of the two halves.
#[derive(Clone, Copy, PartialEq)]
struct Halves {
    main: f32,
    list: f32,
}

/// The two halves' widths. Measured once per font and pixel density and
/// kept in the context, so a frame allocates nothing for it, and the same
/// whatever the pointer does (the bar never reflows on hover).
fn halves(ui: &Ui) -> Halves {
    let font = TextStyle::Button.resolve(ui.style());
    let key = (font.size.to_bits(), ui.ctx().pixels_per_point().to_bits());
    let id = Id::unique("jetty-new-button-width");
    if let Some((k, h)) = ui.data(|d| d.get_temp::<((u32, u32), Halves)>(id))
        && k == key
    {
        return h;
    }
    let width = |text: &'static str| {
        ui.painter()
            .layout_no_wrap(text.to_owned(), font.clone(), egui::Color32::WHITE)
            .size()
            .x
    };
    let h = Halves {
        main: width(LABEL) + 2.0 * LABEL_PAD,
        list: width(ARROW) + 2.0 * ARROW_PAD,
    };
    ui.data_mut(|d| d.insert_temp(id, (key, h)));
    h
}

/// The width the button takes in the tab bar.
#[must_use]
pub fn button_width(ui: &Ui) -> f32 {
    let h = halves(ui);
    h.main + h.list
}

/// Draws the button; returns the command the user chose, if any.
/// `focused` is the active tab's focused terminal (the splits' target).
pub fn new_button(
    ui: &mut Ui,
    profiles: &[ProfileLabel],
    shortcuts: &NewShortcuts,
    focused: Option<TerminalId>,
    colors: &ChromeColors,
) -> Option<Command> {
    let h = halves(ui);
    let (rect, _) = ui.allocate_exact_size(vec2(h.main + h.list, TAB_H), Sense::hover());
    let split = rect.left() + h.main;
    let main_rect = Rect::from_min_max(rect.min, pos2(split, rect.bottom()));
    let list_rect = Rect::from_min_max(pos2(split, rect.top()), rect.max);
    let id = ui.scope_id().with("jetty-new-button");
    let main = ui
        .interact(main_rect, id.with("main"), Sense::click())
        .on_hover_text(MAIN_NAME);
    let list = ui
        .interact(list_rect, id.with("list"), Sense::click())
        .on_hover_text(LIST_NAME);
    // Painted by hand, so named for assistive technology here.
    for (half, name) in [(&main, MAIN_NAME), (&list, LIST_NAME)] {
        half.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name));
    }
    let open = egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(&list));
    let hot = main.hovered() || list.hovered() || open;

    let painter = ui.painter();
    if hot {
        painter.rect_filled(rect, CornerRadius::same(RADIUS), colors.hover);
        let x = split.round();
        painter.line_segment(
            [
                pos2(x, rect.top() + DIVIDER_INSET),
                pos2(x, rect.bottom() - DIVIDER_INSET),
            ],
            Stroke::new(1.0, colors.active),
        );
    }
    let font = TextStyle::Button.resolve(ui.style());
    // `dim` is not readable on a hover fill, so the text is `text`/`strong`.
    let ink = |on: bool| if on { colors.strong } else { colors.text };
    painter.text(
        main_rect.center(),
        Align2::CENTER_CENTER,
        LABEL,
        font.clone(),
        ink(hot && !list.hovered()),
    );
    painter.text(
        list_rect.center(),
        Align2::CENTER_CENTER,
        ARROW,
        font,
        ink(hot && !main.hovered()),
    );

    let mut picked = main.clicked().then_some(Command::NewTab);
    let popup = crate::chrome::menu_styles(ui.ctx(), colors).popup;
    egui::Popup::menu(&list).style(popup).show(|ui| {
        for item in new_menu_items(profiles.len()) {
            let row = match item {
                NewItem::Separator => {
                    ui.separator();
                    continue;
                }
                NewItem::Profile(i) => profiles
                    .get(i)
                    .map(|p| (p.text.as_str(), p.shortcut.as_deref())),
                NewItem::NewWindow => Some(("New Window", shortcuts.of(&item))),
                NewItem::Split(SplitDir::Right) => Some(("Split Right", shortcuts.of(&item))),
                NewItem::Split(_) => Some(("Split Down", shortcuts.of(&item))),
            };
            let Some((text, shortcut)) = row else {
                continue;
            };
            let command = item_command(&item, focused);
            let button = egui::Button::new(text).shortcut_text(shortcut.unwrap_or_default());
            if ui.add_enabled(command.is_some(), button).clicked() {
                picked = command;
            }
        }
    });
    picked
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs `new_button` in headless frames, clicks at the point `click`
    /// picks in the button's rect, and returns the labels of the widgets
    /// reported clicked.
    fn clicked_labels(click: impl Fn(Rect) -> egui::Pos2) -> Vec<String> {
        let ctx = egui::Context::default();
        ctx.set_fonts(crate::chrome::fonts());
        let colors = crate::chrome::chrome_colors(&jetty_config::ColorScheme::default());
        let area = std::cell::Cell::new(Rect::NOTHING);
        let frame = |events: Vec<egui::Event>| {
            let mut out = ctx.run_ui(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    ui.horizontal(|ui| {
                        let start = ui.cursor().min;
                        let _ = new_button(ui, &[], &NewShortcuts::default(), None, &colors);
                        area.set(Rect::from_min_size(start, vec2(button_width(ui), TAB_H)));
                    });
                },
            );
            out.textures_delta.clear();
            out.platform_output.events
        };
        let _ = frame(vec![]);
        let _ = frame(vec![]);
        let at = click(area.get());
        let _ = frame(vec![egui::Event::PointerMoved(at)]);
        let button = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        frame(vec![button(true), button(false)])
            .into_iter()
            .filter_map(|e| match e {
                egui::output::OutputEvent::Clicked(info) => info.label,
                _ => None,
            })
            .collect()
    }

    #[test]
    fn both_halves_name_themselves() {
        assert_eq!(
            clicked_labels(|r| pos2(r.left() + 4.0, r.center().y)),
            vec!["New Tab".to_owned()]
        );
        assert_eq!(
            clicked_labels(|r| pos2(r.right() - 4.0, r.center().y)),
            vec!["New…".to_owned()]
        );
    }

    #[test]
    fn the_list_is_profiles_then_window_and_splits() {
        assert_eq!(
            new_menu_items(2),
            vec![
                NewItem::Profile(0),
                NewItem::Profile(1),
                NewItem::Separator,
                NewItem::NewWindow,
                NewItem::Split(SplitDir::Right),
                NewItem::Split(SplitDir::Down)
            ]
        );
    }

    #[test]
    fn splits_need_a_focused_terminal() {
        let t = TerminalId::from(7);
        assert_eq!(item_command(&NewItem::Split(SplitDir::Right), None), None);
        assert_eq!(
            item_command(&NewItem::Split(SplitDir::Down), Some(t)),
            Some(Command::Split(t, SplitDir::Down))
        );
        assert_eq!(
            item_command(&NewItem::Profile(1), None),
            Some(Command::NewTabWith(1))
        );
        assert_eq!(
            item_command(&NewItem::NewWindow, None),
            Some(Command::NewWindow)
        );
    }
}
