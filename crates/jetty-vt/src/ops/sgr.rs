//! Select Graphic Rendition: the pen.

use crate::grid::{Attrs, Blink, Color, Row, ScreenKind, Style, Underline};
use crate::ops::Ctx;
use crate::parser::Sequence;
use crate::state::State;

/// Applies the SGR parameters to the pen and derives the erase style from it.
pub(crate) fn sgr(ctx: &mut Ctx<'_>, seq: &Sequence<'_>) {
    let state = &mut *ctx.state;
    let mut style = *state.styles.get(state.screens.active_mut().cursor.pen);
    apply(&mut style, seq.params.iter());
    set_pen(state, style);
    if state.styles.wants_collect() {
        collect_styles(state);
    }
}

/// Frees the styles that no cell, pen, erase style or saved cursor of either screen refers to.
pub(crate) fn collect_styles(state: &mut State) {
    let kinds = [ScreenKind::Primary, ScreenKind::Alternate];
    let live = kinds.into_iter().flat_map(|kind| {
        let screen = state.screens.get(kind);
        let history = screen.grid.history().iter();
        let cells = screen
            .grid
            .rows()
            .iter()
            .chain(history)
            .flat_map(Row::cells);
        let cursors = [Some(screen.cursor), screen.saved.map(|saved| saved.cursor)];
        let pens = cursors.into_iter().flatten().flat_map(|c| [c.pen, c.erase]);
        cells.map(|cell| cell.style()).chain(pens)
    });
    state.styles.collect(live);
}

/// Makes `style` the pen of the active screen; blanks keep only its background.
fn set_pen(state: &mut State, style: Style) {
    let erase = Style {
        bg: style.bg,
        ..Style::default()
    };
    let pen = state.styles.intern(&style);
    let erase = state.styles.intern(&erase);
    let cursor = &mut state.screens.active_mut().cursor;
    cursor.pen = pen;
    cursor.erase = erase;
}

/// Applies SGR parameter groups, each a parameter with its sub-parameters, to `style`; no groups reset it.
pub(crate) fn apply<'p>(style: &mut Style, params: impl IntoIterator<Item = &'p [u16]>) {
    let mut groups = params.into_iter().peekable();
    if groups.peek().is_none() {
        *style = Style::default();
    }
    while let Some(group) = groups.next() {
        let code = group.first().copied().unwrap_or(0);
        let has_sub_parameters = group.len() > 1;
        if has_sub_parameters && !matches!(code, 4 | 38 | 48 | 58) {
            continue;
        }
        match code {
            0 => *style = Style::default(),
            1 => style.attrs |= Attrs::BOLD,
            2 => style.attrs |= Attrs::FAINT,
            3 => style.attrs |= Attrs::ITALIC,
            7 => style.attrs |= Attrs::INVERSE,
            8 => style.attrs |= Attrs::HIDDEN,
            9 => style.attrs |= Attrs::STRIKE,
            22 => style.attrs = style.attrs.difference(Attrs::BOLD | Attrs::FAINT),
            23 => style.attrs = style.attrs.difference(Attrs::ITALIC),
            27 => style.attrs = style.attrs.difference(Attrs::INVERSE),
            28 => style.attrs = style.attrs.difference(Attrs::HIDDEN),
            29 => style.attrs = style.attrs.difference(Attrs::STRIKE),
            4 => match group.get(1) {
                None => style.underline = Underline::Single,
                Some(&kind) => {
                    if let Some(underline) = underline_kind(kind) {
                        style.underline = underline;
                    }
                }
            },
            21 => style.underline = Underline::Double,
            24 => style.underline = Underline::None,
            5 => style.blink = Blink::Slow,
            6 => style.blink = Blink::Rapid,
            25 => style.blink = Blink::None,
            30..=37 => style.fg = Color::Indexed(palette_index(code, 30)),
            90..=97 => style.fg = Color::Indexed(palette_index(code, 90) + 8),
            39 => style.fg = Color::Default,
            40..=47 => style.bg = Color::Indexed(palette_index(code, 40)),
            100..=107 => style.bg = Color::Indexed(palette_index(code, 100) + 8),
            49 => style.bg = Color::Default,
            38 => set_if_some(&mut style.fg, extended_color(group, &mut groups)),
            48 => set_if_some(&mut style.bg, extended_color(group, &mut groups)),
            58 => set_if_some(
                &mut style.underline_color,
                extended_color(group, &mut groups),
            ),
            59 => style.underline_color = Color::Default,
            _ => {}
        }
    }
}

fn set_if_some(slot: &mut Color, color: Option<Color>) {
    if let Some(color) = color {
        *slot = color;
    }
}

/// The palette offset of `code` within the eight-color block starting at `base`.
fn palette_index(code: u16, base: u16) -> u8 {
    u8::try_from(code - base).unwrap_or(0)
}

fn underline_kind(kind: u16) -> Option<Underline> {
    match kind {
        0 => Some(Underline::None),
        1 => Some(Underline::Single),
        2 => Some(Underline::Double),
        3 => Some(Underline::Curly),
        4 => Some(Underline::Dotted),
        5 => Some(Underline::Dashed),
        _ => None,
    }
}

/// Reads the color after SGR 38, 48 or 58. `group` is the group holding that code; `rest` supplies the following
/// groups when the color is written with `;` instead of `:`. `None` ignores the color; its groups stay consumed.
fn extended_color<'p>(group: &[u16], rest: &mut impl Iterator<Item = &'p [u16]>) -> Option<Color> {
    if let [_, spec @ ..] = group
        && !spec.is_empty()
    {
        return color_from_values(spec);
    }
    let next = rest.next()?;
    if next.len() > 1 {
        return color_from_values(next);
    }
    match next.first().copied().unwrap_or(0) {
        5 => indexed(rest.next()?.first().copied().unwrap_or(0)),
        2 => {
            let mut component = || rest.next().map(|g| g.first().copied().unwrap_or(0));
            let (r, g, b) = (component(), component(), component());
            rgb(r?, g?, b?)
        }
        _ => None,
    }
}

/// Decodes `[5, n]`, `[2, r, g, b]` or `[2, color-space, r, g, b]`.
fn color_from_values(values: &[u16]) -> Option<Color> {
    match *values {
        [5, index, ..] => indexed(index),
        [2, r, g, b] | [2, _, r, g, b, ..] => rgb(r, g, b),
        _ => None,
    }
}

fn indexed(index: u16) -> Option<Color> {
    u8::try_from(index).ok().map(Color::Indexed)
}

fn rgb(r: u16, g: u16, b: u16) -> Option<Color> {
    Some(Color::Rgb(
        u8::try_from(r).ok()?,
        u8::try_from(g).ok()?,
        u8::try_from(b).ok()?,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Config, Size};
    use crate::grid::StyleId;
    use crate::state::SavedCursor;

    fn applied(start: Style, groups: &[&[u16]]) -> Style {
        let mut style = start;
        apply(&mut style, groups.iter().copied());
        style
    }

    fn from_default(groups: &[&[u16]]) -> Style {
        applied(Style::default(), groups)
    }

    fn fg(color: Color) -> Style {
        Style {
            fg: color,
            ..Style::default()
        }
    }

    fn with_attrs(attrs: Attrs) -> Style {
        Style {
            attrs,
            ..Style::default()
        }
    }

    #[test]
    fn a_saved_cursors_pens_survive_a_collection() {
        let mut state = State::new(Config::new(Size::new(4, 2)));
        let pen = state.styles.intern(&fg(Color::Rgb(1, 2, 3)));
        let erase = state.styles.intern(&fg(Color::Rgb(4, 5, 6)));
        let screen = state.screens.active_mut();
        screen.cursor.pen = pen;
        screen.cursor.erase = erase;
        screen.saved = Some(SavedCursor {
            cursor: screen.cursor,
            charsets: screen.charsets,
            origin: false,
        });
        screen.cursor.pen = StyleId::DEFAULT;
        screen.cursor.erase = StyleId::DEFAULT;
        collect_styles(&mut state);
        assert_eq!(*state.styles.get(pen), fg(Color::Rgb(1, 2, 3)));
        assert_eq!(*state.styles.get(erase), fg(Color::Rgb(4, 5, 6)));
    }

    #[test]
    fn empty_and_zero_reset() {
        let bold_red = Style {
            fg: Color::Indexed(1),
            attrs: Attrs::BOLD,
            ..Style::default()
        };
        assert_eq!(applied(bold_red, &[]), Style::default());
        assert_eq!(applied(bold_red, &[&[0]]), Style::default());
        assert_eq!(
            applied(bold_red, &[&[1], &[0], &[3]]),
            with_attrs(Attrs::ITALIC)
        );
    }

    #[test]
    fn attributes_on_and_off() {
        assert_eq!(
            from_default(&[&[1], &[2]]),
            with_attrs(Attrs::BOLD | Attrs::FAINT)
        );
        assert_eq!(from_default(&[&[1], &[2], &[22]]), Style::default());
        for (on, off, attr) in [
            (3, 23, Attrs::ITALIC),
            (7, 27, Attrs::INVERSE),
            (8, 28, Attrs::HIDDEN),
            (9, 29, Attrs::STRIKE),
        ] {
            assert_eq!(from_default(&[&[on]]), with_attrs(attr));
            assert_eq!(from_default(&[&[on], &[off]]), Style::default());
        }
    }

    #[test]
    fn underline_kinds() {
        let underline = |underline| Style {
            underline,
            ..Style::default()
        };
        assert_eq!(from_default(&[&[4]]), underline(Underline::Single));
        assert_eq!(from_default(&[&[4], &[24]]), Style::default());
        for (sub, kind) in [
            (0, Underline::None),
            (1, Underline::Single),
            (2, Underline::Double),
            (3, Underline::Curly),
            (4, Underline::Dotted),
            (5, Underline::Dashed),
        ] {
            assert_eq!(from_default(&[&[4, sub]]), underline(kind));
        }
        assert_eq!(from_default(&[&[21]]), underline(Underline::Double));
        assert_eq!(
            applied(underline(Underline::Curly), &[&[4, 6]]),
            underline(Underline::Curly)
        );
    }

    #[test]
    fn blink_kinds() {
        let blink = |blink| Style {
            blink,
            ..Style::default()
        };
        assert_eq!(from_default(&[&[5]]), blink(Blink::Slow));
        assert_eq!(from_default(&[&[6]]), blink(Blink::Rapid));
        assert_eq!(from_default(&[&[6], &[25]]), Style::default());
    }

    #[test]
    fn palette_colors() {
        let bg = |color| Style {
            bg: color,
            ..Style::default()
        };
        assert_eq!(from_default(&[&[31]]), fg(Color::Indexed(1)));
        assert_eq!(from_default(&[&[97]]), fg(Color::Indexed(15)));
        assert_eq!(from_default(&[&[31], &[39]]), Style::default());
        assert_eq!(from_default(&[&[42]]), bg(Color::Indexed(2)));
        assert_eq!(from_default(&[&[107]]), bg(Color::Indexed(15)));
        assert_eq!(from_default(&[&[42], &[49]]), Style::default());
    }

    #[test]
    fn indexed_colors_both_forms() {
        assert_eq!(
            from_default(&[&[38], &[5], &[196]]),
            fg(Color::Indexed(196))
        );
        assert_eq!(from_default(&[&[38, 5, 196]]), fg(Color::Indexed(196)));
        assert_eq!(
            from_default(&[&[48, 5, 21]]),
            Style {
                bg: Color::Indexed(21),
                ..Style::default()
            }
        );
        assert_eq!(
            applied(fg(Color::Indexed(1)), &[&[38], &[5], &[300]]),
            fg(Color::Indexed(1))
        );
    }

    #[test]
    fn truecolor_forms() {
        let rgb = fg(Color::Rgb(1, 2, 3));
        assert_eq!(from_default(&[&[38], &[2], &[1], &[2], &[3]]), rgb);
        assert_eq!(from_default(&[&[38, 2, 0, 1, 2, 3]]), rgb);
        assert_eq!(from_default(&[&[38, 2, 9, 1, 2, 3]]), rgb);
        assert_eq!(from_default(&[&[38, 2, 1, 2, 3]]), rgb);
        assert_eq!(from_default(&[&[38], &[2, 1, 2, 3]]), rgb);
        assert_eq!(from_default(&[&[38], &[5, 9]]), fg(Color::Indexed(9)));
        assert_eq!(
            from_default(&[&[38], &[2], &[1], &[2], &[256]]),
            Style::default()
        );
    }

    #[test]
    fn parameters_after_a_color_apply() {
        let expected = Style {
            fg: Color::Rgb(1, 2, 3),
            attrs: Attrs::BOLD,
            ..Style::default()
        };
        assert_eq!(
            from_default(&[&[38], &[2], &[1], &[2], &[3], &[1]]),
            expected
        );
    }

    #[test]
    fn unsupported_color_spaces() {
        let red = fg(Color::Indexed(1));
        assert_eq!(applied(red, &[&[38, 1]]), red);
        assert_eq!(applied(red, &[&[38, 3, 0, 1, 2, 3]]), red);
        assert_eq!(applied(red, &[&[48, 4, 0, 1, 2, 3, 4]]), red);
        assert_eq!(applied(red, &[&[38, 0]]), red);
        assert_eq!(
            applied(red, &[&[38], &[1], &[4]]),
            Style {
                underline: Underline::Single,
                ..red
            }
        );
    }

    #[test]
    fn underline_color() {
        let underline_color = |color| Style {
            underline_color: color,
            ..Style::default()
        };
        assert_eq!(
            from_default(&[&[58], &[5], &[196]]),
            underline_color(Color::Indexed(196))
        );
        assert_eq!(
            from_default(&[&[58, 2, 0, 1, 2, 3]]),
            underline_color(Color::Rgb(1, 2, 3))
        );
        assert_eq!(
            from_default(&[&[58, 5, 21]]),
            underline_color(Color::Indexed(21))
        );
        assert_eq!(
            from_default(&[&[58], &[2], &[4], &[5], &[6]]),
            underline_color(Color::Rgb(4, 5, 6))
        );
        assert_eq!(from_default(&[&[58, 5, 21], &[59]]), Style::default());
    }

    #[test]
    fn subparameters_on_other_codes_ignore_that_parameter() {
        assert_eq!(from_default(&[&[1, 2], &[3]]), with_attrs(Attrs::ITALIC));
        assert_eq!(
            from_default(&[&[3, 1], &[4]]),
            Style {
                underline: Underline::Single,
                ..Style::default()
            }
        );
    }

    #[test]
    fn unknown_codes_are_ignored() {
        let expected = Style {
            attrs: Attrs::BOLD,
            underline: Underline::Single,
            ..Style::default()
        };
        let groups: [&[u16]; 8] = [&[1], &[10], &[26], &[50], &[53], &[73], &[221], &[4]];
        assert_eq!(from_default(&groups), expected);
    }

    #[test]
    fn truncated_colors_are_ignored() {
        let red = fg(Color::Indexed(1));
        assert_eq!(applied(red, &[&[38]]), red);
        assert_eq!(applied(red, &[&[38], &[5]]), red);
        assert_eq!(applied(red, &[&[38, 2, 1, 2]]), red);
    }
}
