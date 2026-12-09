//! Select Graphic Rendition: the pen.

use crate::grid::{Attrs, Blink, Color, LinkId, Style, Underline};
use crate::ops::Ctx;
use crate::state::State;

mod collect;

use collect::collect_styles;

/// One change an SGR sequence makes to the pen. Dispatch decodes the parameters into these; the op applies them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SgrChange {
    /// Back to the default style (SGR 0, or no parameters).
    Reset,
    /// Turns these attributes on (SGR 1, 2, 3, 7, 8, 9).
    AddAttrs(Attrs),
    /// Turns these attributes off (SGR 22, 23, 27, 28, 29).
    RemoveAttrs(Attrs),
    /// Sets the underline (SGR 4, `4:n`, 21, 24).
    Underline(Underline),
    /// Sets the blink (SGR 5, 6, 25).
    Blink(Blink),
    /// Sets the foreground (SGR 30-37, 38, 39, 90-97).
    Foreground(Color),
    /// Sets the background (SGR 40-47, 48, 49, 100-107).
    Background(Color),
    /// Sets the underline color (SGR 58, 59).
    UnderlineColor(Color),
}

impl SgrChange {
    /// Applies this change to `style`.
    fn apply(self, style: &mut Style) {
        match self {
            Self::Reset => *style = Style::default(),
            Self::AddAttrs(attrs) => style.attrs |= attrs,
            Self::RemoveAttrs(attrs) => style.attrs = style.attrs.difference(attrs),
            Self::Underline(underline) => style.underline = underline,
            Self::Blink(blink) => style.blink = blink,
            Self::Foreground(color) => style.fg = color,
            Self::Background(color) => style.bg = color,
            Self::UnderlineColor(color) => style.underline_color = color,
        }
    }
}

/// Applies `changes`, in order, to the pen and derives the erase style from it. The pen's OSC 8 link stays: SGR 0
/// does not end a link.
pub(crate) fn sgr(ctx: &mut Ctx<'_>, changes: impl IntoIterator<Item = SgrChange>) {
    let state = &mut *ctx.state;
    let mut style = *state.styles.get(state.screens.active_mut().cursor.pen());
    let link = style.link;
    apply(&mut style, changes);
    style.link = link;
    set_pen(state, style);
    collect_if_due(state);
}

/// Makes `link` the active screen's pen link (OSC 8); `None` ends the link. The erase style never carries one.
///
/// Interning happens here, once per OSC 8; printing reuses the pen's style id, so a linked character costs what a
/// plain one does.
pub(crate) fn set_link(state: &mut State, link: Option<LinkId>) {
    let cursor = &state.screens.active().cursor;
    let (mut style, erase) = (*state.styles.get(cursor.pen()), cursor.erase());
    if style.link == link {
        return;
    }
    style.link = link;
    let pen = state.styles.intern(&style);
    state.screens.active_mut().cursor.set_pens(pen, erase);
    collect_if_due(state);
}

/// Collects the styles and links now (a forced collection: the link table's refusal count is kept).
pub(crate) fn collect(state: &mut State) {
    collect_styles(state);
}

/// Collects the styles and links when either table has grown past its trigger. The growth paid for this collection,
/// so the link table's refusal count restarts.
fn collect_if_due(state: &mut State) {
    if state.styles.wants_collect() || state.links.wants_collect() {
        collect_styles(state);
        state.links.reset_refusals();
    }
}

/// Makes `style` the pen of the active screen; blanks keep only its background (never its link).
fn set_pen(state: &mut State, style: Style) {
    let erase = Style {
        bg: style.bg,
        ..Style::default()
    };
    let pen = state.styles.intern(&style);
    let erase = state.styles.intern(&erase);
    state.screens.active_mut().cursor.set_pens(pen, erase);
}

/// Applies `changes`, in order, to `style`.
fn apply(style: &mut Style, changes: impl IntoIterator<Item = SgrChange>) {
    for change in changes {
        change.apply(style);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn applied(start: Style, changes: &[SgrChange]) -> Style {
        let mut style = start;
        apply(&mut style, changes.iter().copied());
        style
    }

    fn bold_red() -> Style {
        Style {
            fg: Color::Indexed(1),
            attrs: Attrs::BOLD,
            ..Style::default()
        }
    }

    fn with_bold() -> Style {
        Style {
            attrs: Attrs::BOLD,
            ..Style::default()
        }
    }

    #[test]
    fn no_changes_keep_the_style() {
        assert_eq!(applied(bold_red(), &[]), bold_red());
    }

    #[test]
    fn reset_restores_the_default_and_later_changes_apply() {
        assert_eq!(applied(bold_red(), &[SgrChange::Reset]), Style::default());
        assert_eq!(
            applied(
                bold_red(),
                &[SgrChange::Reset, SgrChange::AddAttrs(Attrs::ITALIC)]
            ),
            Style {
                attrs: Attrs::ITALIC,
                ..Style::default()
            }
        );
    }

    #[test]
    fn attributes_are_added_and_removed() {
        let both = Attrs::BOLD | Attrs::FAINT;
        let added = applied(Style::default(), &[SgrChange::AddAttrs(both)]);
        assert_eq!(added.attrs, both);
        let removed = applied(
            added,
            &[
                SgrChange::AddAttrs(Attrs::ITALIC),
                SgrChange::RemoveAttrs(both),
            ],
        );
        assert_eq!(removed.attrs, Attrs::ITALIC);
    }

    #[test]
    fn each_change_sets_its_own_field() {
        let style = applied(
            bold_red(),
            &[
                SgrChange::Underline(Underline::Curly),
                SgrChange::Blink(Blink::Rapid),
                SgrChange::Foreground(Color::Rgb(1, 2, 3)),
                SgrChange::Background(Color::Indexed(21)),
                SgrChange::UnderlineColor(Color::Indexed(196)),
            ],
        );
        assert_eq!(
            style,
            Style {
                fg: Color::Rgb(1, 2, 3),
                bg: Color::Indexed(21),
                underline_color: Color::Indexed(196),
                attrs: Attrs::BOLD,
                underline: Underline::Curly,
                blink: Blink::Rapid,
                link: None,
            }
        );
        let defaults = applied(
            style,
            &[
                SgrChange::Underline(Underline::None),
                SgrChange::Blink(Blink::None),
                SgrChange::Foreground(Color::Default),
                SgrChange::Background(Color::Default),
                SgrChange::UnderlineColor(Color::Default),
            ],
        );
        assert_eq!(defaults, with_bold());
    }
}
