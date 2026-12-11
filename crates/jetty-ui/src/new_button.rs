//! The tab bar's split "New" button: `+ New` opens a tab with the default
//! profile, `▾` lists the profiles, New Window (not in single window mode)
//! and the splits.
//!
//! One unit after the last tab. It has no frame until the pointer is over
//! either half, then one rounded fill under both with a faint divider
//! between them (a hover affordance, not a line in the chrome).
//!
//! Wrap style draws a square "+" (a quiet pill) and a narrow "▾" instead
//! ([`pinned_new_buttons`]); they do the same. They follow the last tab, and
//! wait at the tab bar's right end while a tab is dragged or the bottom row
//! is scrolled out of view (see `tabs::wrap_rows`).

use egui::{Align2, CornerRadius, Id, Rect, Sense, Stroke, TextStyle, Ui, pos2, vec2};
use jetty_config::{Action, Chord, WindowMode};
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
/// The pinned "+" button's name (tooltip and accessibility label).
const PLUS_NAME: &str = "New tab";
/// The pinned "▾" button's name (tooltip and accessibility label).
const PINNED_LIST_NAME: &str = "New tab from a profile";
/// The pinned "▾" button's width.
const PINNED_LIST_W: f32 = 20.0;
/// The width the pinned "+" and "▾" buttons take together.
pub const PINNED_W: f32 = TAB_H + PINNED_LIST_W;
/// Length and width of each stroke of the pinned "+".
const PLUS_ARM: f32 = 10.0;
const PLUS_STROKE: f32 = 1.6;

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
/// separator, New Window (left out in single window mode, `window_mode`),
/// Split Right and Split Down.
#[must_use]
pub fn new_menu_items(profiles: usize, window_mode: WindowMode) -> Vec<NewItem> {
    let mut v: Vec<NewItem> = (0..profiles).map(NewItem::Profile).collect();
    v.push(NewItem::Separator);
    if crate::workspaces::opens_windows(window_mode) {
        v.push(NewItem::NewWindow);
    }
    v.extend([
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
    window_mode: WindowMode,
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
        .on_hover_ui(|ui| {
            ui.label(MAIN_NAME);
        });
    let list = ui
        .interact(list_rect, id.with("list"), Sense::click())
        .on_hover_ui(|ui| {
            ui.label(LIST_NAME);
        });
    // Painted by hand, so named for assistive technology here. The tooltips
    // are built only when shown: no string per frame.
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
    // The rule: while the button is hot (a half hovered, or the list open) a
    // half is `strong` unless the pointer is on the other half, which is then
    // the one that is `strong`. So while the list is open with the pointer
    // away from the button, both halves are `strong`; at rest both are `text`.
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

    let picked = main.clicked().then_some(Command::NewTab);
    list_menu(&list, profiles, shortcuts, focused, window_mode, colors).or(picked)
}

/// Wrap style's pinned buttons, side by side: a square "+" that opens a tab
/// with the default profile, and a narrow "▾" that lists the profiles (see
/// [`new_button`]). Returns the command the user chose, if any.
pub fn pinned_new_buttons(
    ui: &mut Ui,
    profiles: &[ProfileLabel],
    shortcuts: &NewShortcuts,
    focused: Option<TerminalId>,
    window_mode: WindowMode,
    colors: &ChromeColors,
) -> Option<Command> {
    let (rect, _) = ui.allocate_exact_size(vec2(PINNED_W, TAB_H), Sense::hover());
    let plus_rect = Rect::from_min_size(rect.min, vec2(TAB_H, TAB_H));
    let list_rect = Rect::from_min_max(pos2(plus_rect.right(), rect.top()), rect.max);
    let id = ui.scope_id().with("jetty-pinned-new");
    let plus = ui
        .interact(plus_rect, id.with("plus"), Sense::click())
        .on_hover_ui(|ui| {
            ui.label(PLUS_NAME);
        });
    let list = ui
        .interact(list_rect, id.with("list"), Sense::click())
        .on_hover_ui(|ui| {
            ui.label(PINNED_LIST_NAME);
        });
    // Painted by hand, so named for assistive technology here.
    for (button, name) in [(&plus, PLUS_NAME), (&list, PINNED_LIST_NAME)] {
        button.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name));
    }
    let open = egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(&list));

    let painter = ui.painter();
    // The "+" rests as a quiet pill and brightens a step under the pointer,
    // as a tab does; `tab_text` reads on both.
    let fill = if plus.hovered() {
        colors.tab_hover
    } else {
        colors.tab
    };
    painter.rect_filled(plus_rect, CornerRadius::same(RADIUS), fill);
    let (c, arm) = (plus_rect.center(), PLUS_ARM / 2.0);
    let stroke = Stroke::new(PLUS_STROKE, colors.tab_text);
    painter.line_segment([c - vec2(arm, 0.0), c + vec2(arm, 0.0)], stroke);
    painter.line_segment([c - vec2(0.0, arm), c + vec2(0.0, arm)], stroke);
    // The "▾" has no frame until hovered or open, as the text button's.
    let hot = list.hovered() || open;
    if hot {
        painter.rect_filled(list_rect, CornerRadius::same(RADIUS), colors.hover);
    }
    let ink = if hot { colors.strong } else { colors.text };
    let font = TextStyle::Button.resolve(ui.style());
    painter.text(list_rect.center(), Align2::CENTER_CENTER, ARROW, font, ink);

    let picked = plus.clicked().then_some(Command::NewTab);
    list_menu(&list, profiles, shortcuts, focused, window_mode, colors).or(picked)
}

/// The "▾" list, opened by a click on `list`: the profiles, New Window and
/// the splits. Returns the command chosen, if any.
fn list_menu(
    list: &egui::Response,
    profiles: &[ProfileLabel],
    shortcuts: &NewShortcuts,
    focused: Option<TerminalId>,
    window_mode: WindowMode,
    colors: &ChromeColors,
) -> Option<Command> {
    let mut picked = None;
    let popup = crate::chrome::menu_styles(&list.ctx, colors).popup;
    egui::Popup::menu(list).style(popup).show(|ui| {
        for item in new_menu_items(profiles.len(), window_mode) {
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
                        let _ = new_button(
                            ui,
                            &[],
                            &NewShortcuts::default(),
                            None,
                            WindowMode::Window,
                            &colors,
                        );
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
    fn single_mode_lists_no_new_window() {
        assert_eq!(
            new_menu_items(1, WindowMode::Single),
            vec![
                NewItem::Profile(0),
                NewItem::Separator,
                NewItem::Split(SplitDir::Right),
                NewItem::Split(SplitDir::Down)
            ]
        );
        assert!(new_menu_items(1, WindowMode::Switcher).contains(&NewItem::NewWindow));
    }

    #[test]
    fn the_list_is_profiles_then_window_and_splits() {
        assert_eq!(
            new_menu_items(2, WindowMode::Window),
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

    #[test]
    fn the_shortcuts_match_the_menu_bars() {
        let mut bindings = jetty_config::default_bindings();
        let shortcuts = NewShortcuts::new(&bindings);
        for (got, action) in [
            (&shortcuts.new_window, Action::NewWindow),
            (&shortcuts.split_right, Action::SplitRight),
            (&shortcuts.split_down, Action::SplitDown),
        ] {
            assert!(got.is_some(), "{action:?} has a default chord");
            assert_eq!(*got, chord_label(&bindings, action), "{action:?}");
        }
        // A settings reload rebuilds them from the new bindings.
        let moved = jetty_config::parse_chord("Ctrl+Alt+J").unwrap();
        for (chord, action) in &mut bindings {
            if *action == Action::SplitDown {
                *chord = moved.clone();
            }
        }
        let reloaded = NewShortcuts::new(&bindings);
        assert_eq!(
            reloaded.split_down,
            chord_label(&bindings, Action::SplitDown)
        );
        assert_ne!(reloaded.split_down, shortcuts.split_down);
        assert_eq!(reloaded.split_right, shortcuts.split_right);
    }

    /// What one frame of the button drew.
    struct Drawn {
        /// The width the button took.
        width: f32,
        /// `button_width` for the same frame.
        reserved: f32,
        /// Every rect fill, in paint order.
        fills: Vec<egui::Color32>,
        /// The `+ New` and `▾` text colours.
        inks: (egui::Color32, egui::Color32),
    }

    /// A headless window with the button, driven frame by frame.
    struct Rig {
        ctx: egui::Context,
        colors: ChromeColors,
        area: std::cell::Cell<Rect>,
    }

    impl Rig {
        fn new() -> Self {
            let ctx = egui::Context::default();
            ctx.set_fonts(crate::chrome::fonts());
            let rig = Self {
                ctx,
                colors: crate::chrome::chrome_colors(&jetty_config::ColorScheme::default()),
                area: std::cell::Cell::new(Rect::NOTHING),
            };
            let _ = rig.frame(vec![]); // installs the fonts
            rig
        }

        fn frame(&self, events: Vec<egui::Event>) -> Drawn {
            let mut width = 0.0;
            let mut reserved = 0.0;
            let mut out = self.ctx.run_ui(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    let r = ui.horizontal(|ui| {
                        let start = ui.cursor().min;
                        let _ = new_button(
                            ui,
                            &[],
                            &NewShortcuts::default(),
                            None,
                            WindowMode::Window,
                            &self.colors,
                        );
                        reserved = button_width(ui);
                        self.area
                            .set(Rect::from_min_size(start, vec2(reserved, TAB_H)));
                    });
                    width = r.response.rect.width();
                },
            );
            out.textures_delta.clear();
            let mut fills = Vec::new();
            let mut texts = Vec::new();
            for s in &out.shapes {
                match &s.shape {
                    egui::Shape::Rect(r) if r.fill != egui::Color32::TRANSPARENT => {
                        fills.push(r.fill);
                    }
                    egui::Shape::Text(t) => {
                        if let Some(sec) = t.galley.job.sections.first() {
                            texts.push((t.galley.text().to_owned(), sec.format.color));
                        }
                    }
                    _ => {}
                }
            }
            let ink = |what: &str| {
                texts
                    .iter()
                    .find(|(t, _)| t == what)
                    .map_or(egui::Color32::TRANSPARENT, |(_, c)| *c)
            };
            Drawn {
                width,
                reserved,
                fills,
                inks: (ink(LABEL), ink(ARROW)),
            }
        }

        fn left(&self) -> egui::Pos2 {
            let r = self.area.get();
            pos2(r.left() + 4.0, r.center().y)
        }

        fn right(&self) -> egui::Pos2 {
            let r = self.area.get();
            pos2(r.right() - 4.0, r.center().y)
        }

        /// Moves the pointer to `at` and draws.
        fn hover(&self, at: egui::Pos2) -> Drawn {
            self.frame(vec![egui::Event::PointerMoved(at)])
        }

        /// Clicks the list half and moves the pointer away: the list is open.
        fn open_list_and_leave(&self) -> Drawn {
            let at = self.right();
            let _ = self.hover(at);
            let button = |pressed| egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            let _ = self.frame(vec![button(true), button(false)]);
            self.hover(pos2(500.0, 500.0))
        }
    }

    #[test]
    fn the_reserved_width_is_the_same_hovered_open_or_at_rest() {
        let rig = Rig::new();
        let rest = rig.hover(pos2(500.0, 500.0));
        assert!(rest.width > 0.0);
        assert_eq!(
            rest.width, rest.reserved,
            "the button takes what it reserves"
        );
        let on_main = rig.hover(rig.left());
        let on_list = rig.hover(rig.right());
        let open = rig.open_list_and_leave();
        for (state, d) in [("main", &on_main), ("list", &on_list), ("open", &open)] {
            assert_eq!(d.width, rest.width, "drawn width, {state}");
            assert_eq!(d.reserved, rest.reserved, "reserved width, {state}");
        }
        assert!(rest.fills.is_empty(), "no fill at rest");
        assert_eq!(on_main.fills, vec![rig.colors.hover], "hover fill");
        assert_eq!(open.fills, vec![rig.colors.hover], "the open list keeps it");
    }

    #[test]
    fn text_is_strong_on_the_hot_half_and_both_while_the_list_is_open() {
        let rig = Rig::new();
        let (text, strong) = (rig.colors.text, rig.colors.strong);
        assert_eq!(rig.hover(pos2(500.0, 500.0)).inks, (text, text), "rest");
        assert_eq!(rig.hover(rig.left()).inks, (strong, text), "on +New");
        assert_eq!(rig.hover(rig.right()).inks, (text, strong), "on the list");
        assert_eq!(rig.open_list_and_leave().inks, (strong, strong), "open");
    }
}
