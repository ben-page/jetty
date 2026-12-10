//! SGR decoding: the parameter groups of `CSI … m` to the pen changes they name.

use std::iter::FusedIterator;

use crate::grid::{Attrs, Blink, Color, Underline};
use crate::ops::sgr::SgrChange;

/// Decodes SGR parameter `groups`, each a parameter with its sub-parameters (`38:2::1:2:3` is one group), into the
/// changes they make to the pen, lazily and without allocating. No groups are one [`SgrChange::Reset`].
///
/// The groups must be a [`FusedIterator`]: once they end, [`SgrChanges`] still polls them on every later `next`,
/// which is only correct for an iterator that keeps returning `None`.
pub(super) fn sgr_changes<'p, I>(groups: I) -> SgrChanges<I::IntoIter>
where
    I: IntoIterator<Item = &'p [u16]>,
    I::IntoIter: FusedIterator,
{
    SgrChanges {
        groups: groups.into_iter(),
        started: false,
    }
}

/// The changes of an SGR sequence, from [`sgr_changes`]. A group that makes no change (an unknown code, a code with
/// sub-parameters it does not take, an invalid color) yields nothing; a color's groups are consumed even when the
/// color is invalid or truncated. `I` is fused (see [`sgr_changes`]).
pub(super) struct SgrChanges<I: FusedIterator> {
    groups: I,
    started: bool,
}

impl<'p, I> Iterator for SgrChanges<I>
where
    I: FusedIterator<Item = &'p [u16]>,
{
    type Item = SgrChange;

    fn next(&mut self) -> Option<SgrChange> {
        let first = !self.started;
        self.started = true;
        let Some(mut group) = self.groups.next() else {
            return first.then_some(SgrChange::Reset);
        };
        loop {
            if let Some(change) = decode(group, &mut self.groups) {
                return Some(change);
            }
            group = self.groups.next()?;
        }
    }
}

/// Decodes one `group`; 38, 48 and 58 in the `;` form take their color from `rest`. An empty group reads as 0.
fn decode<'p>(group: &[u16], rest: &mut impl Iterator<Item = &'p [u16]>) -> Option<SgrChange> {
    let code = group.first().copied().unwrap_or(0);
    let has_sub_parameters = group.len() > 1;
    if has_sub_parameters && !matches!(code, 4 | 38 | 48 | 58) {
        return None;
    }
    Some(match code {
        0 => SgrChange::Reset,
        1 => SgrChange::AddAttrs(Attrs::BOLD),
        2 => SgrChange::AddAttrs(Attrs::FAINT),
        3 => SgrChange::AddAttrs(Attrs::ITALIC),
        7 => SgrChange::AddAttrs(Attrs::INVERSE),
        8 => SgrChange::AddAttrs(Attrs::HIDDEN),
        9 => SgrChange::AddAttrs(Attrs::STRIKE),
        22 => SgrChange::RemoveAttrs(Attrs::BOLD | Attrs::FAINT),
        23 => SgrChange::RemoveAttrs(Attrs::ITALIC),
        27 => SgrChange::RemoveAttrs(Attrs::INVERSE),
        28 => SgrChange::RemoveAttrs(Attrs::HIDDEN),
        29 => SgrChange::RemoveAttrs(Attrs::STRIKE),
        4 => SgrChange::Underline(match group.get(1) {
            None => Underline::Single,
            Some(&kind) => underline_kind(kind)?,
        }),
        21 => SgrChange::Underline(Underline::Double),
        24 => SgrChange::Underline(Underline::None),
        5 => SgrChange::Blink(Blink::Slow),
        6 => SgrChange::Blink(Blink::Rapid),
        25 => SgrChange::Blink(Blink::None),
        30..=37 => SgrChange::Foreground(Color::Indexed(palette_index(code, 30))),
        90..=97 => SgrChange::Foreground(Color::Indexed(palette_index(code, 90) + 8)),
        39 => SgrChange::Foreground(Color::Default),
        40..=47 => SgrChange::Background(Color::Indexed(palette_index(code, 40))),
        100..=107 => SgrChange::Background(Color::Indexed(palette_index(code, 100) + 8)),
        49 => SgrChange::Background(Color::Default),
        38 => SgrChange::Foreground(extended_color(group, rest)?),
        48 => SgrChange::Background(extended_color(group, rest)?),
        58 => SgrChange::UnderlineColor(extended_color(group, rest)?),
        59 => SgrChange::UnderlineColor(Color::Default),
        _ => return None,
    })
}

/// The palette offset of `code` within the eight-color block starting at `base`.
fn palette_index(code: u16, base: u16) -> u8 {
    u8::try_from(code - base).unwrap_or(0)
}

/// The underline of `4:kind`; `None` for a kind with no underline.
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

/// Palette color `index`; `None` past 255.
fn indexed(index: u16) -> Option<Color> {
    u8::try_from(index).ok().map(Color::Indexed)
}

/// The color `r`, `g`, `b`; `None` when a component is past 255.
fn rgb(r: u16, g: u16, b: u16) -> Option<Color> {
    Some(Color::Rgb(
        u8::try_from(r).ok()?,
        u8::try_from(g).ok()?,
        u8::try_from(b).ok()?,
    ))
}

#[cfg(test)]
mod tests;
