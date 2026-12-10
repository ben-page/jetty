//! The chrome's look: the bundled Inter fonts, the egui style and the colours.
//!
//! Every chrome colour is derived from the active colour scheme, so the menu
//! bar and tab bar follow the terminal's background (dark or light) and the
//! rest of the scheme. The chrome draws no lines of its own to
//! separate the menu bar, tab bar and panes: surfaces differ by a shade.

use egui::containers::menu::MenuConfig;
use egui::style::StyleModifier;
use egui::{
    Color32, Context, FontData, FontDefinitions, FontFamily, FontId, Frame, Margin, Stroke, Style,
    TextStyle, Vec2, Visuals, vec2,
};
use jetty_config::{ColorScheme, Rgb};
use std::sync::{Arc, LazyLock};

/// The named font family holding Inter Medium (selected tab and similar).
pub const MEDIUM: &str = "inter-medium";

/// Minimum WCAG contrast ratio of chrome text against the chrome fills.
pub(crate) const MIN_CONTRAST: f32 = 4.5;

/// The contrast the text extreme reaches on the chrome's fills once
/// [`lift_fills`] has moved them, a little above [`MIN_CONTRAST`] so the text
/// guard has room.
const FILL_HEADROOM: f32 = 5.0;

/// The chrome's colours, derived from a colour scheme by [`chrome_colors`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ChromeColors {
    /// The menu bar and tab bar background: the terminal's, a shade toward its text.
    pub bg: Color32,
    /// A hovered widget's fill.
    pub hover: Color32,
    /// A pressed or active widget's fill.
    pub active: Color32,
    /// Pop-ups and windows.
    pub popup: Color32,
    /// A hovered row in a drop-down menu: as far from `popup` as `hover`
    /// is from `bg`, so the row under the pointer shows.
    pub popup_hover: Color32,
    /// A framed button at rest (dialogs, toasts, the Overview's rows): a
    /// step past `popup`, so it shows on a dialog as well as on the bar.
    pub button: Color32,
    /// A hovered framed button: a step past `button`.
    pub button_hover: Color32,
    /// An unselected tab at rest: a quiet pill on the bar.
    pub tab: Color32,
    /// A hovered unselected tab: a step brighter than `tab`.
    pub tab_hover: Color32,
    /// The selected tab: a clearly brighter pill.
    pub tab_active: Color32,
    /// An Overview card's body.
    pub card: Color32,
    /// An Overview card's header strip.
    pub card_header: Color32,
    /// Title and branch text of an unselected tab; readable on `tab` and
    /// `tab_hover`.
    pub tab_text: Color32,
    /// Emphasised text; readable on `bg`, `hover`, `active`, `popup_hover`,
    /// `button`, `button_hover`, `tab_active`, `card` and `card_header`.
    pub strong: Color32,
    /// Ordinary chrome text; readable on `bg`, `hover`, `popup`, `active`,
    /// `popup_hover`, `button`, `tab_active`, `card` and `card_header`.
    pub text: Color32,
    /// De-emphasised text. Guarded only against `bg` and `popup`: draw it on
    /// unfilled chrome and in pop-ups, never on a `hover` or `active` fill
    /// (use `text` there, or `card_dim` in an Overview card).
    pub dim: Color32,
    /// De-emphasised text inside an Overview card; readable on `card`,
    /// `card_header`, `tab_hover` and `tab_active` (a card's rows at rest,
    /// selected and hovered).
    pub card_dim: Color32,
    /// The chrome is dark: white contrasts more with `bg` than black does.
    /// Text is guarded toward white on a dark chrome, toward black on a
    /// light one, and egui's dark or light visuals are the base.
    pub dark: bool,
}

/// Per channel `round(a + (b - a) * t)`: `a` moved the fraction `t` toward `b`.
#[must_use]
pub fn mix(a: Rgb, b: Rgb, t: f32) -> Rgb {
    let ch = |x: u8, y: u8| {
        let v = f32::from(x) + (f32::from(y) - f32::from(x)) * t;
        // Clamped to a byte, so the cast cannot truncate.
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let b = v.round().clamp(0.0, 255.0) as u8;
        b
    };
    Rgb(ch(a.0, b.0), ch(a.1, b.1), ch(a.2, b.2))
}

fn linear(v: u8) -> f32 {
    let s = f32::from(v) / 255.0;
    if s <= 0.03928 {
        s / 12.92
    } else {
        ((s + 0.055) / 1.055).powf(2.4)
    }
}

/// WCAG relative luminance.
fn luminance(c: Rgb) -> f32 {
    0.2126 * linear(c.0) + 0.7152 * linear(c.1) + 0.0722 * linear(c.2)
}

/// WCAG contrast ratio, 1.0 to 21.0.
pub(crate) fn contrast(a: Rgb, b: Rgb) -> f32 {
    let (x, y) = (luminance(a), luminance(b));
    (x.max(y) + 0.05) / (x.min(y) + 0.05)
}

/// `color`, moved toward white (`dark` chrome) or black (light chrome) in 1%
/// steps until its contrast against every fill is at least `min`; unchanged
/// when it already is.
///
/// A scheme's own colours do not always read on its chrome: solarized's
/// bright black is its background, so the dim text would vanish. The guard
/// keeps the scheme's hue and moves as little as it can.
fn ensure_contrast(color: Rgb, fills: &[Rgb], min: f32, dark: bool) -> Rgb {
    let ok = |c: Rgb| fills.iter().all(|&f| contrast(c, f) >= min);
    if ok(color) {
        return color;
    }
    let target = if dark {
        Rgb(255, 255, 255)
    } else {
        Rgb(0, 0, 0)
    };
    (1u8..=100)
        .map(|k| mix(color, target, f32::from(k) / 100.0))
        .find(|&c| ok(c))
        .unwrap_or(target)
}

/// The fills moved away from the text extreme (toward black on a dark chrome,
/// toward white on a light one) when that extreme does not reach
/// [`MIN_CONTRAST`] on the one nearest it, in 1% steps until it reaches
/// [`FILL_HEADROOM`]. Every fill moves by the same fraction, so their order
/// holds. On a mid grey the fills would otherwise sit where neither white
/// nor black text reads on all of them, and the text guard could not succeed;
/// this only acts there, so a scheme whose fills already read is untouched.
fn lift_fills<const N: usize>(fills: [Rgb; N], dark: bool) -> [Rgb; N] {
    let (extreme, away) = if dark {
        (Rgb(255, 255, 255), Rgb(0, 0, 0))
    } else {
        (Rgb(0, 0, 0), Rgb(255, 255, 255))
    };
    let worst = |f: &[Rgb; N]| {
        f.iter()
            .map(|&c| contrast(extreme, c))
            .fold(f32::INFINITY, f32::min)
    };
    if worst(&fills) >= MIN_CONTRAST {
        return fills;
    }
    (1u8..=100)
        .map(|k| fills.map(|c| mix(c, away, f32::from(k) / 100.0)))
        .find(|f| worst(f) >= FILL_HEADROOM)
        .unwrap_or_else(|| fills.map(|_| away))
}

/// A scheme colour as egui's.
pub(crate) fn color32(c: Rgb) -> Color32 {
    Color32::from_rgb(c.0, c.1, c.2)
}

/// [`contrast`] of two egui colours (alpha ignored).
pub(crate) fn contrast32(a: Color32, b: Color32) -> f32 {
    contrast(Rgb(a.r(), a.g(), a.b()), Rgb(b.r(), b.g(), b.b()))
}

/// The chrome's colours for `scheme`: the background a few percent toward the
/// foreground (hover, active and pop-ups further along), text from the scheme's
/// foreground and bright black, kept readable by [`ensure_contrast`].
#[must_use]
pub fn chrome_colors(scheme: &ColorScheme) -> ChromeColors {
    let (bg, fg) = (scheme.background, scheme.foreground);
    let (bar, hover, active, popup) = (
        mix(bg, fg, 0.03),
        mix(bg, fg, 0.07),
        mix(bg, fg, 0.10),
        mix(bg, fg, 0.06),
    );
    // `popup` plus a little more than the bar-to-hover step: egui draws a
    // drop-down on `popup`, and a row one percent off it would not show.
    let popup_hover = mix(bg, fg, 0.11);
    // Framed buttons rest a step past `popup` (dialogs sit on it) and
    // brighten (or darken) by another step under the pointer.
    let (button, button_hover) = (mix(bg, fg, 0.13), mix(bg, fg, 0.17));
    // Dark or light by the black/white crossover, not luminance 0.5: on a
    // mid grey (#999999, luminance 0.32) black reads far better than white.
    let (white, black) = (Rgb(255, 255, 255), Rgb(0, 0, 0));
    let dark = contrast(bar, white) > contrast(bar, black);
    let (tab, tab_hover, tab_active) = (mix(bg, fg, 0.08), mix(bg, fg, 0.12), mix(bg, fg, 0.22));
    let (card, card_header) = (mix(bg, fg, 0.10), mix(bg, fg, 0.16));
    let [
        bar,
        hover,
        active,
        popup,
        popup_hover,
        button,
        button_hover,
        tab,
        tab_hover,
        tab_active,
        card,
        card_header,
    ] = lift_fills(
        [
            bar,
            hover,
            active,
            popup,
            popup_hover,
            button,
            button_hover,
            tab,
            tab_hover,
            tab_active,
            card,
            card_header,
        ],
        dark,
    );
    let guard = |c: Rgb, fills: &[Rgb]| ensure_contrast(c, fills, MIN_CONTRAST, dark);
    ChromeColors {
        bg: color32(bar),
        hover: color32(hover),
        active: color32(active),
        popup: color32(popup),
        popup_hover: color32(popup_hover),
        button: color32(button),
        button_hover: color32(button_hover),
        tab: color32(tab),
        tab_hover: color32(tab_hover),
        tab_active: color32(tab_active),
        card: color32(card),
        card_header: color32(card_header),
        tab_text: color32(guard(mix(fg, bg, 0.10), &[tab, tab_hover])),
        strong: color32(guard(
            fg,
            &[
                bar,
                hover,
                active,
                popup_hover,
                button,
                button_hover,
                tab_active,
                card,
                card_header,
            ],
        )),
        text: color32(guard(
            mix(fg, bg, 0.25),
            &[
                bar,
                hover,
                popup,
                active,
                popup_hover,
                button,
                tab_active,
                card,
                card_header,
            ],
        )),
        dim: color32(guard(scheme.palette[8], &[bar, popup])),
        card_dim: color32(guard(
            scheme.palette[8],
            &[card, card_header, tab_hover, tab_active],
        )),
        dark,
    }
}

/// The link colours the grid draws: `(hover, armed)`. A hovered link's underline takes the quiet
/// `dim` text colour; an armed link's text and underline take the accent egui's visuals give selected
/// text (light blue on a dark chrome, dark blue on a light one).
#[must_use]
pub fn link_colors(colors: &ChromeColors) -> (Rgb, Rgb) {
    let accent = if colors.dark {
        Visuals::dark()
    } else {
        Visuals::light()
    }
    .selection
    .stroke
    .color;
    let rgb = |c: Color32| Rgb(c.r(), c.g(), c.b());
    (rgb(colors.dim), rgb(accent))
}

/// The bundled fonts: Inter Regular first in `Proportional`, egui's defaults
/// after it (they carry the glyphs Inter lacks); [`MEDIUM`] holds Inter Medium
/// then the same fallbacks.
#[must_use]
pub fn fonts() -> FontDefinitions {
    let mut defs = FontDefinitions::default();
    defs.font_data.insert(
        "inter-regular".to_owned(),
        Arc::new(FontData::from_static(include_bytes!(
            "../../../assets/fonts/Inter-Regular.ttf"
        ))),
    );
    defs.font_data.insert(
        MEDIUM.to_owned(),
        Arc::new(FontData::from_static(include_bytes!(
            "../../../assets/fonts/Inter-Medium.ttf"
        ))),
    );
    // Inter lacks some symbols the chrome draws ("▾"); egui's proportional
    // fonts then its monospace ones (Hack has them) are the fallbacks.
    let mut fallbacks = defs
        .families
        .get(&FontFamily::Proportional)
        .cloned()
        .unwrap_or_default();
    for name in defs
        .families
        .get(&FontFamily::Monospace)
        .cloned()
        .unwrap_or_default()
    {
        if !fallbacks.contains(&name) {
            fallbacks.push(name);
        }
    }
    let with = |first: &str| {
        let mut v = vec![first.to_owned()];
        v.extend(fallbacks.iter().cloned());
        v
    };
    let regular = with("inter-regular");
    let medium = with(MEDIUM);
    defs.families.insert(FontFamily::Proportional, regular);
    defs.families
        .insert(FontFamily::Name(MEDIUM.into()), medium);
    defs
}

/// Inter Medium at `size` points. The context must have [`fonts`] installed.
#[must_use]
pub fn medium(size: f32) -> FontId {
    static FAMILY: LazyLock<Arc<str>> = LazyLock::new(|| MEDIUM.into());
    FontId::new(size, FontFamily::Name(Arc::clone(&FAMILY)))
}

/// Installs [`fonts`]; once, before the first frame.
pub fn install_fonts(ctx: &Context) {
    ctx.set_fonts(fonts());
}

/// Body and Button text size; Small and Heading keep egui's ratio to it.
const BODY_PT: f32 = 13.5;

/// Button padding, in the menu bar and its drop-downs too.
pub const BUTTON_PADDING: Vec2 = vec2(10.0, 5.0);

/// Sets `style`'s text sizes, spacing and visuals from `colors`. Monospace
/// keeps its size.
pub fn apply_style_to(style: &mut Style, colors: &ChromeColors) {
    let scale = BODY_PT / 13.0;
    for (ts, size) in [
        (TextStyle::Small, 9.0 * scale),
        (TextStyle::Body, BODY_PT),
        (TextStyle::Button, BODY_PT),
        (TextStyle::Heading, 18.0 * scale),
    ] {
        style.text_styles.insert(ts, FontId::proportional(size));
    }
    style.spacing.button_padding = BUTTON_PADDING;

    let mut v = if colors.dark {
        Visuals::dark()
    } else {
        Visuals::light()
    };
    v.panel_fill = colors.bg;
    v.window_fill = colors.popup;
    v.window_stroke = Stroke::NONE;
    v.menu_corner_radius = egui::CornerRadius::same(6);
    v.widgets.noninteractive.fg_stroke = Stroke::new(1.0, colors.text);
    v.widgets.inactive.fg_stroke = Stroke::new(1.0, colors.text);
    v.widgets.hovered.fg_stroke = Stroke::new(1.0, colors.strong);
    v.widgets.active.fg_stroke = Stroke::new(1.0, colors.strong);
    v.widgets.open.fg_stroke = Stroke::new(1.0, colors.strong);
    // Framed buttons (dialogs, toasts, the Overview) show a quiet fill at
    // rest; menus stay frameless through `menu_styles`.
    v.widgets.inactive.weak_bg_fill = colors.button;
    v.widgets.hovered.weak_bg_fill = colors.button_hover;
    v.widgets.active.weak_bg_fill = colors.active;
    v.widgets.open.weak_bg_fill = colors.active;
    v.widgets.inactive.bg_stroke = Stroke::NONE;
    v.widgets.hovered.bg_stroke = Stroke::NONE;
    v.widgets.active.bg_stroke = Stroke::NONE;
    v.widgets.open.bg_stroke = Stroke::NONE;
    style.visuals = v;
}

/// The menu bar's style: egui's menu style (frameless buttons) with the
/// chrome's button padding and fills.
pub fn menu_bar_style_to(style: &mut Style, colors: &ChromeColors) {
    egui::containers::menu::menu_style(style);
    style.spacing.button_padding = BUTTON_PADDING;
    let w = &mut style.visuals.widgets;
    w.hovered.weak_bg_fill = colors.hover;
    w.active.weak_bg_fill = colors.active;
    w.open.weak_bg_fill = colors.active;
}

/// The workspace switcher's style: its combo box rests without a fill
/// (only the active tab has one at rest) and takes `hover` under the pointer
/// and while its list is open, as the `[+ New | ▾]` button does.
pub fn switcher_style_to(style: &mut Style, colors: &ChromeColors) {
    let w = &mut style.visuals.widgets;
    w.inactive.weak_bg_fill = Color32::TRANSPARENT;
    w.hovered.weak_bg_fill = colors.hover;
    w.active.weak_bg_fill = colors.active;
    w.open.weak_bg_fill = colors.hover;
}

/// A drop-down menu's style: the menu bar's, with rows hovered in
/// `popup_hover` (they sit on `popup`, not on the bar).
pub fn popup_menu_style_to(style: &mut Style, colors: &ChromeColors) {
    menu_bar_style_to(style, colors);
    style.visuals.widgets.hovered.weak_bg_fill = colors.popup_hover;
}

/// The styles for egui's menus, which otherwise apply egui's own
/// [`menu_style`](egui::containers::menu::menu_style) (2×0 padding, the
/// global hover fill) over the chrome's.
#[derive(Clone)]
pub struct MenuStyles {
    /// The menu bar's titles ([`menu_bar_style_to`]).
    pub bar: StyleModifier,
    /// Drop-downs, context menus and their submenus ([`popup_menu_style_to`]).
    pub popup: StyleModifier,
    /// A menu config carrying `popup`.
    config: MenuConfig,
}

impl MenuStyles {
    /// The menu config for drop-downs: their style, passed on to submenus.
    #[must_use]
    pub fn config(&self) -> MenuConfig {
        self.config.clone()
    }
}

/// The [`MenuStyles`] for `colors`. Built once per set of colours and kept
/// in the context, so a frame only clones `Arc`s.
#[must_use]
pub fn menu_styles(ctx: &Context, colors: &ChromeColors) -> MenuStyles {
    let id = egui::Id::unique("jetty-menu-styles");
    if let Some((c, styles)) = ctx.data(|d| d.get_temp::<(ChromeColors, MenuStyles)>(id))
        && c == *colors
    {
        return styles;
    }
    let (bar, popup) = (*colors, *colors);
    let popup = StyleModifier::new(move |s| popup_menu_style_to(s, &popup));
    let styles = MenuStyles {
        bar: StyleModifier::new(move |s| menu_bar_style_to(s, &bar)),
        config: MenuConfig::new().style(popup.clone()),
        popup,
    };
    ctx.data_mut(|d| d.insert_temp(id, (*colors, styles.clone())));
    styles
}

/// [`apply_style_to`] on every style the context holds.
pub fn apply_style(ctx: &Context, colors: &ChromeColors) {
    ctx.all_styles_mut(|s| apply_style_to(s, colors));
}

/// The menu bar's frame: the chrome fill, 10 horizontal by 6 vertical.
pub fn menu_frame(colors: &ChromeColors) -> Frame {
    Frame::new()
        .fill(colors.bg)
        .inner_margin(Margin::symmetric(10, 6))
}

/// The tab bar's frame: the chrome fill and the margin the panel's default
/// frame plus two points above and below gave.
pub fn bar_frame(colors: &ChromeColors) -> Frame {
    Frame::new()
        .fill(colors.bg)
        .inner_margin(Margin::symmetric(8, 4))
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Color32, FontId};
    use jetty_config::{Rgb, SCHEME_NAMES, scheme};

    #[test]
    fn medium_shares_one_family_name() {
        let (FontFamily::Name(a), FontFamily::Name(b)) = (medium(10.0).family, medium(12.0).family)
        else {
            panic!("not a named family");
        };
        assert!(Arc::ptr_eq(&a, &b), "medium() must not allocate a name");
    }

    #[test]
    fn crisp_dark_chrome_is_a_shade_off_the_terminal() {
        let c = chrome_colors(&scheme("crisp-dark").unwrap());
        assert_eq!(c.bg, Color32::from_rgb(0x21, 0x22, 0x25));
        assert_eq!(c.active, Color32::from_rgb(0x2e, 0x2f, 0x32));
        assert_eq!(c.strong, Color32::from_rgb(0xda, 0xda, 0xda));
    }

    #[test]
    fn crisp_dark_tab_and_card_fills() {
        let c = chrome_colors(&scheme("crisp-dark").unwrap());
        let rgb = |c: Color32| (c.r(), c.g(), c.b());
        assert_eq!(rgb(c.tab), (0x2a, 0x2b, 0x2e));
        assert_eq!(rgb(c.tab_hover), (0x32, 0x33, 0x35));
        assert_eq!(rgb(c.tab_active), (0x45, 0x46, 0x48));
        assert_eq!(rgb(c.card), (0x2e, 0x2f, 0x32));
        assert_eq!(rgb(c.card_header), (0x3a, 0x3a, 0x3d));
        assert_eq!(rgb(c.tab_text), (0xc7, 0xc7, 0xc7));
    }

    #[test]
    fn tab_and_card_text_is_readable_on_every_scheme() {
        for name in SCHEME_NAMES {
            let c = chrome_colors(&scheme(name).unwrap());
            for fill in [c.tab, c.tab_hover] {
                assert!(
                    contrast32(c.tab_text, fill) >= MIN_CONTRAST,
                    "{name} tab_text"
                );
            }
            for fill in [c.tab_active, c.card, c.card_header] {
                assert!(contrast32(c.strong, fill) >= MIN_CONTRAST, "{name} strong");
                assert!(contrast32(c.text, fill) >= MIN_CONTRAST, "{name} text");
            }
            for fill in [c.card, c.card_header, c.tab_hover, c.tab_active] {
                let ratio = contrast32(c.card_dim, fill);
                assert!(ratio >= MIN_CONTRAST, "{name} card_dim {ratio:.2}");
            }
        }
    }

    #[test]
    fn fills_step_away_from_the_bar_in_order() {
        for name in SCHEME_NAMES {
            let c = chrome_colors(&scheme(name).unwrap());
            let (a, b, d) = (
                contrast32(c.tab, c.bg),
                contrast32(c.tab_hover, c.bg),
                contrast32(c.tab_active, c.bg),
            );
            assert!(a < b && b < d, "{name}: {a} {b} {d}");
        }
    }

    #[test]
    fn chrome_follows_an_overridden_background() {
        let mut s = scheme("crisp-dark").unwrap();
        s.background = Rgb(0, 0, 0);
        let c = chrome_colors(&s);
        assert_eq!(c.bg, color32(mix(Rgb(0, 0, 0), s.foreground, 0.03)));
        assert_eq!(c.bg, Color32::from_rgb(7, 7, 7));
    }

    #[test]
    fn chrome_follows_a_light_scheme() {
        let c = chrome_colors(&scheme("crisp-light").unwrap());
        assert!(!c.dark);
        let mut st = egui::Style::default();
        apply_style_to(&mut st, &c);
        assert!(!st.visuals.dark_mode);
        let mut st = egui::Style::default();
        apply_style_to(&mut st, &chrome_colors(&scheme("crisp-dark").unwrap()));
        assert!(st.visuals.dark_mode);
    }

    #[test]
    fn chrome_text_is_readable_on_every_scheme() {
        // Fill matrix: strong on bg, hover, active, popup_hover, button,
        // button_hover; text on bg, hover, popup, active, popup_hover,
        // button; dim on bg and popup only (never on a hover or active fill).
        for name in SCHEME_NAMES {
            let c = chrome_colors(&scheme(name).unwrap());
            let matrix = [
                (
                    "strong",
                    c.strong,
                    vec![
                        c.bg,
                        c.hover,
                        c.active,
                        c.popup_hover,
                        c.button,
                        c.button_hover,
                    ],
                ),
                (
                    "text",
                    c.text,
                    vec![c.bg, c.hover, c.popup, c.active, c.popup_hover, c.button],
                ),
                ("dim", c.dim, vec![c.bg, c.popup]),
            ];
            for (what, text, fills) in matrix {
                for fill in fills {
                    let r = contrast32(text, fill);
                    assert!(r >= 4.5, "{name}: {what} on {fill:?} is {r:.2}");
                }
            }
        }
    }

    #[test]
    fn a_hovered_menu_row_stands_out_like_a_hovered_title() {
        for name in SCHEME_NAMES {
            let c = chrome_colors(&scheme(name).unwrap());
            let row = contrast32(c.popup_hover, c.popup);
            let title = contrast32(c.hover, c.bg);
            assert!(row >= title, "{name}: row {row:.3} < title {title:.3}");
        }
    }

    #[test]
    fn menu_styles_have_the_chrome_padding_and_hover_fills() {
        let c = chrome_colors(&scheme("crisp-dark").unwrap());
        let mut bar = egui::Style::default();
        apply_style_to(&mut bar, &c);
        let mut popup = bar.clone();
        menu_bar_style_to(&mut bar, &c);
        popup_menu_style_to(&mut popup, &c);
        for (what, st, hover) in [("bar", &bar, c.hover), ("popup", &popup, c.popup_hover)] {
            assert_eq!(st.spacing.button_padding, egui::vec2(10.0, 5.0), "{what}");
            let w = &st.visuals.widgets;
            assert_eq!(w.inactive.weak_bg_fill, Color32::TRANSPARENT, "{what}");
            assert_eq!(w.hovered.weak_bg_fill, hover, "{what}");
        }
    }

    #[test]
    fn framed_buttons_have_a_resting_fill_that_shows_and_reads() {
        for name in SCHEME_NAMES {
            let c = chrome_colors(&scheme(name).unwrap());
            let mut st = egui::Style::default();
            apply_style_to(&mut st, &c);
            let w = &st.visuals.widgets;
            assert_ne!(w.inactive.weak_bg_fill, Color32::TRANSPARENT, "{name}");
            // As visible as a hovered title on the bar: on the bar, on a
            // dialog (popup), and when hovered.
            let step = contrast32(c.hover, c.bg) - 0.005;
            let rest = w.inactive.weak_bg_fill;
            for (what, a, b) in [
                ("rest on bg", rest, c.bg),
                ("rest on popup", rest, c.popup),
                ("hover on rest", w.hovered.weak_bg_fill, rest),
            ] {
                let r = contrast32(a, b);
                assert!(r >= step, "{name}: {what} {r:.3} < {step:.3}");
            }
            for (state, v) in [
                ("rest", w.inactive),
                ("hover", w.hovered),
                ("pressed", w.active),
            ] {
                let r = contrast32(v.fg_stroke.color, v.weak_bg_fill);
                assert!(r >= 4.5, "{name}: button text at {state} is {r:.2}");
            }
        }
    }

    #[test]
    fn a_mid_grey_background_keeps_chrome_text_readable() {
        // #999999 has a luminance under 0.5, yet black text reads on it far
        // better than white: the chrome must count it as light.
        let mut s = scheme("crisp-dark").unwrap();
        s.background = Rgb(0x99, 0x99, 0x99);
        let c = chrome_colors(&s);
        let matrix = [
            ("strong", c.strong, vec![c.bg, c.hover, c.active]),
            ("text", c.text, vec![c.bg, c.hover, c.popup, c.active]),
            ("dim", c.dim, vec![c.bg, c.popup]),
        ];
        for (what, text, fills) in matrix {
            for fill in fills {
                let r = contrast32(text, fill);
                assert!(r >= 4.5, "{what} on {fill:?} is {r:.2}");
            }
        }
        assert!(!c.dark, "a mid-grey chrome takes dark text");
        let mut st = egui::Style::default();
        apply_style_to(&mut st, &c);
        assert!(!st.visuals.dark_mode);
    }

    #[test]
    fn chrome_text_is_readable_on_every_grey_background() {
        // The same fill matrix as `chrome_text_is_readable_on_every_scheme`,
        // for each of the 256 greys from #000000 to #ffffff.
        for g in 0..=255_u8 {
            let mut s = scheme("crisp-dark").unwrap();
            s.background = Rgb(g, g, g);
            let c = chrome_colors(&s);
            // The fills keep their order: each a step further from the bar, all
            // on the same side of it.
            let steps = [
                c.bg,
                c.popup,
                c.hover,
                c.active,
                c.popup_hover,
                c.button,
                c.button_hover,
            ];
            let lum = |x: Color32| i32::from(x.r()) + i32::from(x.g()) + i32::from(x.b());
            let up = steps.windows(2).all(|w| lum(w[1]) >= lum(w[0]));
            let down = steps.windows(2).all(|w| lum(w[1]) <= lum(w[0]));
            assert!(
                up || down,
                "#{g:02x}{g:02x}{g:02x}: fills out of order {steps:?}"
            );
            let matrix = [
                (
                    "strong",
                    c.strong,
                    vec![
                        c.bg,
                        c.hover,
                        c.active,
                        c.popup_hover,
                        c.button,
                        c.button_hover,
                    ],
                ),
                (
                    "text",
                    c.text,
                    vec![c.bg, c.hover, c.popup, c.active, c.popup_hover, c.button],
                ),
                ("dim", c.dim, vec![c.bg, c.popup]),
            ];
            for (what, text, fills) in matrix {
                for fill in fills {
                    let r = contrast32(text, fill);
                    assert!(
                        r >= 4.5,
                        "#{g:02x}{g:02x}{g:02x}: {what} on {fill:?} is {r:.2}"
                    );
                }
            }
        }
    }

    #[test]
    fn the_guard_lifts_a_dim_colour_that_is_the_background() {
        let s = scheme("solarized-dark").unwrap();
        let c = chrome_colors(&s);
        assert!(contrast32(color32(s.palette[8]), c.bg) < 4.5);
        assert_ne!(c.dim, color32(s.palette[8]));
    }

    #[test]
    fn the_guard_leaves_a_readable_dim_colour_alone() {
        let c = chrome_colors(&scheme("crisp-dark").unwrap());
        assert_eq!(c.dim, Color32::from_rgb(0x8b, 0x8d, 0x96));
    }

    #[test]
    fn style_has_the_chrome_sizes_and_padding() {
        let mut st = egui::Style::default();
        apply_style_to(&mut st, &chrome_colors(&scheme("crisp-dark").unwrap()));
        assert_eq!(st.text_styles[&egui::TextStyle::Body].size, 13.5);
        assert_eq!(st.text_styles[&egui::TextStyle::Button].size, 13.5);
        assert_eq!(st.text_styles[&egui::TextStyle::Monospace].size, 13.0);
        assert_eq!(st.spacing.button_padding, egui::vec2(10.0, 5.0));
    }

    #[test]
    fn chrome_glyphs_render_with_jetty_fonts() {
        let ctx = egui::Context::default();
        ctx.set_fonts(fonts());
        let mut out = ctx.run_ui(egui::RawInput::default(), |_| {});
        out.textures_delta.clear();
        let mut glyphs = vec!["▾".to_owned(), "×".to_owned(), "+ New".to_owned()];
        glyphs.extend(
            jetty_config::default_profiles()
                .into_iter()
                .map(|p| p.icon.unwrap_or_default()),
        );
        for g in &glyphs {
            for font in [FontId::proportional(13.5), medium(13.5)] {
                assert!(
                    ctx.fonts_mut(|f| f.has_glyphs(&font, g)),
                    "{g:?} has no glyph in {font:?}"
                );
            }
        }
    }
}
